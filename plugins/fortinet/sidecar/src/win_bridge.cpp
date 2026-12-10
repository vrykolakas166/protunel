#ifdef _WIN32
#include "win_bridge.hpp"
#include <bcrypt.h>
#include <sddl.h>
#include <array>
#include <deque>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace {
struct Handle { HANDLE h = INVALID_HANDLE_VALUE; ~Handle() { if (h != INVALID_HANDLE_VALUE) CloseHandle(h); } };
struct Io {
    OVERLAPPED ov{};
    bool pending = false;
    Io() { ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr); }
    ~Io() { if (ov.hEvent) CloseHandle(ov.hEvent); }
    bool valid() const { return ov.hEvent != nullptr; }
    void reset() { ResetEvent(ov.hEvent); ov.Internal = ov.InternalHigh = 0; }
};
struct Queue {
    std::deque<std::vector<unsigned char>> packets;
    size_t bytes = 0;
    void push(std::vector<unsigned char> p) {
        if (packets.size() >= 512 || bytes + p.size() > 2 * 1024 * 1024) return;
        bytes += p.size(); packets.push_back(std::move(p));
    }
    void pop() { bytes -= packets.front().size(); packets.pop_front(); }
};
bool valid_ip(const unsigned char *p, size_t n) {
    return n >= 20 && ((p[0] >> 4) == 4 || ((p[0] >> 4) == 6 && n >= 40));
}
std::wstring private_name() {
    std::array<unsigned char, 16> bytes{};
    if (BCryptGenRandom(nullptr, bytes.data(), static_cast<ULONG>(bytes.size()), BCRYPT_USE_SYSTEM_PREFERRED_RNG))
        throw std::runtime_error("pipe random failed");
    static const wchar_t hex[] = L"0123456789abcdef";
    std::wstring name = L"\\\\.\\pipe\\protunel-fortinet-";
    for (auto b : bytes) { name += hex[b >> 4]; name += hex[b & 15]; }
    return name;
}
PSECURITY_DESCRIPTOR owner_descriptor() {
    HANDLE token = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) return nullptr;
    DWORD size = 0;
    GetTokenInformation(token, TokenUser, nullptr, 0, &size);
    std::vector<unsigned char> data(size);
    bool ok = GetTokenInformation(token, TokenUser, data.data(), size, &size);
    CloseHandle(token);
    if (!ok) return nullptr;
    LPWSTR sid = nullptr;
    if (!ConvertSidToStringSidW(reinterpret_cast<TOKEN_USER *>(data.data())->User.Sid, &sid)) return nullptr;
    std::wstring sddl = L"D:P(A;;GA;;;" + std::wstring(sid) + L")";
    LocalFree(sid);
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.c_str(), SDDL_REVISION_1, &sd, nullptr)) return nullptr;
    return sd;
}
// All four operations are overlapped. A pending write never blocks packet reads;
// the bounded queues discard new packets once full.
bool read_one(HANDLE h, Io &io, unsigned char *buf, DWORD cap, DWORD &n) {
    if (!io.pending) {
        io.reset();
        if (ReadFile(h, buf, cap, &n, &io.ov)) return true;
        if (GetLastError() != ERROR_IO_PENDING) throw std::runtime_error("packet read failed");
        io.pending = true;
    }
    if (!GetOverlappedResult(h, &io.ov, &n, FALSE)) {
        if (GetLastError() == ERROR_IO_INCOMPLETE) return false;
        // A partial message would corrupt IP packet boundaries.
        throw std::runtime_error("packet read incomplete");
    }
    io.pending = false;
    return true;
}
bool write_one(HANDLE h, Io &io, const unsigned char *buf, DWORD len, DWORD &n) {
    if (!io.pending) {
        io.reset();
        if (WriteFile(h, buf, len, &n, &io.ov)) return true;
        if (GetLastError() != ERROR_IO_PENDING) throw std::runtime_error("packet write failed");
        io.pending = true;
    }
    if (!GetOverlappedResult(h, &io.ov, &n, FALSE)) {
        if (GetLastError() == ERROR_IO_INCOMPLETE) return false;
        throw std::runtime_error("packet write incomplete");
    }
    io.pending = false;
    return true;
}
}

