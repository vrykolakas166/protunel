// SPDX-License-Identifier: MPL-2.0
#include "json.hpp"
#include "platform.hpp"
#include "win_bridge.hpp"
#include <openconnect.h>
#ifdef _WIN32
#include <ws2tcpip.h>
#include <io.h>
#include <fcntl.h>
#include <memory>
#else
#include <arpa/inet.h>
#include <sys/socket.h>
#include <unistd.h>
#endif
#include <atomic>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
#include <deque>

using protunel::json::Value;
using protunel::json::Object;
using protunel::json::Array;
namespace j = protunel::json;

struct Session {
    openconnect_info *vpn = nullptr;
#ifdef _WIN32
    SOCKET cmd = INVALID_SOCKET;
    HANDLE packet = INVALID_HANDLE_VALUE;
    std::unique_ptr<WinBridge> bridge;
#else
    int cmd = -1;
    int tun[2] = {-1, -1};
#endif
    std::atomic<bool> stopping{false};
    std::atomic<bool> bridge_failed{false};
    std::atomic<bool> reported_error{false};
    std::mutex output_mu, answer_mu;
    std::condition_variable answer_cv;
    std::string pending, answer, pin, cert_code, cert_reason, cert_hash, cert_subject;
    std::string username, password;
    bool password_used = false;
    bool answered = false;
    unsigned prompt_seq = 0;
    std::atomic<int> mtu{9000};
    bool initial_reconnect_callback_seen = false;
    std::string last_network;
};
#ifndef _WIN32
static std::atomic<bool> signal_stop{false};
static void on_signal(int) { signal_stop = true; }
#endif
static int control_fd = 1;
static void emit(Session &s, const Value &v) {
    std::lock_guard<std::mutex> lock(s.output_mu);
    std::string line = j::dump(v) + "\n";
    size_t pos = 0;
    while (pos < line.size()) {
        auto n =
#ifdef _WIN32
            _write(control_fd, line.data() + pos, static_cast<unsigned>(line.size() - pos));
#else
            write(control_fd, line.data() + pos, line.size() - pos);
#endif
        if (n > 0) pos += size_t(n);
#ifndef _WIN32
        else if (n < 0 && errno == EINTR) continue;
#endif
        else break;
    }
}
static void state(Session &s, const char *phase) { emit(s, Object{{"type","state"},{"phase",phase}}); }
static void error(Session &s, const char *code, const char *message, bool retry, bool interactive) {
    s.reported_error = true;
    Object e{{"code",code},{"message",message},{"retryable",retry},{"interactive",interactive}};
    if (!s.cert_code.empty()) e["serverIdentity"] = Object{{"kind","pin-sha256"},{"value",s.cert_hash},{"subject",s.cert_subject},{"reason",s.cert_reason}};
    emit(s, Object{{"type","state"},{"phase","disconnected"},{"error",e}});
}
static std::string field(const Value &v, const char *key) {
    const Value *x = v.find(key);
    return x && x->is_string() ? x->as_string() : "";
}
static std::string cert_subject(openconnect_info *vpn) {
    char *details = openconnect_get_peer_cert_details(vpn);
    if (!details) return "";
    std::string all(details);
    openconnect_free_cert_info(vpn, details);
    auto cn = all.find("CN=");
    if (cn == std::string::npos) return "";
    cn += 3;
    return all.substr(cn, all.find_first_of(",\n/", cn) - cn);
}
static int validate_cert(void *ctx, const char *reason) {
    auto &s = *static_cast<Session *>(ctx);
    const char *hash = openconnect_get_peer_cert_hash(s.vpn);
    s.cert_hash = hash ? hash : "";
    s.cert_subject = cert_subject(s.vpn);
    s.cert_reason = reason ? reason : "Certificate validation failed";
    if (!s.pin.empty() && s.cert_hash == s.pin) return 0;
    s.cert_code = s.pin.empty() ? "untrusted_server" : "server_identity_changed";
    return 1;
}
static void progress(void *, int, const char *, ...) { /* Engine messages may include credentials. */ }
static bool ask(Session &s, const std::string &name, const char *kind, const std::string &label, const std::string &message, std::string &value) {
    std::unique_lock<std::mutex> lock(s.answer_mu);
    s.pending = "prompt-" + std::to_string(++s.prompt_seq);
    s.answered = false;
    const std::string id = s.pending;
    emit(s, Object{{"type","prompt"},{"id",id},{"message",message},
        {"fields",Array{Object{{"name",name},{"kind",kind},{"label",label}}}}});
    s.answer_cv.wait(lock, [&] { return s.answered || s.stopping; });
    if (s.stopping) return false;
    value = std::move(s.answer);
    s.answer.clear(); s.pending.clear(); s.answered = false;
    return true;
}
static int auth_form(void *ctx, oc_auth_form *form) {
    auto &s = *static_cast<Session *>(ctx);
    // Check even system-trusted certificates before sending any credentials.
    if (!s.pin.empty()) {
        const char *hash = openconnect_get_peer_cert_hash(s.vpn);
        if (!hash || s.pin != hash) {
            s.cert_code = "server_identity_changed";
            s.cert_hash = hash ? hash : "";
            s.cert_subject = cert_subject(s.vpn);
            s.cert_reason = "Certificate pin differs from saved pin";
            return -1;
        }
    }
    for (oc_form_opt *o = form->opts; o; o = o->next) {
        if (o->type == OC_FORM_OPT_HIDDEN) continue;
        if (o->type == OC_FORM_OPT_SELECT) return -1;
        if (o->type != OC_FORM_OPT_TEXT && o->type != OC_FORM_OPT_PASSWORD && o->type != OC_FORM_OPT_TOKEN) continue;
        std::string name = o->name ? o->name : "challenge";
        std::string label = o->label ? o->label : name;
        std::string val;
        const bool user = name == "username" || name == "user";
        // FortiGate names its password field "credential".
        const bool pass = name == "password" || name == "passwd" || name == "credential";
        if (user) val = s.username;
        else if (pass && !s.password.empty() && !s.password_used) {
            // The saved password is offered once; a second password form means
            // it was refused, so ask instead of looping on it.
            val = s.password;
            s.password_used = true;
        }
        else {
            const bool token = o->type == OC_FORM_OPT_TOKEN || name.find("token") != std::string::npos || name.find("otp") != std::string::npos;
            const char *kind = pass ? "password" : token ? "otp" : "text";
            if (!ask(s, pass ? "password" : token ? "otp" : "challenge", kind, label,
                     form->message ? form->message : "Authentication required", val)) return 1;
        }
        int rc = openconnect_set_option_value(o, val.c_str());
        protunel::secure_zero_string(val);
        if (rc) return rc;
    }
    return 0;
}
static int prefix4(const char *mask) {
    in_addr a{};
    if (!mask || inet_pton(AF_INET, mask, &a) != 1) return -1;
    uint32_t m = ntohl(a.s_addr); int n = 0;
    while (m & 0x80000000U) { ++n; m <<= 1; }
    return m ? -1 : n;
}
static std::string route(const char *r) {
    if (!r) return "";
    std::string v(r);
    auto slash = v.find('/');
    if (slash == std::string::npos) return v;
    if (v.find('.', slash + 1) == std::string::npos) return v;
    int p = prefix4(v.c_str() + slash + 1);
    return p < 0 ? "" : v.substr(0, slash + 1) + std::to_string(p);
}
static bool network(Session &s, bool reconnect = false) {
    const oc_ip_info *i = nullptr;
    if (openconnect_get_ip_info(s.vpn, &i, nullptr, nullptr) || !i) return false;
    Array addresses, routes, excluded, dns, domains;
    if (i->addr) {
        // FortiGate often assigns a bare address with no netmask: a /32.
        int p = i->netmask ? prefix4(i->netmask) : 32;
        if (p >= 0) addresses.emplace_back(std::string(i->addr) + "/" + std::to_string(p));
    }
    if (i->netmask6) addresses.emplace_back(i->netmask6);
    if (addresses.empty()) return false;
    for (auto *r = i->split_includes; r; r = r->next) { auto v = route(r->route); if (!v.empty()) routes.emplace_back(v); }
    for (auto *r = i->split_excludes; r; r = r->next) { auto v = route(r->route); if (!v.empty()) excluded.emplace_back(v); }
    for (auto d : i->dns) if (d && *d) dns.emplace_back(d);
    if (i->domain && *i->domain) domains.emplace_back(i->domain);
    s.mtu = i->mtu >= 576 && i->mtu <= 9000 ? i->mtu : 1400;
    Value current = Object{{"type","network"},{"addresses",addresses},{"routes",routes},{"excludedRoutes",excluded},
                           {"dnsServers",dns},{"dnsDomains",domains},{"mtu",s.mtu.load()}};
    std::string encoded = j::dump(current);
    if (encoded != s.last_network) {
        if (reconnect) state(s,"reconnecting");
        s.last_network = std::move(encoded);
        emit(s, current);
        if (reconnect) state(s,"connected");
    }
    return true;
}
static void stop(Session &s);
static void reconnected(void *ctx) {
    auto &s = *static_cast<Session *>(ctx);
    if (s.stopping) return;
    // OpenConnect also invokes this handler for the initial CSTP connection.
    if (!s.initial_reconnect_callback_seen) { s.initial_reconnect_callback_seen = true; return; }
    if (network(s, true)) return;
    else { error(s,"protocol_error","Gateway supplied no usable address",true,false); stop(s); }
}
static void stop(Session &s) {
    if (s.stopping.exchange(true)) return;
    s.answer_cv.notify_all();
#ifdef _WIN32
    if (s.cmd != INVALID_SOCKET) { char c = OC_CMD_CANCEL; (void)send(s.cmd, &c, 1, 0); }
#else
    if (s.cmd >= 0) { char c = OC_CMD_CANCEL; (void)write(s.cmd, &c, 1); }
#endif
}
struct WorkerStop { Session &s; ~WorkerStop() { stop(s); } };
#ifndef _WIN32
static void bridge(Session &s) {
    // Both sockets are nonblocking. One complete datagram is buffered per direction;
    // a full buffer is tail-dropped, and a partially written frame is completed.
    int flags = fcntl(3, F_GETFL, 0); fcntl(3, F_SETFL, flags | O_NONBLOCK);
    flags = fcntl(s.tun[1], F_GETFL, 0); fcntl(s.tun[1], F_SETFL, flags | O_NONBLOCK);
    std::vector<unsigned char> inbound;
    std::deque<std::vector<unsigned char>> outbound;
    size_t out_pos = 0, queued = 0;
    unsigned char buf[10000];
    while (!s.stopping) {
        pollfd p[2]{{3, static_cast<short>(POLLIN | (outbound.empty() ? 0 : POLLOUT)), 0},
                    {s.tun[1], static_cast<short>(POLLIN | (inbound.empty() ? 0 : POLLOUT)), 0}};
        if (poll(p, 2, 100) < 0 && errno != EINTR) break;
        if (p[0].revents & POLLIN) {
            ssize_t n = read(3, buf, sizeof(buf));
            if (n == 0) { stop(s); break; }
            if (n > 0) inbound.insert(inbound.end(), buf, buf + n);
            while (inbound.size() >= 2) {
                size_t len = (size_t(inbound[0]) << 8) | inbound[1];
                if (!len || len > size_t(s.mtu + 64)) { error(s, "protocol_error", "Invalid packet frame", true, false); stop(s); break; }
                if (inbound.size() < len + 2) break;
                if ((len >= 20 && (inbound[2] >> 4) == 4) || (len >= 40 && (inbound[2] >> 4) == 6))
                    (void)send(s.tun[1], inbound.data() + 2, len, MSG_DONTWAIT);
                inbound.erase(inbound.begin(), inbound.begin() + len + 2);
            }
        }
        if (p[1].revents & POLLIN) {
            ssize_t n = recv(s.tun[1], buf + 2, sizeof(buf) - 2, MSG_DONTWAIT);
            if (n > 0 && n <= s.mtu + 64 && outbound.size() < 512 && queued + size_t(n) <= 2*1024*1024) {
                buf[0] = static_cast<unsigned char>(n >> 8); buf[1] = static_cast<unsigned char>(n);
                outbound.emplace_back(buf, buf + n + 2); queued += size_t(n);
            }
        }
        if ((p[0].revents & POLLOUT) && !outbound.empty()) {
            auto &front = outbound.front();
            ssize_t n = write(3, front.data() + out_pos, front.size() - out_pos);
            if (n > 0) { out_pos += size_t(n); if (out_pos == front.size()) { queued -= front.size() - 2; outbound.pop_front(); out_pos = 0; } }
        }
        if (p[0].revents & (POLLERR | POLLHUP | POLLNVAL)) { stop(s); break; }
    }
}
#endif
static void connect_worker(Session &s, std::string gateway, int port) {
    WorkerStop guard{s};
    s.vpn = openconnect_vpninfo_new("protunel-fortinet/0.3.0", validate_cert, nullptr, auth_form, progress, &s);
    if (!s.vpn) { error(s,"internal_error","Could not create OpenConnect session",true,false); return; }
    s.cmd = openconnect_setup_cmd_pipe(s.vpn);
#ifdef _WIN32
    if (s.cmd == INVALID_SOCKET) { error(s,"internal_error","Could not create cancel channel",true,false); return; }
#endif
    openconnect_set_reconnected_handler(s.vpn, reconnected);
    if (s.stopping) return;
    if (openconnect_set_protocol(s.vpn,"fortinet") || openconnect_parse_url(s.vpn,("https://" + gateway + ":" + std::to_string(port)).c_str())) {
        error(s,"config_invalid","Invalid Fortinet gateway configuration",false,false); return;
    }
    if (openconnect_obtain_cookie(s.vpn)) {
        if (!s.stopping) error(s, s.cert_code.empty() ? "auth_failed" : s.cert_code.c_str(),
            s.cert_code.empty() ? "Authentication failed" : "Server certificate was rejected", false, s.cert_code.empty());
        return;
    }
    if (!s.pin.empty()) {
        const char *hash = openconnect_get_peer_cert_hash(s.vpn);
        if (!hash || s.pin != hash) {
            s.cert_code = "server_identity_changed";
            s.cert_hash = hash ? hash : "";
            s.cert_subject = cert_subject(s.vpn);
            s.cert_reason = "Certificate pin differs from saved pin";
            error(s,"server_identity_changed","Server identity changed",false,false); return;
        }
    }
    if (openconnect_make_cstp_connection(s.vpn)) { if (!s.stopping) error(s,"network_unreachable","VPN connection failed",true,false); return; }
    if (!network(s)) { error(s,"protocol_error","Gateway supplied no usable address",true,false); return; }
#ifdef _WIN32
    try { s.bridge = std::make_unique<WinBridge>(s.packet); }
    catch (const std::exception &) { error(s,"internal_error","Could not create private packet pipe",true,false); return; }
    if (openconnect_setup_tun_fd(s.vpn, reinterpret_cast<intptr_t>(s.bridge->tun_handle()))) {
        error(s,"internal_error","Could not initialize packet channel",true,false); return;
    }
    s.bridge->release_tun(); // libopenconnect closes this end during shutdown.
    s.bridge->start(s.stopping, s.mtu, [&s] {
        if (!s.stopping) s.bridge_failed = true;
        stop(s);
    });
#else
    if (socketpair(AF_UNIX, SOCK_DGRAM, 0, s.tun) || openconnect_setup_tun_fd(s.vpn,s.tun[0])) {
        error(s,"internal_error","Could not initialize packet channel",true,false); return;
    }
    std::thread pump([&] { bridge(s); });
#endif
    state(s,"connected");
    int rc = openconnect_mainloop(s.vpn, 300, 10);
    bool requested_stop = s.stopping && !s.bridge_failed;
#ifndef _WIN32
    requested_stop = requested_stop || signal_stop;
#endif
    stop(s);
#ifdef _WIN32
    s.bridge->join();
#else
    pump.join();
#endif
    if (!s.reported_error) {
        if (requested_stop || !rc) state(s,"disconnected");
        else error(s,"network_unreachable","VPN session ended",true,false);
    }
}
int main(int argc, char **argv) {
#ifdef _WIN32
    if (argc != 3 || std::string(argv[1]) != "--packet-handle") return 2;
    HANDLE packet = INVALID_HANDLE_VALUE;
    try { packet = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(std::stoull(argv[2]))); }
    catch (...) { return 2; }
    if (GetFileType(packet) != FILE_TYPE_PIPE) return 2;
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2,2), &wsa)) return 2;
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
    control_fd = _dup(_fileno(stdout));
    if (control_fd < 0) { WSACleanup(); return 2; }
    _dup2(_fileno(stderr), _fileno(stdout));
