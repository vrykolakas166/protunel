#include "control_channel.hpp"
#include "platform.hpp"

#ifdef _WIN32
#include <io.h>
#endif

#include <algorithm>
#include <cerrno>
#include <cstring>

namespace protunel {

void StartMessage::zeroize() noexcept
{
    for (auto &[k, v] : secrets)
        secure_zero_string(v);
    secrets.clear();
    if (session_token)
    {
        secure_zero_string(*session_token);
        session_token.reset();
    }
    for (auto &[k, v] : config)
        v.zeroize();
    config.clear();
}

void AnswerMessage::zeroize() noexcept
{
    for (auto &[k, v] : values)
        secure_zero_string(v);
    values.clear();
}

void SecretRedactor::add_secret(const std::string &secret)
{
    if (secret.size() < 4)
        return;
    std::lock_guard<std::mutex> lock(mu_);
    if (std::find(secrets_.begin(), secrets_.end(), secret) == secrets_.end())
        secrets_.push_back(secret);
}

std::string SecretRedactor::redact(std::string text) const
{
    std::lock_guard<std::mutex> lock(mu_);
    for (const auto &s : secrets_)
    {
        if (s.empty())
            continue;
        size_t pos = 0;
        while ((pos = text.find(s, pos)) != std::string::npos)
        {
            text.replace(pos, s.size(), "[REDACTED]");
            pos += 10;
        }
    }
    return text;
}

void SecretRedactor::clear() noexcept
{
    std::lock_guard<std::mutex> lock(mu_);
    for (auto &s : secrets_)
        secure_zero_string(s);
    secrets_.clear();
}

#ifdef _WIN32
namespace {
// The private control output (the real stdout), once stdout points at stderr.
HANDLE g_control_out = INVALID_HANDLE_VALUE;
} // namespace
#endif

int ControlChannel::redirect_stdout_to_stderr()
{
#ifdef _WIN32
    HANDLE out = ::GetStdHandle(STD_OUTPUT_HANDLE);
    HANDLE err = ::GetStdHandle(STD_ERROR_HANDLE);
    if (out == INVALID_HANDLE_VALUE || out == nullptr)
        return -1;
    HANDLE priv = INVALID_HANDLE_VALUE;
    if (!::DuplicateHandle(::GetCurrentProcess(), out, ::GetCurrentProcess(), &priv, 0, FALSE, DUPLICATE_SAME_ACCESS))
        return -1;
    // Library writes to stdout (Win32 or CRT) now land on stderr.
    ::SetStdHandle(STD_OUTPUT_HANDLE, err);
    ::_dup2(2, 1);
    g_control_out = priv;
    return 0;
#else
    int private_out = ::fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 10);
    if (private_out < 0)
        return -1;
    // Redirect fd 1 to stderr so any accidental C/C++ library stdout writes cannot corrupt JSONL.
    if (::dup2(STDERR_FILENO, STDOUT_FILENO) < 0)
    {
        ::close(private_out);
        return -1;
    }
    return private_out;
#endif
}

ControlChannel::ControlChannel(int control_out_fd) : out_fd_(control_out_fd) {}

ControlChannel::~ControlChannel()
{
    clear_secrets();
#ifndef _WIN32
    if (out_fd_ >= 0)
    {
        ::close(out_fd_);
        out_fd_ = -1;
    }
#endif
}

void ControlChannel::register_secret(const std::string &secret)
{
    redactor_.add_secret(secret);
}

void ControlChannel::clear_secrets() noexcept
{
    redactor_.clear();
}

std::string ControlChannel::redact(const std::string &text) const
{
    return redactor_.redact(text);
}

void ControlChannel::set_active_features(const std::set<std::string> &features)
{
    std::lock_guard<std::mutex> lock(state_mu_);
    active_features_ = features;
}

bool ControlChannel::has_feature(const std::string &feature) const
{
    std::lock_guard<std::mutex> lock(state_mu_);
    return active_features_.count(feature) > 0;
}

Phase ControlChannel::current_phase() const noexcept
{
    std::lock_guard<std::mutex> lock(state_mu_);
    return phase_;
}

bool ControlChannel::is_disconnected() const noexcept
{
    std::lock_guard<std::mutex> lock(state_mu_);
    return phase_ == Phase::Disconnected;
}

