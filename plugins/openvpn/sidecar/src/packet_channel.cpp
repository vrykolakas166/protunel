#include "packet_channel.hpp"

#include <algorithm>
#include <cerrno>
#include <cstring>

namespace protunel {

namespace {

constexpr int kInternalDgramSockBuf = 2 * 1024 * 1024; // 2 MiB socket buffer on internal dgram pair

#ifndef _WIN32
void set_nonblock_cloexec(int fd) noexcept
{
    ::fcntl(fd, F_SETFD, FD_CLOEXEC);
    int fl = ::fcntl(fd, F_GETFL, 0);
    if (fl >= 0)
        ::fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

void tune_dgram_buffers(int fd) noexcept
{
    int sz = kInternalDgramSockBuf;
    ::setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &sz, sizeof(sz));
    ::setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &sz, sizeof(sz));
}
#endif

} // namespace

PacketChannel::PacketChannel(PacketHandle host_handle, ProtocolErrorCallback on_protocol_error)
    : host_handle_(host_handle), on_protocol_error_(std::move(on_protocol_error))
{
}

PacketChannel::~PacketChannel()
{
    stop();
}

void PacketChannel::set_effective_mtu(int mtu) noexcept
{
    if (mtu < 576)
        mtu = 576;
    if (mtu > 9000)
        mtu = 9000;
    effective_mtu_.store(mtu, std::memory_order_release);
}

bool PacketChannel::is_tun_attached() const noexcept
{
    return tun_attached_.load(std::memory_order_acquire);
}

bool PacketChannel::is_valid_l3_packet(const uint8_t *data, size_t len) noexcept
{
    if (!data || len < 20)
        return false;
    const uint8_t version = data[0] >> 4;
    if (version == 4)
        return len >= 20;
    if (version == 6)
        return len >= 40;
    return false;
}

bool PacketChannel::start()
{
#ifdef _WIN32
    return false;
#else
    if (running_.load(std::memory_order_acquire))
        return true;
    if (host_handle_ < 0)
        return false;

    set_nonblock_cloexec(host_handle_);

    if (::pipe(wake_fds_) < 0)
        return false;
    set_nonblock_cloexec(wake_fds_[0]);
    set_nonblock_cloexec(wake_fds_[1]);

    shutting_down_.store(false, std::memory_order_release);
    running_.store(true, std::memory_order_release);
    pump_thread_ = std::thread([this]() { pump_loop(); });
    return true;
#endif
}

void PacketChannel::stop()
{
#ifndef _WIN32
    shutting_down_.store(true, std::memory_order_release);
    if (running_.exchange(false, std::memory_order_acq_rel))
        wake_pump();
    // The pump clears running_ itself when the host end fails, so join
    // whenever the thread is joinable, not only when this call stopped it:
    // destroying a joinable std::thread calls std::terminate.
    if (pump_thread_.joinable() && pump_thread_.get_id() != std::this_thread::get_id())
        pump_thread_.join();
    tun_attached_.store(false, std::memory_order_release);
    for (int &fd : wake_fds_)
    {
        if (fd >= 0)
        {
            ::close(fd);
            fd = -1;
        }
    }
    if (pending_tun_fd_ >= 0)
    {
        ::close(pending_tun_fd_);
        pending_tun_fd_ = -1;
    }
#endif
}

void PacketChannel::wake_pump() noexcept
{
#ifndef _WIN32
    if (wake_fds_[1] >= 0)
    {
        const char b = 1;
        ssize_t r = ::write(wake_fds_[1], &b, 1);
        (void)r;
    }
#endif
}

int PacketChannel::create_and_attach_tun()
{
#ifdef _WIN32
    return -1;
#else
    if (!running_.load(std::memory_order_acquire))
        return -1;

    int sv[2] = {-1, -1};
    if (::socketpair(AF_UNIX, SOCK_DGRAM, 0, sv) < 0)
        return -1;

    // sv[0] goes to OpenVPN 3 (blocking/non-blocking managed by Asio inside OpenVPN 3).
    ::fcntl(sv[0], F_SETFD, FD_CLOEXEC);
    tune_dgram_buffers(sv[0]);

    // sv[1] stays with our non-blocking framing pump.
    set_nonblock_cloexec(sv[1]);
    tune_dgram_buffers(sv[1]);

    {
        std::unique_lock<std::mutex> lock(swap_mu_);
        if (pending_tun_fd_ >= 0)
            ::close(pending_tun_fd_);
        pending_tun_fd_ = sv[1];
        swap_pending_ = true;
        wake_pump();
        swap_cv_.wait(lock, [this]() {
            return !swap_pending_ || !running_.load(std::memory_order_acquire);
        });
    }

    if (!running_.load(std::memory_order_acquire))
    {
        ::close(sv[0]);
        return -1;
    }

    return sv[0];
#endif
}

