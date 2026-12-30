#include "ovpn_client.hpp"
#include "platform.hpp"
#include "tun_builder.hpp"

#include <algorithm>
#include <atomic>
#include <cctype>
#include <condition_variable>
#include <iostream>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <vector>

#include <openvpn/common/platform.hpp>
#define OPENVPN_CORE_API_VISIBILITY_HIDDEN
#include <client/ovpncli.cpp>

using namespace openvpn;

namespace protunel {

namespace {

std::string to_lower_copy(std::string_view sv)
{
    std::string out;
    out.reserve(sv.size());
    for (unsigned char c : sv)
        out.push_back(static_cast<char>(std::tolower(c)));
    return out;
}

bool contains_icase(std::string_view haystack, std::string_view needle)
{
    std::string h = to_lower_copy(haystack);
    std::string n = to_lower_copy(needle);
    return h.find(n) != std::string::npos;
}

std::string base64_encode_str(const std::string &in)
{
    static constexpr char kTable[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    out.reserve(((in.size() + 2) / 3) * 4);
    size_t i = 0;
    while (i + 3 <= in.size())
    {
        uint32_t v = (static_cast<uint8_t>(in[i]) << 16) |
                     (static_cast<uint8_t>(in[i + 1]) << 8) |
                     static_cast<uint8_t>(in[i + 2]);
        out.push_back(kTable[(v >> 18) & 0x3F]);
        out.push_back(kTable[(v >> 12) & 0x3F]);
        out.push_back(kTable[(v >> 6) & 0x3F]);
        out.push_back(kTable[v & 0x3F]);
        i += 3;
    }
    if (i < in.size())
    {
        uint32_t v = static_cast<uint8_t>(in[i]) << 16;
        if (i + 1 < in.size())
            v |= static_cast<uint8_t>(in[i + 1]) << 8;
        out.push_back(kTable[(v >> 18) & 0x3F]);
        out.push_back(kTable[(v >> 12) & 0x3F]);
        out.push_back(i + 1 < in.size() ? kTable[(v >> 6) & 0x3F] : '=');
        out.push_back('=');
    }
    return out;
}

StateError classify_event_error(const ClientAPI::Event &ev, bool used_session_token)
{
    const std::string &name = ev.name;
    const std::string detail = ev.info.empty() ? name : (name + ": " + ev.info);

    if (name == "SESSION_EXPIRED")
        return {"session_expired", detail, true, true};

    if (name == "AUTH_FAILED")
    {
        if (used_session_token)
            return {"session_expired", detail, true, true};
        return {"auth_failed", detail, true, true};
    }

    if (name == "NEED_CREDS" || name == "PROXY_NEED_CREDS")
        return {"auth_failed", detail, true, true};

    if (name == "CERT_VERIFY_FAIL" ||
        name == "SSL_CA_MD_TOO_WEAK" ||
        name == "SSL_CA_KEY_TOO_SMALL" ||
        name == "TLS_ALERT_UNKNOWN_CA" ||
        name == "TLS_ALERT_CERTIFICATE_EXPIRED" ||
        name == "TLS_ALERT_CERTIFICATE_REVOKED" ||
        name == "TLS_ALERT_BAD_CERTIFICATE" ||
        name == "TLS_ALERT_UNSUPPORTED_CERTIFICATE")
    {
        return {"cert_invalid", detail, false, false};
    }

    if (name == "TLS_VERSION_MIN" ||
        name == "TLS_ALERT_PROTOCOL_VERSION" ||
        name == "TLS_ALERT_HANDSHAKE_FAILURE" ||
        name == "TLS_SIGALG_DISALLOWED_OR_UNSUPPORTED")
    {
        return {"tls_handshake_failed", detail, false, false};
    }

    if (name == "TLS_ALERT_MISC")
        return {"tls_handshake_failed", detail, true, false};

    if (name == "CONNECTION_TIMEOUT" || name == "INACTIVE_TIMEOUT")
        return {"connection_timeout", detail, true, false};

    if (name == "CLIENT_HALT")
        return {"server_disconnected", detail, true, false};

    if (name == "PROXY_ERROR" || name == "RELAY_ERROR")
        return {"network_unreachable", detail, true, false};

    if (name == "TUN_SETUP_FAILED" || name == "TUN_IFACE_CREATE" ||
        name == "TUN_IFACE_DISABLED" || name == "TUN_HALT")
    {
        if (contains_icase(ev.info, "address") || contains_icase(ev.info, "pool"))
            return {"address_exhausted", detail, false, false};
        return {"internal_error", detail, true, false};
    }

    if (name == "CLIENT_SETUP" || name == "COMPRESS_ERROR" ||
        name == "UNSUPPORTED_FEATURE" || name == "EPKI_ERROR" ||
        name == "EPKI_INVALID_ALIAS" || name == "NTLM_MISSING_CRYPTO")
    {
        if (contains_icase(ev.info, "decrypt") || contains_icase(ev.info, "passphrase") ||
            contains_icase(ev.info, "private key") || contains_icase(ev.info, "password"))
            return {"key_passphrase_invalid", detail, true, true};
        return {"invalid_config", detail, false, false};
    }

    return {"internal_error", detail, false, false};
}

StateError classify_status_error(const ClientAPI::Status &st, bool used_session_token)
{
    const std::string detail = st.status.empty() ? st.message : (st.status + ": " + st.message);
    if (contains_icase(detail, "decrypt") || contains_icase(detail, "passphrase") ||
        contains_icase(detail, "bad password") || contains_icase(detail, "private_key"))
        return {"key_passphrase_invalid", detail, true, true};
    if (contains_icase(detail, "resolve") || contains_icase(detail, "host not found") ||
        contains_icase(detail, "dns"))
        return {"dns_failed", detail, true, false};
    if (contains_icase(detail, "unreachable") || contains_icase(detail, "connection refused"))
        return {"network_unreachable", detail, true, false};
    if (contains_icase(detail, "timeout") || contains_icase(detail, "timed out"))
        return {"connection_timeout", detail, true, false};
    if (contains_icase(detail, "cert"))
        return {"cert_invalid", detail, false, false};
    if (contains_icase(detail, "tls") || contains_icase(detail, "ssl"))
        return {"tls_handshake_failed", detail, false, false};
    if (contains_icase(detail, "auth"))
    {
        if (used_session_token)
            return {"session_expired", detail, true, true};
        return {"auth_failed", detail, true, true};
    }
    return {"internal_error", detail, false, false};
}

// OpenVPN's tun for protunel: no OS interface. The pushed network goes
// through the TunBuilderBase callbacks (collected for the `network` message)
// and packets go to and from the host's packet channel. The same code runs on
// Linux and Windows, unlike openvpn3's fd-based TunBuilder client.
class ExternTunClient : public TunClient
{
  public:
    using Ptr = RCPtr<ExternTunClient>;

    ExternTunClient(openvpn_io::io_context &ioc,
                    const ExternalTun::Config &config,
                    TunClientParent &parent,
                    TunBuilderBase *builder,
                    PacketChannel &packets,
                    std::function<void(bool)> set_established)
        : ioc_(ioc), config_(config), parent_(parent), builder_(builder), packets_(packets),
          set_established_(std::move(set_established)), state_(new TunProp::State())
    {
    }

    void tun_start(const OptionList &opt, TransportClient &transcli, CryptoDCSettings &) override
    {
        if (halt_)
            return;
        try
        {
            if (!builder_->tun_builder_new())
                throw std::runtime_error("tun_builder_new failed");
            parent_.tun_pre_tun_config();
            TunProp::configure_builder(builder_,
                                       state_.get(),
                                       config_.stats.get(),
                                       transcli.server_endpoint_addr(),
                                       config_.tun_prop,
                                       opt,
                                       nullptr,
                                       false);
            // Host packets arrive on the channel thread; OpenVPN wants them
            // on its own io_context. RCPtr counts without atomics, so the
            // channel thread must never copy or drop one: it only copies the
            // shared_ptr around it.
            packets_.attach([self = std::make_shared<Ptr>(this), ioc = &ioc_](std::vector<uint8_t> &&pkt) {
                openvpn_io::post(*ioc, [self, pkt = std::move(pkt)]() { (*self)->deliver(pkt); });
            });
            set_established_(true);
            parent_.tun_connected();
        }
        catch (const std::exception &e)
        {
            stop();
            parent_.tun_error(openvpn::Error::TUN_SETUP_FAILED, e.what());
        }
    }

    bool tun_send(BufferAllocated &buf) override
    {
        if (halt_)
            return false;
        packets_.send_to_host(buf.c_data(), buf.size());
        return true;
    }

    std::string tun_name() const override
    {
        return "protunel";
    }

    std::string vpn_ip4() const override
    {
        return state_->vpn_ip4_addr.specified() ? state_->vpn_ip4_addr.to_string() : "";
    }

    std::string vpn_ip6() const override
    {
        return state_->vpn_ip6_addr.specified() ? state_->vpn_ip6_addr.to_string() : "";
    }

    std::string vpn_gw4() const override
    {
        return state_->vpn_ip4_gw.specified() ? state_->vpn_ip4_gw.to_string() : "";
    }

    std::string vpn_gw6() const override
    {
        return state_->vpn_ip6_gw.specified() ? state_->vpn_ip6_gw.to_string() : "";
    }

    int vpn_mtu() const override
    {
        return state_->mtu;
    }

    void set_disconnect() override {}

    void stop() override
    {
        if (halt_)
            return;
        halt_ = true;
        // Drops the receiver, and with it this client's last self reference.
        packets_.detach();
        set_established_(false);
    }

  private:
    void deliver(const std::vector<uint8_t> &pkt)
    {
        if (halt_)
            return;
        BufferAllocated buf;
        (*config_.frame)[Frame::READ_TUN].prepare(buf);
        buf.write(pkt.data(), pkt.size());
        parent_.tun_recv(buf);
    }

    openvpn_io::io_context &ioc_;
    ExternalTun::Config config_;
    TunClientParent &parent_;
    TunBuilderBase *builder_;
    PacketChannel &packets_;
    std::function<void(bool)> set_established_;
    TunProp::State::Ptr state_;
    bool halt_ = false;
};

class ExternTunFactory : public TunClientFactory
{
  public:
    ExternTunFactory(const ExternalTun::Config &config,
                     TunBuilderBase *builder,
                     PacketChannel &packets,
                     std::function<void(bool)> set_established)
        : config_(config), builder_(builder), packets_(packets), set_established_(std::move(set_established))
    {
    }

    TunClient::Ptr new_tun_client_obj(openvpn_io::io_context &ioc, TunClientParent &parent, TransportClient *) override
    {
        return TunClient::Ptr(new ExternTunClient(ioc, config_, parent, builder_, packets_, set_established_));
    }

    bool supports_epoch_data() override
    {
        return true;
    }

  private:
    ExternalTun::Config config_;
    TunBuilderBase *builder_;
    PacketChannel &packets_;
    std::function<void(bool)> set_established_;
};

class OvpnClientCore : public ClientAPI::OpenVPNClient
{
  public:
    OvpnClientCore(ControlChannel &control, PacketChannel &packets)
        : control_(control), packets_(packets)
    {
    }

    ~OvpnClientCore() override
    {
        secure_zero_string(last_session_token_);
        secure_zero_string(pending_dc_cookie_);
    }

    void set_config_routes(std::vector<std::string> routes)
    {
        config_routes_ = std::move(routes);
    }

    void set_used_session_token(bool used) noexcept
    {
        used_session_token_ = used;
    }

    void request_stop(const std::optional<StateError> &err)
    {
        {
            std::lock_guard<std::mutex> lock(mu_);
            if (err && !stop_error_)
                stop_error_ = err;
            stop_requested_.store(true, std::memory_order_release);
            // Wake any synchronous prompt wait.
            prompt_cv_.notify_all();
        }
        stop();
    }

    bool is_stop_requested() const noexcept
    {
        return stop_requested_.load(std::memory_order_acquire);
    }

    std::optional<StateError> take_fatal_error()
    {
        std::lock_guard<std::mutex> lock(mu_);
        if (stop_error_)
            return stop_error_;
        return fatal_error_;
    }

    bool has_pending_dynamic_challenge() const
    {
        std::lock_guard<std::mutex> lock(mu_);
        return !pending_dc_cookie_.empty();
    }

    std::pair<std::string, ClientAPI::DynamicChallenge> take_dynamic_challenge()
    {
        std::lock_guard<std::mutex> lock(mu_);
        auto out = std::make_pair(pending_dc_cookie_, pending_dc_);
        secure_zero_string(pending_dc_cookie_);
        pending_dc_ = ClientAPI::DynamicChallenge{};
        return out;
    }

    void reset_for_retry()
    {
        std::lock_guard<std::mutex> lock(mu_);
        fatal_error_.reset();
        tun_established_ = false;
    }

    // Synchronous prompt used before connect() or between dynamic challenge rounds.
    std::optional<AnswerMessage> request_prompt_sync(const std::optional<std::string> &message,
                                                     const std::vector<PromptField> &fields)
    {
        std::string id;
        {
            std::lock_guard<std::mutex> lock(mu_);
            if (stop_requested_.load(std::memory_order_acquire))
                return std::nullopt;
            id = "prompt-" + std::to_string(++prompt_seq_);
            active_prompt_id_ = id;
            active_prompt_is_cr_text_ = false;
            pending_answer_.reset();
        }

        if (!control_.emit_prompt(id, message, fields))
            return std::nullopt;

        std::unique_lock<std::mutex> lock(mu_);
        prompt_cv_.wait(lock, [this]() {
            return pending_answer_.has_value() || stop_requested_.load(std::memory_order_acquire);
        });

        active_prompt_id_.clear();
        if (stop_requested_.load(std::memory_order_acquire) || !pending_answer_)
            return std::nullopt;

        AnswerMessage ans = std::move(*pending_answer_);
        pending_answer_.reset();
        return ans;
    }

    // Called by the control reader thread when an `answer` arrives on stdin.
    void deliver_answer(AnswerMessage &&answer)
    {
        bool send_cr = false;
        std::string cr_val;
        {
            std::lock_guard<std::mutex> lock(mu_);
            if (active_prompt_id_.empty() || answer.id != active_prompt_id_)
            {
                // Section 4.3.3: ignore answer whose id does not match active pending prompt.
                answer.zeroize();
                return;
            }
            for (const auto &[k, v] : answer.values)
                control_.register_secret(v);

            if (active_prompt_is_cr_text_)
            {
                active_prompt_id_.clear();
                active_prompt_is_cr_text_ = false;
                auto it = answer.values.find("response");
                if (it != answer.values.end())
                    cr_val = it->second;
                answer.zeroize();
                send_cr = true;
            }
            else
            {
                pending_answer_ = std::move(answer);
                prompt_cv_.notify_all();
            }
        }

        if (send_cr)
        {
            std::string b64 = base64_encode_str(cr_val);
            secure_zero_string(cr_val);
            std::string cc = "CR_RESPONSE," + b64;
            secure_zero_string(b64);
            post_cc_msg(cc);
            secure_zero_string(cc);
        }
    }

    // --- TunBuilderBase callbacks ---

    bool tun_builder_new() override
    {
        tun_state_.reset();
        return true;
    }

    bool tun_builder_set_layer(int layer) override
    {
        return layer == 3 || layer == 0;
    }

    bool tun_builder_set_remote_address(const std::string &, bool) override
    {
        return true;
    }

    bool tun_builder_add_address(const std::string &address,
                                 int prefix_length,
                                 const std::string &,
                                 bool,
                                 bool) override
    {
        tun_state_.add_address(address, prefix_length);
        return true;
    }

    bool tun_builder_set_route_metric_default(int) override
    {
        return true;
    }

    bool tun_builder_add_route(const std::string &address,
                               int prefix_length,
                               int,
                               bool) override
    {
        tun_state_.add_route(address, prefix_length);
        return true;
    }

    bool tun_builder_exclude_route(const std::string &address,
                                   int prefix_length,
                                   int,
                                   bool) override
    {
        tun_state_.exclude_route(address, prefix_length);
        return true;
    }

    bool tun_builder_reroute_gw(bool ipv4, bool ipv6, unsigned int) override
    {
        tun_state_.set_reroute_gw(ipv4, ipv6);
        return true;
    }

    bool tun_builder_set_dns_options(const DnsOptions &opts) override
    {
        for (const auto &[priority, server] : opts.servers)
        {
            (void)priority;
            for (const auto &addr : server.addresses)
                tun_state_.add_dns_server(addr.address);
            for (const auto &dom : server.domains)
                tun_state_.add_dns_domain(dom.domain);
        }
        for (const auto &dom : opts.search_domains)
            tun_state_.add_dns_domain(dom.domain);
        return true;
    }

    bool tun_builder_set_mtu(int mtu) override
    {
        tun_state_.set_mtu(mtu);
        return true;
    }

    bool tun_builder_set_session_name(const std::string &) override
    {
        return true;
    }

    bool tun_builder_add_proxy_bypass(const std::string &) override
    {
        return true;
    }

    bool tun_builder_add_wins_server(const std::string &) override
    {
        return true;
    }

    // Unused: the external tun (above) is the only tun, and it never asks
    // for a file descriptor.
    int tun_builder_establish() override
    {
        return -1;
    }

    TunClientFactory *new_tun_factory(const ExternalTun::Config &conf, const OptionList &) override
    {
        return new ExternTunFactory(conf, this, packets_, [this](bool up) {
            std::lock_guard<std::mutex> lock(mu_);
            tun_established_ = up;
        });
    }

    bool socket_protect(openvpn_io::detail::socket_type, std::string, bool) override
    {
        return true;
    }

    // --- ClientAPI::OpenVPNClient callbacks ---

    void event(const ClientAPI::Event &ev) override
    {
        if (ev.name == "CONNECTED")
        {
            handle_connected();
            return;
        }

        if (ev.name == "RECONNECTING")
        {
            if (control_.current_phase() == Phase::Connected)
            {
                std::optional<StateError> re_err;
                {
                    std::lock_guard<std::mutex> lock(mu_);
                    re_err = last_nonfatal_error_;
                    last_nonfatal_error_.reset();
                }
                control_.emit_state(Phase::Reconnecting, re_err);
            }
            else
            {
                control_.emit_log("info", "reconnecting: " + ev.info);
            }
            return;
        }

        if (ev.name == "DYNAMIC_CHALLENGE")
        {
            ClientAPI::DynamicChallenge dc;
            if (ClientAPI::OpenVPNClientHelper::parse_dynamic_challenge(ev.info, dc))
            {
                std::lock_guard<std::mutex> lock(mu_);
                pending_dc_cookie_ = ev.info;
                pending_dc_ = std::move(dc);
                return;
            }
            std::lock_guard<std::mutex> lock(mu_);
            fatal_error_ = StateError{"auth_failed", "malformed dynamic challenge", true, true};
            return;
        }

        if (ev.name == "INFO")
        {
            handle_info_event(ev.info);
            return;
        }

        if (ev.name == "DISCONNECTED")
        {
            return;
        }

        if (ev.fatal)
        {
            StateError err = classify_event_error(ev, used_session_token_);
            {
                std::lock_guard<std::mutex> lock(mu_);
                if (!fatal_error_)
                    fatal_error_ = err;
            }
            control_.emit_log("error", "fatal event " + ev.name + ": " + ev.info);
            return;
        }

        if (ev.error)
        {
            StateError err = classify_event_error(ev, used_session_token_);
            {
                std::lock_guard<std::mutex> lock(mu_);
                last_nonfatal_error_ = err;
            }
            control_.emit_log("warn", "non-fatal event " + ev.name + ": " + ev.info);
            return;
        }

        control_.emit_log("debug", "event " + ev.name + (ev.info.empty() ? "" : (": " + ev.info)));
    }

    void acc_event(const ClientAPI::AppCustomControlMessageEvent &) override
    {
    }

    void log(const ClientAPI::LogInfo &li) override
    {
        std::string text = li.text;
        while (!text.empty() && (text.back() == '\n' || text.back() == '\r'))
            text.pop_back();
        if (text.empty())
            return;
        std::string safe = control_.redact(text);
        {
            std::lock_guard<std::mutex> lock(stderr_mu_);
            std::cerr << safe << '\n' << std::flush;
        }
        control_.emit_log("debug", safe);
    }

    void clock_tick() override
    {
        if (stop_requested_.load(std::memory_order_acquire))
            return;

        // Emit outer transport byte counters at most at 1 Hz while active.
        if (control_.current_phase() == Phase::Connected)
        {
            ClientAPI::TransportStats ts = transport_stats();
            if (ts.bytesIn >= 0 && ts.bytesOut >= 0)
                control_.emit_stats(static_cast<int64_t>(ts.bytesIn),
                                    static_cast<int64_t>(ts.bytesOut));
        }

        // Check for newly issued or rotated auth-token.
        maybe_emit_session_token();
    }

    void external_pki_cert_request(ClientAPI::ExternalPKICertRequest &req) override
    {
        req.error = true;
        req.errorText = "external PKI not supported";
    }

    void external_pki_sign_request(ClientAPI::ExternalPKISignRequest &req) override
    {
        req.error = true;
        req.errorText = "external PKI not supported";
    }

    bool pause_on_connection_timeout() override
    {
        return false;
    }

  protected:
    void connect_run() override
    {
        if (stop_requested_.load(std::memory_order_acquire))
            stop();
        ClientAPI::OpenVPNClient::connect_run();
    }

  private:
    void maybe_emit_session_token()
    {
        if (!control_.has_feature("session-token"))
            return;
        ClientAPI::SessionToken tok;
        if (session_token(tok) && !tok.session_id.empty())
        {
            if (tok.session_id != last_session_token_)
            {
                secure_zero_string(last_session_token_);
                last_session_token_ = tok.session_id;
                control_.emit_session(tok.session_id);
            }
            secure_zero_string(tok.session_id);
            secure_zero_string(tok.username);
        }
    }

    void handle_connected()
    {
        bool established;
        {
            std::lock_guard<std::mutex> lock(mu_);
            established = tun_established_;
        }
        if (!established || !packets_.is_attached())
        {
            StateError err{"internal_error", "CONNECTED received without established tun", true, false};
            {
                std::lock_guard<std::mutex> lock(mu_);
                fatal_error_ = err;
            }
            stop();
            return;
        }

        TunSnapshot snap = tun_state_.finalize(config_routes_);

        // Fallback to connection_info() if tun_builder_add_address was not called.
        if (snap.addresses.empty())
        {
            ClientAPI::ConnectionInfo ci = connection_info();
            if (!ci.vpnIp4.empty())
                snap.addresses.push_back(ci.vpnIp4 + "/32");
            if (!ci.vpnIp6.empty())
                snap.addresses.push_back(ci.vpnIp6 + "/128");
            if (!snap.addresses.empty())
            {
                bool has_v6 = !ci.vpnIp6.empty();
                if (has_v6 && snap.mtu < 1280)
                    snap.mtu = 1280;
            }
        }

        if (snap.addresses.empty())
        {
            StateError err{"address_exhausted", "VPN gateway assigned no client IP address", false, false};
            {
                std::lock_guard<std::mutex> lock(mu_);
                fatal_error_ = err;
            }
            stop();
            return;
        }

        // Update packet framing MTU bound before emitting network + connected.
        packets_.set_effective_mtu(snap.mtu);

        // Emit session token if server pushed auth-token.
        maybe_emit_session_token();

        // Section 5.2 & 7.2: emit `network` before `state: connected` (and on soft PUSH_UPDATE
        // while already connected, emit `network` without re-emitting `state: connected`).
        control_.emit_network(snap);
        if (control_.current_phase() != Phase::Connected)
            control_.emit_state(Phase::Connected);
    }

    void handle_info_event(const std::string &info)
    {
        if (info.rfind("CR_TEXT:", 0) == 0)
        {
            // Format: CR_TEXT:<flags>:<challenge text>
            std::string rest = info.substr(8);
            bool echo = false;
            bool required = true;
            std::string prompt_text = rest;
            auto sep = rest.find(':');
            if (sep != std::string::npos)
            {
                std::string flags = rest.substr(0, sep);
                prompt_text = rest.substr(sep + 1);
                if (flags.find('E') != std::string::npos)
                    echo = true;
                if (flags.find('R') == std::string::npos)
                    required = false;
            }

            std::string id;
            {
                std::lock_guard<std::mutex> lock(mu_);
                id = "prompt-" + std::to_string(++prompt_seq_);
                active_prompt_id_ = id;
                active_prompt_is_cr_text_ = true;
            }

            PromptField field;
            field.name = "response";
            field.kind = echo ? "text" : "otp";
            field.label = prompt_text.empty() ? "Verification Code" : prompt_text;
            field.required = required;

            control_.emit_prompt(id, prompt_text, {field});
            return;
        }

        if (info.rfind("WEB_AUTH:", 0) == 0 || info.rfind("OPEN_URL:", 0) == 0)
        {
            // Section 4.2: webview-auth is not active -> unsupported_auth (non-retryable).
            StateError err{
                "unsupported_auth",
                "Gateway requested browser/SSO authentication, which is not active in this session",
                false,
                false,
            };
            {
                std::lock_guard<std::mutex> lock(mu_);
                if (!fatal_error_)
                    fatal_error_ = err;
            }
            stop();
            return;
        }

        control_.emit_log("info", "server info: " + info);
    }

    ControlChannel &control_;
    PacketChannel &packets_;
    TunBuilderState tun_state_;
    std::vector<std::string> config_routes_;

    mutable std::mutex mu_;
    std::mutex stderr_mu_;
    std::condition_variable prompt_cv_;

    std::atomic<bool> stop_requested_{false};
    bool tun_established_ = false;
    bool used_session_token_ = false;

    uint64_t prompt_seq_ = 0;
    std::string active_prompt_id_;
    bool active_prompt_is_cr_text_ = false;
    std::optional<AnswerMessage> pending_answer_;

    std::string pending_dc_cookie_;
    ClientAPI::DynamicChallenge pending_dc_;

    std::optional<StateError> fatal_error_;
    std::optional<StateError> stop_error_;
    std::optional<StateError> last_nonfatal_error_;

    std::string last_session_token_;
};

} // namespace

struct OvpnSession::Impl
{
    ControlChannel &control;
    PacketChannel &packets;
    ClientAPI::OpenVPNClientHelper helper;
    OvpnClientCore client;