bool ControlChannel::write_line(const std::string &json_line)
{
#ifdef _WIN32
    if (g_control_out == INVALID_HANDLE_VALUE)
        return false;
    std::string framed = json_line;
    framed.push_back('\n');
    if (framed.size() > kMaxControlLineBytes)
        return false;
    std::lock_guard<std::mutex> lock(write_mu_);
    size_t written = 0;
    while (written < framed.size())
    {
        DWORD n = 0;
        if (!::WriteFile(g_control_out, framed.data() + written, static_cast<DWORD>(framed.size() - written), &n, nullptr) || n == 0)
            return false;
        written += n;
    }
    return true;
#else
    if (out_fd_ < 0)
        return false;

    std::string framed = json_line;
    framed.push_back('\n');
    if (framed.size() > kMaxControlLineBytes)
        return false;

    std::lock_guard<std::mutex> lock(write_mu_);
    size_t written = 0;
    while (written < framed.size())
    {
        ssize_t n = ::write(out_fd_, framed.data() + written, framed.size() - written);
        if (n > 0)
        {
            written += static_cast<size_t>(n);
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue;
        return false;
    }
    return true;
#endif
}

namespace {

const char *phase_to_string(Phase p)
{
    switch (p)
    {
    case Phase::Connecting:
        return "connecting";
    case Phase::Connected:
        return "connected";
    case Phase::Reconnecting:
        return "reconnecting";
    case Phase::Disconnected:
        return "disconnected";
    case Phase::Initial:
        break;
    }
    return "disconnected";
}

bool is_valid_transition(Phase from, Phase to)
{
    if (from == Phase::Disconnected)
        return false;
    switch (from)
    {
    case Phase::Initial:
        return to == Phase::Connecting || to == Phase::Disconnected;
    case Phase::Connecting:
        return to == Phase::Connected || to == Phase::Disconnected;
    case Phase::Connected:
        return to == Phase::Reconnecting || to == Phase::Disconnected;
    case Phase::Reconnecting:
        return to == Phase::Connected || to == Phase::Disconnected;
    case Phase::Disconnected:
        return false;
    }
    return false;
}

std::string truncate_utf8_safe(std::string s, size_t max_bytes)
{
    if (s.size() <= max_bytes)
        return s;
    size_t cut = max_bytes;
    while (cut > 0 && (static_cast<unsigned char>(s[cut]) & 0xC0) == 0x80)
        --cut;
    s.resize(cut);
    return s;
}

} // namespace

bool ControlChannel::emit_hello(int protocol,
                                const std::string &id,
                                const std::string &version,
                                const std::vector<std::string> &features)
{
    json::Object obj;
    obj["type"] = "hello";
    obj["protocol"] = protocol;
    obj["id"] = id;
    obj["version"] = version;
    json::Array feat_arr;
    feat_arr.reserve(features.size());
    for (const auto &f : features)
        feat_arr.emplace_back(f);
    obj["features"] = std::move(feat_arr);
    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_state(Phase phase, const std::optional<StateError> &error)
{
    {
        std::lock_guard<std::mutex> lock(state_mu_);
        if (!is_valid_transition(phase_, phase))
            return false;
        phase_ = phase;
    }

    json::Object obj;
    obj["type"] = "state";
    obj["phase"] = phase_to_string(phase);

    // Per Section 4.4.2: error MUST be omitted when phase is connecting or connected.
    if (error && (phase == Phase::Disconnected || phase == Phase::Reconnecting))
    {
        json::Object err_obj;
        err_obj["code"] = error->code;
        err_obj["message"] = truncate_utf8_safe(redact(error->message), 8192);
        err_obj["retryable"] = error->retryable;
        err_obj["interactive"] = error->interactive;
        obj["error"] = std::move(err_obj);
    }

    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_network(const TunSnapshot &net)
{
    json::Object obj;
    obj["type"] = "network";

    auto to_arr = [](const std::vector<std::string> &v) {
        json::Array a;
        a.reserve(v.size());
        for (const auto &s : v)
            a.emplace_back(s);
        return a;
    };

    obj["addresses"] = to_arr(net.addresses);
    obj["routes"] = to_arr(net.routes);
    obj["excludedRoutes"] = to_arr(net.excluded_routes);
    obj["dnsServers"] = to_arr(net.dns_servers);
    obj["dnsDomains"] = to_arr(net.dns_domains);
    obj["mtu"] = net.mtu;

    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_prompt(const std::string &id,
                                 const std::optional<std::string> &message,
                                 const std::vector<PromptField> &fields)
{
    json::Object obj;
    obj["type"] = "prompt";
    obj["id"] = id;
    if (message && !message->empty())
        obj["message"] = truncate_utf8_safe(redact(*message), 2048);

    json::Array arr;
    arr.reserve(fields.size());
    for (const auto &f : fields)
    {
        json::Object fo;
        fo["name"] = f.name;
        fo["kind"] = f.kind;
        fo["label"] = f.label;
        if (f.kind == "choice")
        {
            json::Array opts;
            opts.reserve(f.options.size());
            for (const auto &opt : f.options)
            {
                json::Object oo;
                oo["value"] = opt.value;
                oo["label"] = opt.label;
                opts.emplace_back(std::move(oo));
            }
            fo["options"] = std::move(opts);
        }
        if (f.default_value && f.kind != "password" && f.kind != "otp")
            fo["default"] = *f.default_value;
        if (f.required.has_value())
            fo["required"] = *f.required;
        arr.emplace_back(std::move(fo));
    }
    obj["fields"] = std::move(arr);
    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_session(const std::string &token)
{
    if (token.empty() || token.size() > 65536)
        return false;
    if (!has_feature("session-token"))
        return false;
    register_secret(token);
    json::Object obj;
    obj["type"] = "session";
    obj["token"] = token;
    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_stats(int64_t bytes_in, int64_t bytes_out)
{
    {
        std::lock_guard<std::mutex> lock(state_mu_);
        if (bytes_in < last_bytes_in_)
            bytes_in = last_bytes_in_;
        if (bytes_out < last_bytes_out_)
            bytes_out = last_bytes_out_;
        if (bytes_in == last_bytes_in_ && bytes_out == last_bytes_out_)
            return true;
        last_bytes_in_ = bytes_in;
        last_bytes_out_ = bytes_out;
    }
    json::Object obj;
    obj["type"] = "stats";
    obj["bytesIn"] = bytes_in;
    obj["bytesOut"] = bytes_out;
    return write_line(json::dump(json::Value(std::move(obj))));
}

bool ControlChannel::emit_log(const std::string &level, const std::string &message)
{
    if (is_disconnected())
        return false;
    json::Object obj;
    obj["type"] = "log";
    obj["level"] = level;
    obj["message"] = truncate_utf8_safe(redact(message), 32768);
    return write_line(json::dump(json::Value(std::move(obj))));
}

IncomingMessage ControlChannel::read_message(int signal_fd, int timeout_ms)
{
#ifdef _WIN32
    // stdin is an anonymous pipe: PeekNamedPipe tells whether a read would
    // block, so the timeout and the wake flag can be honoured without a
    // second thread.
    HANDLE in = ::GetStdHandle(STD_INPUT_HANDLE);
    const ULONGLONG deadline = timeout_ms >= 0 ? ::GetTickCount64() + static_cast<ULONGLONG>(timeout_ms) : 0;
    for (;;)
    {
        auto nl = read_buf_.find('\n');
        if (nl != std::string::npos)
        {
            if (nl + 1 > kMaxControlLineBytes)
            {
                IncomingMessage err;
                err.kind = IncomingKind::ProtocolError;
                err.error_detail = "control message exceeded 1 MiB limit";
                return err;
            }
            std::string line = read_buf_.substr(0, nl);
            read_buf_.erase(0, nl + 1);
            if (!line.empty() && line.back() == '\r')
                line.pop_back();
            auto res = parse_line(line);
            secure_zero_string(line);
            return res;
        }
        if (read_buf_.size() >= kMaxControlLineBytes)
        {
            IncomingMessage err;
            err.kind = IncomingKind::ProtocolError;
            err.error_detail = "control message exceeded 1 MiB limit without newline";
            return err;
        }
        if (signal_fd >= 0 && detail::g_win_wake.load())
        {
            IncomingMessage sig;
            sig.kind = IncomingKind::Signal;
            return sig;
        }
        DWORD avail = 0;
        if (!::PeekNamedPipe(in, nullptr, 0, nullptr, &avail, nullptr))
        {
            IncomingMessage eof; // broken pipe: protunel closed stdin
            eof.kind = IncomingKind::Eof;
            return eof;
        }
        if (avail == 0)
        {
            if (timeout_ms >= 0 && ::GetTickCount64() >= deadline)
            {
                IncomingMessage err;
                err.kind = IncomingKind::ProtocolError;
                err.error_detail = "timed out waiting for control message";
                return err;
            }
            ::Sleep(10);
            continue;
        }
        char chunk[4096];
        DWORD want = static_cast<DWORD>(std::min<size_t>({sizeof(chunk), avail, kMaxControlLineBytes - read_buf_.size() + 1}));
        DWORD n = 0;
        if (!::ReadFile(in, chunk, want, &n, nullptr) || n == 0)
        {
            IncomingMessage eof;
            eof.kind = IncomingKind::Eof;
            return eof;
        }
        read_buf_.append(chunk, n);
        secure_zero(chunk, n);
    }
#else
    for (;;)
    {
        // Check if a complete line is already buffered.
        auto nl = read_buf_.find('\n');
        if (nl != std::string::npos)
        {
            if (nl + 1 > kMaxControlLineBytes)
            {
                IncomingMessage err;
                err.kind = IncomingKind::ProtocolError;
                err.error_detail = "control message exceeded 1 MiB limit";
                return err;
            }
            std::string line = read_buf_.substr(0, nl);
            read_buf_.erase(0, nl + 1);
            if (!line.empty() && line.back() == '\r')
                line.pop_back();
            auto res = parse_line(line);
            secure_zero_string(line);
            return res;
        }

        if (read_buf_.size() >= kMaxControlLineBytes)
        {
            IncomingMessage err;
            err.kind = IncomingKind::ProtocolError;
            err.error_detail = "control message exceeded 1 MiB limit without newline";
            return err;
        }

        struct pollfd pfds[2];
        nfds_t nfds = 1;
        pfds[0].fd = STDIN_FILENO;
        pfds[0].events = POLLIN;
        pfds[0].revents = 0;
        if (signal_fd >= 0)
        {
            pfds[1].fd = signal_fd;
            pfds[1].events = POLLIN;
            pfds[1].revents = 0;
            nfds = 2;
        }

        int rc = ::poll(pfds, nfds, timeout_ms);
        if (rc < 0)
        {
            if (errno == EINTR)
                continue;
            IncomingMessage eof;
            eof.kind = IncomingKind::Eof;
            return eof;
        }
        if (rc == 0)
        {
            IncomingMessage err;
            err.kind = IncomingKind::ProtocolError;
            err.error_detail = "timed out waiting for control message";
            return err;
        }

        if (nfds == 2 && (pfds[1].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL)))
        {
            IncomingMessage sig;
            sig.kind = IncomingKind::Signal;
            return sig;
        }

        if (pfds[0].revents & (POLLIN | POLLHUP | POLLERR | POLLNVAL))
        {
            char chunk[4096];
            size_t to_read = std::min(sizeof(chunk), kMaxControlLineBytes - read_buf_.size() + 1);
            ssize_t n = ::read(STDIN_FILENO, chunk, to_read);
            if (n > 0)
            {
                read_buf_.append(chunk, static_cast<size_t>(n));
                secure_zero(chunk, static_cast<size_t>(n));
                continue;
            }
            if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK))
                continue;
            // EOF or read error on stdin.
            IncomingMessage eof;
            eof.kind = IncomingKind::Eof;
            return eof;
        }
    }
#endif
}

IncomingMessage ControlChannel::parse_line(std::string_view line)
{
    IncomingMessage msg;
    std::string parse_err;
    auto val = json::parse(line, parse_err);
    if (!val)
    {
        msg.kind = IncomingKind::ProtocolError;
        msg.error_detail = "invalid JSON on stdin: " + parse_err;
        return msg;
    }
    if (!val->is_object())
    {
        val->zeroize();
        msg.kind = IncomingKind::ProtocolError;
        msg.error_detail = "control message must be a JSON object";
        return msg;
    }

    const auto *type_v = val->find("type");
    if (!type_v || !type_v->is_string())
    {
        val->zeroize();
        msg.kind = IncomingKind::ProtocolError;
        msg.error_detail = "control message missing string 'type'";
        return msg;
    }

    const std::string &type = type_v->as_string();

    if (type == "hello")
    {
        const auto *min_v = val->find("minProtocol");
        const auto *max_v = val->find("maxProtocol");
        const auto *feat_v = val->find("features");
        if (!min_v || !min_v->is_int() || !max_v || !max_v->is_int() || !feat_v || !feat_v->is_array())
        {
            val->zeroize();
            msg.kind = IncomingKind::ProtocolError;
            msg.error_detail = "malformed 'hello' message";
            return msg;
        }
        int64_t min_p = min_v->as_int();
        int64_t max_p = max_v->as_int();
        if (min_p < 1 || max_p < min_p)
        {
            val->zeroize();
            msg.kind = IncomingKind::ProtocolError;
            msg.error_detail = "invalid protocol range in 'hello'";
            return msg;
        }
        msg.hello.min_protocol = static_cast<int>(min_p);
        msg.hello.max_protocol = static_cast<int>(max_p);
        for (const auto &el : feat_v->as_array())
        {
            if (!el.is_string())
            {
                val->zeroize();
                msg.kind = IncomingKind::ProtocolError;
                msg.error_detail = "non-string entry in 'hello.features'";
                return msg;
            }
            msg.hello.features.insert(el.as_string());
        }
        msg.kind = IncomingKind::Hello;
        return msg;
    }

    if (type == "start")
    {
        auto &obj = val->as_object_mut();
        auto cfg_it = obj.find("config");
        auto sec_it = obj.find("secrets");
        if (cfg_it == obj.end() || !cfg_it->second.is_object() ||
            sec_it == obj.end() || !sec_it->second.is_object())
        {
            val->zeroize();
            msg.kind = IncomingKind::ProtocolError;
            msg.error_detail = "malformed 'start' message (missing object config or secrets)";
            return msg;
        }
        msg.start.config = std::move(cfg_it->second.as_object_mut());
        for (auto &[k, v] : sec_it->second.as_object_mut())
        {
            if (!v.is_string())
            {
                val->zeroize();
                msg.start.zeroize();
                msg.kind = IncomingKind::ProtocolError;
                msg.error_detail = "non-string value in 'start.secrets'";
                return msg;
            }
            msg.start.secrets[k] = std::move(v.as_string_mut());
        }
        auto tok_it = obj.find("sessionToken");
        if (tok_it != obj.end())
        {
            if (!tok_it->second.is_string() || tok_it->second.as_string().empty())
            {
                val->zeroize();
                msg.start.zeroize();
                msg.kind = IncomingKind::ProtocolError;
                msg.error_detail = "invalid 'start.sessionToken'";
                return msg;
            }
            msg.start.session_token = std::move(tok_it->second.as_string_mut());
        }
        msg.kind = IncomingKind::Start;
        return msg;
    }

    if (type == "answer")
    {
        auto &obj = val->as_object_mut();
        auto id_it = obj.find("id");
        auto vals_it = obj.find("values");
        if (id_it == obj.end() || !id_it->second.is_string() || id_it->second.as_string().empty() ||
            vals_it == obj.end() || !vals_it->second.is_object())
        {
            val->zeroize();
            msg.kind = IncomingKind::ProtocolError;
            msg.error_detail = "malformed 'answer' message";
            return msg;
        }
        msg.answer.id = std::move(id_it->second.as_string_mut());
        for (auto &[k, v] : vals_it->second.as_object_mut())
        {
            if (!v.is_string())
            {
                val->zeroize();
                msg.answer.zeroize();
                msg.kind = IncomingKind::ProtocolError;
                msg.error_detail = "non-string value in 'answer.values'";
                return msg;
            }
            msg.answer.values[k] = std::move(v.as_string_mut());
        }
        msg.kind = IncomingKind::Answer;
        return msg;
    }

    if (type == "auth_result")
    {
        // Known v1 message type (provisional); ignore since we never advertise webview-auth.
        val->zeroize();
        msg.kind = IncomingKind::AuthResult;
        return msg;
    }

    if (type == "stop")
    {
        msg.kind = IncomingKind::Stop;
        return msg;
    }

    // Per Section 4.1: unknown message type not advertised in hello.features is a fatal protocol error.
    val->zeroize();
    msg.kind = IncomingKind::ProtocolError;
    msg.error_detail = "unknown control message type: " + type;
    return msg;
}

} // namespace protunel