WinBridge::WinBridge(HANDLE host) : host_(host) {
    PSECURITY_DESCRIPTOR sd = owner_descriptor();
    if (!sd) throw std::runtime_error("pipe ACL failed");
    SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
    auto name = private_name();
    Handle server{CreateNamedPipeW(name.c_str(), PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
        PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
        1, 65536, 65536, 0, &sa)};
    LocalFree(sd);
    if (server.h == INVALID_HANDLE_VALUE) throw std::runtime_error("private packet pipe failed");
    Io connection;
    if (!connection.valid()) throw std::runtime_error("pipe event failed");
    BOOL connected = ConnectNamedPipe(server.h, &connection.ov);
    DWORD status = connected ? ERROR_SUCCESS : GetLastError();
    if (status != ERROR_SUCCESS && status != ERROR_IO_PENDING && status != ERROR_PIPE_CONNECTED)
        throw std::runtime_error("pipe connect failed");
    Handle client{CreateFileW(name.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING,
        FILE_FLAG_OVERLAPPED, nullptr)};
    if (client.h == INVALID_HANDLE_VALUE) {
        CancelIoEx(server.h, &connection.ov);
        DWORD ignored = 0;
        if (status == ERROR_IO_PENDING) GetOverlappedResult(server.h, &connection.ov, &ignored, TRUE);
        throw std::runtime_error("private packet peer failed");
    }
    if (status == ERROR_IO_PENDING) {
        DWORD ignored = 0;
        if (!GetOverlappedResult(server.h, &connection.ov, &ignored, TRUE))
            throw std::runtime_error("pipe connect failed");
    }
    DWORD mode = PIPE_READMODE_MESSAGE;
    if (!SetNamedPipeHandleState(client.h, &mode, nullptr, nullptr)) throw std::runtime_error("pipe read mode failed");
    tun_ = server.h; server.h = INVALID_HANDLE_VALUE;
    peer_ = client.h; client.h = INVALID_HANDLE_VALUE;
}
WinBridge::~WinBridge() {
    if (stop_) *stop_ = true;
    CancelIoEx(host_, nullptr);
    CancelIoEx(peer_, nullptr);
    join();
    if (tun_ != INVALID_HANDLE_VALUE) CloseHandle(tun_);
    if (peer_ != INVALID_HANDLE_VALUE) CloseHandle(peer_);
}
bool WinBridge::start(std::atomic<bool> &stop, std::atomic<int> &mtu, std::function<void()> on_failure) {
    stop_ = &stop; mtu_ = &mtu; on_failure_ = std::move(on_failure);
    pump_ = std::thread([this] { run(); });
    return true;
}
void WinBridge::join() { if (pump_.joinable()) pump_.join(); }
void WinBridge::run() {
    Io hr, pr, hw, pw;
    if (!hr.valid() || !pr.valid() || !hw.valid() || !pw.valid()) { on_failure_(); return; }
    std::array<unsigned char, 10000> host_buf{}, pipe_buf{};
    std::vector<unsigned char> pending;
    Queue to_pipe, to_host;
    size_t host_offset = 0;
    try {
        while (!*stop_) {
            DWORD n = 0;
            if (read_one(host_, hr, host_buf.data(), static_cast<DWORD>(host_buf.size()), n)) {
                if (!n) break;
                pending.insert(pending.end(), host_buf.begin(), host_buf.begin() + n);
                size_t pos = 0;
                while (pending.size() - pos >= 2) {
                    size_t len = (size_t(pending[pos]) << 8) | pending[pos + 1];
                    if (!len || len > size_t(mtu_->load() + 64))
                        throw std::runtime_error("invalid packet frame");
                    if (pending.size() - pos < len + 2) break;
                    // OpenConnect's read buffer is the MTU; larger legal frames
                    // are dropped to preserve message boundaries.
                    if (len <= size_t(mtu_->load()) && valid_ip(pending.data() + pos + 2, len))
                        to_pipe.push(std::vector<unsigned char>(pending.begin() + pos + 2, pending.begin() + pos + 2 + len));
                    pos += len + 2;
                }
                pending.erase(pending.begin(), pending.begin() + pos);
                if (pending.size() > 10000) throw std::runtime_error("oversized frame");
            }
            if (read_one(peer_, pr, pipe_buf.data(), static_cast<DWORD>(pipe_buf.size()), n)) {
                if (!n) break;
                if (n > DWORD(mtu_->load() + 64)) throw std::runtime_error("oversized packet");
                if (valid_ip(pipe_buf.data(), n)) {
                    std::vector<unsigned char> frame{static_cast<unsigned char>(n >> 8), static_cast<unsigned char>(n)};
                    frame.insert(frame.end(), pipe_buf.begin(), pipe_buf.begin() + n);
                    to_host.push(std::move(frame));
                }
            }
            if (!to_pipe.packets.empty() && write_one(peer_, pw, to_pipe.packets.front().data(),
                    static_cast<DWORD>(to_pipe.packets.front().size()), n)) {
                if (n != to_pipe.packets.front().size()) throw std::runtime_error("partial pipe message");
                to_pipe.pop();
            }
            if (!to_host.packets.empty() && write_one(host_, hw,
                    to_host.packets.front().data() + host_offset,
                    static_cast<DWORD>(to_host.packets.front().size() - host_offset), n)) {
                host_offset += n;
                if (host_offset == to_host.packets.front().size()) { to_host.pop(); host_offset = 0; }
                if (!n) throw std::runtime_error("zero packet write");
            }
            HANDLE events[4]; DWORD count = 0;
            if (hr.pending) events[count++] = hr.ov.hEvent;
            if (pr.pending) events[count++] = pr.ov.hEvent;
            if (hw.pending) events[count++] = hw.ov.hEvent;
            if (pw.pending) events[count++] = pw.ov.hEvent;
            if (count) WaitForMultipleObjects(count, events, FALSE, 25);
        }
    } catch (const std::exception &) { on_failure_(); }
    if (!*stop_) on_failure_();
    CancelIoEx(host_, nullptr);
    CancelIoEx(peer_, nullptr);
    DWORD completed = 0;
    if (hr.pending) GetOverlappedResult(host_, &hr.ov, &completed, TRUE);
    if (hw.pending) GetOverlappedResult(host_, &hw.ov, &completed, TRUE);
    if (pr.pending) GetOverlappedResult(peer_, &pr.ov, &completed, TRUE);
    if (pw.pending) GetOverlappedResult(peer_, &pw.ov, &completed, TRUE);
    CloseHandle(peer_);
    peer_ = INVALID_HANDLE_VALUE;
}
#endif