    Impl(ControlChannel &c, PacketChannel &p) : control(c), packets(p), client(c, p) {}
};

OvpnSession::OvpnSession(ControlChannel &control, PacketChannel &packets)
    : impl_(std::make_unique<Impl>(control, packets))
{
}

OvpnSession::~OvpnSession() = default;

void OvpnSession::deliver_answer(AnswerMessage &&answer)
{
    impl_->client.deliver_answer(std::move(answer));
}

void OvpnSession::request_stop(const std::optional<StateError> &error)
{
    impl_->client.request_stop(error);
}

int OvpnSession::run(BuiltProfile &profile)
{
    auto &control = impl_->control;
    auto &client = impl_->client;

    // Install Log::Context on this thread BEFORE eval_config/provide_creds so any
    // OPENVPN_LOG calls route to client.log() instead of stdout.
    Log::Context log_context(&client);

    client.set_config_routes(profile.config_routes);
    client.set_used_session_token(profile.used_session_token);

    ClientAPI::Config cfg;
    cfg.content = profile.content;
    cfg.compressionMode = profile.compression_mode;
    cfg.enableLegacyAlgorithms = profile.enable_legacy_algorithms;
    cfg.enableNonPreferredDCAlgorithms = profile.enable_non_preferred_dc_algorithms;
    cfg.privateKeyPassword = profile.key_passphrase;
    cfg.proxyUsername = profile.http_proxy_user;
    cfg.proxyPassword = profile.http_proxy_password;
    cfg.info = true;
    cfg.tunPersist = false;
    cfg.dco = false;
    cfg.clockTickMS = 1000;
    cfg.guiVersion = std::string("protunel-") + PROTUNEL_PLUGIN_ID + " " + PROTUNEL_PLUGIN_VERSION;
    cfg.ssoMethods = "crtext";

    ClientAPI::EvalConfig eval = client.eval_config(cfg);
    if (eval.error)
    {
        secure_zero_string(cfg.content);
        secure_zero_string(cfg.privateKeyPassword);
        secure_zero_string(cfg.proxyPassword);
        StateError err;
        if (contains_icase(eval.message, "passphrase") || contains_icase(eval.message, "decrypt"))
            err = {"key_passphrase_invalid", eval.message, true, true};
        else
            err = {"invalid_config", eval.message, false, false};
        control.emit_state(Phase::Disconnected, err);
        return 1;
    }

    // Enter connecting phase before any interactive prompts or network I/O.
    control.emit_state(Phase::Connecting);

    // If private key requires a passphrase and none was supplied in secrets, prompt for it.
    if (eval.privateKeyPasswordRequired && cfg.privateKeyPassword.empty())
    {
        PromptField f;
        f.name = "keyPassphrase";
        f.kind = "password";
        f.label = "Private Key Passphrase";
        f.required = true;

        auto ans = client.request_prompt_sync("Enter passphrase for the private key", {f});
        if (!ans)
        {
            secure_zero_string(cfg.content);
            secure_zero_string(cfg.privateKeyPassword);
            secure_zero_string(cfg.proxyPassword);
            control.emit_state(Phase::Disconnected, client.take_fatal_error());
            return client.take_fatal_error().has_value() ? 1 : 0;
        }
        auto it = ans->values.find("keyPassphrase");
        if (it != ans->values.end())
            cfg.privateKeyPassword = it->second;
        ans->zeroize();

        // Re-evaluate with supplied passphrase.
        eval = client.eval_config(cfg);
        if (eval.error)
        {
            secure_zero_string(cfg.content);
            secure_zero_string(cfg.privateKeyPassword);
            secure_zero_string(cfg.proxyPassword);
            control.emit_state(Phase::Disconnected,
                               StateError{"key_passphrase_invalid", eval.message, true, true});
            return 1;
        }
    }

    // Prepare credentials (username/password/static challenge).
    ClientAPI::ProvideCreds creds;
    creds.username = !eval.userlockedUsername.empty() ? eval.userlockedUsername : profile.username;
    creds.password = profile.password;
    creds.http_proxy_user = profile.http_proxy_user;
    creds.http_proxy_pass = profile.http_proxy_password;

    if (!eval.autologin)
    {
        std::vector<PromptField> fields;
        if (creds.username.empty())
        {
            PromptField f;
            f.name = "username";
            f.kind = "text";
            f.label = "Username";
            f.required = true;
            fields.push_back(std::move(f));
        }
        if (creds.password.empty())
        {
            PromptField f;
            f.name = "password";
            f.kind = "password";
            f.label = "Password";
            f.required = true;
            fields.push_back(std::move(f));
        }
        if (!eval.staticChallenge.empty())
        {
            PromptField f;
            f.name = "response";
            f.kind = eval.staticChallengeEcho ? "text" : "otp";
            f.label = eval.staticChallenge;
            f.required = true;
            fields.push_back(std::move(f));
        }

        if (!fields.empty())
        {
            std::optional<std::string> msg;
            if (!eval.staticChallenge.empty())
                msg = eval.staticChallenge;
            else
                msg = "VPN authentication required";

            auto ans = client.request_prompt_sync(msg, fields);
            if (!ans)
            {
                secure_zero_string(cfg.content);
                secure_zero_string(cfg.privateKeyPassword);
                secure_zero_string(cfg.proxyPassword);
                secure_zero_string(creds.password);
                secure_zero_string(creds.http_proxy_pass);
                control.emit_state(Phase::Disconnected, client.take_fatal_error());
                return client.take_fatal_error().has_value() ? 1 : 0;
            }
            if (auto it = ans->values.find("username"); it != ans->values.end())
                creds.username = it->second;
            if (auto it = ans->values.find("password"); it != ans->values.end())
                creds.password = it->second;
            if (auto it = ans->values.find("response"); it != ans->values.end())
                creds.response = it->second;
            ans->zeroize();
        }
    }

    // Zeroize cfg.content now that OpenVPN 3 has parsed it in eval_config().
    secure_zero_string(cfg.content);
    secure_zero_string(cfg.privateKeyPassword);
    secure_zero_string(cfg.proxyPassword);

    // Connect loop (iterates only when responding to a DYNAMIC_CHALLENGE).
    int exit_code = 0;
    for (;;)
    {
        if (!eval.autologin || !creds.dynamicChallengeCookie.empty() ||
            !creds.http_proxy_user.empty())
        {
            ClientAPI::Status cred_st = client.provide_creds(creds);
            if (cred_st.error)
            {
                StateError err{"invalid_config", cred_st.message, false, false};
                control.emit_state(Phase::Disconnected, err);
                exit_code = 1;
                break;
            }
        }

        ClientAPI::Status st = client.connect();

        // Check if OpenVPN 3 exited connect() because of a DYNAMIC_CHALLENGE.
        if (!client.is_stop_requested() && client.has_pending_dynamic_challenge())
        {
            auto [cookie, dc] = client.take_dynamic_challenge();
            client.reset_for_retry();

            PromptField f;
            f.name = "response";
            f.kind = dc.echo ? "text" : "otp";
            f.label = dc.challenge.empty() ? "One-Time Code" : dc.challenge;
            f.required = dc.responseRequired;

            auto ans = client.request_prompt_sync(dc.challenge, {f});
            if (!ans)
            {
                secure_zero_string(cookie);
                auto err = client.take_fatal_error();
                control.emit_state(Phase::Disconnected, err);
                exit_code = err.has_value() ? 1 : 0;
                break;
            }

            secure_zero_string(creds.response);
            secure_zero_string(creds.dynamicChallengeCookie);
            creds.dynamicChallengeCookie = std::move(cookie);
            if (auto it = ans->values.find("response"); it != ans->values.end())
                creds.response = it->second;
            ans->zeroize();
            continue;
        }

        // Clean stop requested via stop / stdin EOF / SIGTERM.
        if (client.is_stop_requested())
        {
            auto err = client.take_fatal_error();
            control.emit_state(Phase::Disconnected, err);
            exit_code = err.has_value() ? 1 : 0;
            break;
        }

        // Fatal event or connect() error.
        auto err = client.take_fatal_error();
        if (!err && st.error)
            err = classify_status_error(st, profile.used_session_token);

        if (err)
        {
            control.emit_state(Phase::Disconnected, err);
            exit_code = 1;
        }
        else
        {
            control.emit_state(Phase::Disconnected);
            exit_code = 0;
        }
        break;
    }

    secure_zero_string(creds.password);
    secure_zero_string(creds.response);
    secure_zero_string(creds.dynamicChallengeCookie);
    secure_zero_string(creds.http_proxy_pass);
    return exit_code;
}

} // namespace protunel