#else
    (void)argv;
    if (argc != 1 || fcntl(3,F_GETFD) < 0) return 2;
    signal(SIGTERM,on_signal); signal(SIGINT,on_signal);
    // Third-party output must never contaminate the JSON control channel.
    control_fd = dup(STDOUT_FILENO);
    if (control_fd < 0) return 2;
    dup2(STDERR_FILENO,STDOUT_FILENO);
#endif
    Session s;
#ifdef _WIN32
    s.packet = packet;
#endif
    std::string line; char buf[4096]; bool hello = false, started = false;
    std::thread worker;
    int exit_code = 0;
    while (!s.stopping) {
#ifndef _WIN32
        if (signal_stop) { stop(s); break; }
        pollfd p{STDIN_FILENO,POLLIN,0};
        if (poll(&p,1,100) < 0 && errno != EINTR) break;
        if (p.revents & (POLLHUP | POLLERR)) { stop(s); break; }
        if (!(p.revents & POLLIN)) continue;
        ssize_t n = read(STDIN_FILENO,buf,sizeof(buf));
#else
        int n = _read(_fileno(stdin), buf, sizeof(buf));
#endif
        if (n <= 0) { stop(s); break; }
        for (int k=0;k<n;k++) {
            if (buf[k] != '\n') { line += buf[k]; if (line.size() > 1048576) { stop(s); break; } continue; }
            std::string parse_error; auto msg = j::parse(line,parse_error); line.clear();
            if (!msg || !msg->is_object()) { stop(s); break; }
            std::string type = field(*msg,"type");
            if (!hello) {
                if (type != "hello") { stop(s); break; }
                const Value *lo = msg->find("minProtocol"), *hi = msg->find("maxProtocol");
                if (!lo || !hi || !lo->is_int() || !hi->is_int() || lo->as_int() > 1 || hi->as_int() < 1) {
                    error(s,"unsupported_protocol","Protocol version 1 is required",false,false); exit_code=1; stop(s); break;
                }
                emit(s,Object{{"type","hello"},{"protocol",1},{"id","fortinet"},{"version","0.3.0"},{"features",Array{}}}); hello=true;
            } else if (type == "start" && !started) {
                started=true; const Value *cfg=msg->find("config"), *sec=msg->find("secrets");
                std::string gateway=cfg ? field(*cfg,"gateway") : "", username=cfg ? field(*cfg,"username") : "";
                std::string port_s=cfg ? field(*cfg,"port") : "", pin=cfg ? field(*cfg,"serverCert") : "";
                state(s,"connecting");
                int port=443;
                try { if (!port_s.empty()) { size_t pos=0; port=std::stoi(port_s,&pos); if (pos!=port_s.size()) port=0; } } catch (...) { port=0; }
                if (gateway.empty() || gateway.find_first_not_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-") != std::string::npos || username.empty() || port<1 || port>65535 || (!pin.empty() && pin.rfind("pin-sha256:",0)!=0)) {
                    error(s,"config_invalid","Gateway, username, port, or certificate pin is invalid",false,false); stop(s); break;
                }
                s.username=std::move(username); s.pin=std::move(pin); s.password=sec ? field(*sec,"password") : "";
                worker=std::thread([&s,gateway=std::move(gateway),port] { connect_worker(s,gateway,port); });
                msg->zeroize();
            } else if (type == "answer") {
                std::lock_guard<std::mutex> lock(s.answer_mu);
                if (field(*msg,"id") == s.pending) {
                    const Value *v=msg->find("values");
                    if (v && v->is_object() && !v->as_object().empty()) {
                        const auto &first=*v->as_object().begin();
                        if (first.second.is_string()) { s.answer=first.second.as_string(); s.answered=true; s.answer_cv.notify_all(); }
                    }
                }
                msg->zeroize();
            } else if (type == "stop") { stop(s); break; }
        }
    }
    stop(s);
    if (worker.joinable()) worker.join();
    if (s.vpn) openconnect_vpninfo_free(s.vpn);
#ifndef _WIN32
    if (s.tun[0]>=0) close(s.tun[0]);
    if (s.tun[1]>=0) close(s.tun[1]);
#endif
    protunel::secure_zero_string(s.password); protunel::secure_zero_string(s.answer);
#ifdef _WIN32
    WSACleanup();
#endif
    return exit_code;
}