void PacketChannel::detach_tun()
{
#ifndef _WIN32
    if (!running_.load(std::memory_order_acquire))
    {
        tun_attached_.store(false, std::memory_order_release);
        return;
    }

    std::unique_lock<std::mutex> lock(swap_mu_);
    if (pending_tun_fd_ >= 0)
    {
        ::close(pending_tun_fd_);
        pending_tun_fd_ = -1;
    }
    pending_tun_fd_ = -1;
    swap_pending_ = true;
    wake_pump();
    swap_cv_.wait(lock, [this]() {
        return !swap_pending_ || !running_.load(std::memory_order_acquire);
    });
#endif
}

void PacketChannel::pump_loop()
{
#ifndef _WIN32
    int tun_fd = -1;

    // Bounded tail-drop queues in both directions.
    std::deque<std::vector<uint8_t>> to_host_queue; // already framed: [len_hi, len_lo, payload...]
    size_t to_host_bytes = 0;
    size_t to_host_write_offset = 0;

    std::deque<std::vector<uint8_t>> to_vpn_queue; // raw IP packets
    size_t to_vpn_bytes = 0;

    // Incremental stream frame decoder for host_handle_ (fd 3).
    uint8_t hdr_buf[2];
    size_t hdr_read = 0;
    uint16_t frame_len = 0;
    std::vector<uint8_t> frame_buf;
    size_t frame_read = 0;

    // Reusable receive buffer for dgram reads from OpenVPN 3.
    std::vector<uint8_t> dgram_buf(16384);

    auto fail_protocol = [&](const std::string &reason) {
        if (!shutting_down_.load(std::memory_order_acquire) && on_protocol_error_)
            on_protocol_error_(reason);
        running_.store(false, std::memory_order_release);
    };

    auto apply_pending_swap = [&]() {
        std::lock_guard<std::mutex> lock(swap_mu_);
        if (!swap_pending_)
            return;
        if (tun_fd >= 0)
            ::close(tun_fd);
        tun_fd = pending_tun_fd_;
        pending_tun_fd_ = -1;
        swap_pending_ = false;

        // Flush stale packets queued for the previous tun session.
        to_vpn_queue.clear();
        to_vpn_bytes = 0;
        // Keep any in-progress front frame to host intact for stream framing atomicity,
        // drop only queued unsent frames behind it.
        while (to_host_queue.size() > 1)
        {
            to_host_bytes -= (to_host_queue.back().size() - 2);
            to_host_queue.pop_back();
        }
        if (to_host_queue.size() == 1 && to_host_write_offset == 0)
        {
            to_host_bytes = 0;
            to_host_queue.clear();
        }

        tun_attached_.store(tun_fd >= 0, std::memory_order_release);
        swap_cv_.notify_all();
    };

    while (running_.load(std::memory_order_acquire))
    {
        apply_pending_swap();

        struct pollfd pfds[3];
        nfds_t nfds = 0;

        pfds[nfds].fd = wake_fds_[0];
        pfds[nfds].events = POLLIN;
        pfds[nfds].revents = 0;
        const nfds_t wake_idx = nfds++;

        pfds[nfds].fd = host_handle_;
        pfds[nfds].events = POLLIN | (to_host_queue.empty() ? 0 : POLLOUT);
        pfds[nfds].revents = 0;
        const nfds_t host_idx = nfds++;

        nfds_t tun_idx = 3;
        if (tun_fd >= 0)
        {
            pfds[nfds].fd = tun_fd;
            pfds[nfds].events = POLLIN | (to_vpn_queue.empty() ? 0 : POLLOUT);
            pfds[nfds].revents = 0;
            tun_idx = nfds++;
        }

        int rc = ::poll(pfds, nfds, -1);
        if (rc < 0)
        {
            if (errno == EINTR)
                continue;
            fail_protocol("poll() failed on packet channel");
            break;
        }

        // 1. Handle wakeup pipe.
        if (pfds[wake_idx].revents & POLLIN)
        {
            char tmp[64];
            while (::read(wake_fds_[0], tmp, sizeof(tmp)) > 0)
            {
            }
            apply_pending_swap();
            if (!running_.load(std::memory_order_acquire))
                break;
        }

        // 2. Drain outbound queue to host (fd 3), preserving whole-frame atomicity.
        if (pfds[host_idx].revents & POLLOUT)
        {
            while (!to_host_queue.empty())
            {
                const auto &front = to_host_queue.front();
                const uint8_t *ptr = front.data() + to_host_write_offset;
                const size_t rem = front.size() - to_host_write_offset;
                ssize_t n = ::send(host_handle_, ptr, rem, MSG_NOSIGNAL | MSG_DONTWAIT);
                if (n > 0)
                {
                    to_host_write_offset += static_cast<size_t>(n);
                    if (to_host_write_offset == front.size())
                    {
                        to_host_bytes -= (front.size() - 2);
                        to_host_queue.pop_front();
                        to_host_write_offset = 0;
                    }
                    continue;
                }
                if (n < 0 && errno == EINTR)
                    continue;
                if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
                    break;
                fail_protocol("write error on packet channel fd 3");
                break;
            }
            if (!running_.load(std::memory_order_acquire))
                break;
        }

        // 3. Read framed packets from host (fd 3) -> to_vpn_queue (tail-drop when full).
        if (pfds[host_idx].revents & (POLLIN | POLLHUP | POLLERR))
        {
            bool host_err = false;
            for (;;)
            {
                if (hdr_read < 2)
                {
                    ssize_t n = ::recv(host_handle_, hdr_buf + hdr_read, 2 - hdr_read, MSG_DONTWAIT);
                    if (n > 0)
                    {
                        hdr_read += static_cast<size_t>(n);
                        if (hdr_read == 2)
                        {
                            frame_len = static_cast<uint16_t>(
                                (static_cast<uint16_t>(hdr_buf[0]) << 8) |
                                static_cast<uint16_t>(hdr_buf[1]));
                            const int max_len =
                                effective_mtu_.load(std::memory_order_acquire) + kFrameMtuHeadroom;
                            if (frame_len == 0 || static_cast<int>(frame_len) > max_len)
                            {
                                fail_protocol("invalid packet frame length " +
                                              std::to_string(frame_len) +
                                              " (max " + std::to_string(max_len) + ")");
                                host_err = true;
                                break;
                            }
                            frame_buf.resize(frame_len);
                            frame_read = 0;
                        }
                        continue;
                    }
                    if (n == 0)
                    {
                        fail_protocol("unexpected EOF on packet channel fd 3");
                        host_err = true;
                        break;
                    }
                    if (errno == EINTR)
                        continue;
                    if (errno == EAGAIN || errno == EWOULDBLOCK)
                        break;
                    fail_protocol("read error on packet channel fd 3");
                    host_err = true;
                    break;
                }

                // Read frame payload.
                ssize_t n = ::recv(host_handle_,
                                   frame_buf.data() + frame_read,
                                   frame_len - frame_read,
                                   MSG_DONTWAIT);
                if (n > 0)
                {
                    frame_read += static_cast<size_t>(n);
                    if (frame_read == frame_len)
                    {
                        // Complete frame received. Validate L3 (non-fatal drop per Section 3.2).
                        if (tun_fd >= 0 && is_valid_l3_packet(frame_buf.data(), frame_len))
                        {
                            if (to_vpn_queue.size() < kPacketQueueMaxPackets &&
                                to_vpn_bytes + frame_len <= kPacketQueueMaxBytes)
                            {
                                to_vpn_bytes += frame_len;
                                to_vpn_queue.push_back(std::move(frame_buf));
                            }
                            // Else: tail-drop newly arriving packet without blocking.
                        }
                        frame_buf.clear();
                        hdr_read = 0;
                        frame_len = 0;
                        frame_read = 0;
                    }
                    continue;
                }
                if (n == 0)
                {
                    fail_protocol("unexpected EOF mid-frame on packet channel fd 3");
                    host_err = true;
                    break;
                }
                if (errno == EINTR)
                    continue;
                if (errno == EAGAIN || errno == EWOULDBLOCK)
                    break;
                fail_protocol("read error mid-frame on packet channel fd 3");
                host_err = true;
                break;
            }
            if (host_err || !running_.load(std::memory_order_acquire))
                break;
        }

        // 4. Drain outbound queue to OpenVPN 3 (tun_fd).
        if (tun_fd >= 0 && !to_vpn_queue.empty() &&
            (tun_idx == 3 || (pfds[tun_idx].revents & POLLOUT) || (pfds[host_idx].revents & POLLIN)))
        {
            while (!to_vpn_queue.empty())
            {
                const auto &pkt = to_vpn_queue.front();
                ssize_t n = ::send(tun_fd, pkt.data(), pkt.size(), MSG_NOSIGNAL | MSG_DONTWAIT);
                if (n >= 0)
                {
                    to_vpn_bytes -= pkt.size();
                    to_vpn_queue.pop_front();
                    continue;
                }
                if (errno == EINTR)
                    continue;
                if (errno == EAGAIN || errno == EWOULDBLOCK)
                    break;
                if (errno == EMSGSIZE || errno == ENOBUFS)
                {
                    // Drop unsendable packet rather than stalling queue.
                    to_vpn_bytes -= pkt.size();
                    to_vpn_queue.pop_front();
                    continue;
                }
                // Core closed its end (teardown/reconnect in progress).
                to_vpn_queue.clear();
                to_vpn_bytes = 0;
                break;
            }
        }

        // 5. Read IP packets from OpenVPN 3 (tun_fd) -> to_host_queue (tail-drop when full).
        if (tun_fd >= 0 && tun_idx < 3 && (pfds[tun_idx].revents & POLLIN))
        {
            const int max_len =
                effective_mtu_.load(std::memory_order_acquire) + kFrameMtuHeadroom;
            for (;;)
            {
                ssize_t n = ::recv(tun_fd, dgram_buf.data(), dgram_buf.size(), MSG_DONTWAIT);
                if (n > 0)
                {
                    const size_t pkt_len = static_cast<size_t>(n);
                    if (pkt_len == 0 || static_cast<int>(pkt_len) > max_len ||
                        !is_valid_l3_packet(dgram_buf.data(), pkt_len))
                    {
                        // Silently discard invalid or oversized L3 packet from VPN core.
                        continue;
                    }
                    if (to_host_queue.size() < kPacketQueueMaxPackets &&
                        to_host_bytes + pkt_len <= kPacketQueueMaxBytes)
                    {
                        std::vector<uint8_t> framed;
                        framed.reserve(2 + pkt_len);
                        framed.push_back(static_cast<uint8_t>((pkt_len >> 8) & 0xFF));
                        framed.push_back(static_cast<uint8_t>(pkt_len & 0xFF));
                        framed.insert(framed.end(), dgram_buf.begin(), dgram_buf.begin() + pkt_len);
                        to_host_bytes += pkt_len;
                        to_host_queue.push_back(std::move(framed));
                    }
                    // Else: tail-drop without pausing reads from OpenVPN 3.
                    continue;
                }
                if (n < 0 && errno == EINTR)
                    continue;
                if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
                    break;
                // EOF/error on tun_fd: core tore down its end.
                break;
            }

            // Eagerly flush newly queued packets to host_handle_ immediately.
            while (!to_host_queue.empty())
            {
                const auto &front = to_host_queue.front();
                const uint8_t *ptr = front.data() + to_host_write_offset;
                const size_t rem = front.size() - to_host_write_offset;
                ssize_t n = ::send(host_handle_, ptr, rem, MSG_NOSIGNAL | MSG_DONTWAIT);
                if (n > 0)
                {
                    to_host_write_offset += static_cast<size_t>(n);
                    if (to_host_write_offset == front.size())
                    {
                        to_host_bytes -= (front.size() - 2);
                        to_host_queue.pop_front();
                        to_host_write_offset = 0;
                    }
                    continue;
                }
                if (n < 0 && errno == EINTR)
                    continue;
                if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
                    break;
                fail_protocol("write error on packet channel fd 3");
                break;
            }
        }
    }

    if (tun_fd >= 0)
    {
        ::close(tun_fd);
        tun_fd = -1;
    }
    tun_attached_.store(false, std::memory_order_release);

    // Wake any caller blocked in create_and_attach_tun() / detach_tun().
    {
        std::lock_guard<std::mutex> lock(swap_mu_);
        swap_pending_ = false;
        swap_cv_.notify_all();
    }
#endif
}

} // namespace protunel
