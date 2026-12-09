#pragma once

#include "json.hpp"
#include "tun_builder.hpp"

#include <atomic>
#include <cstdint>
#include <map>
#include <mutex>
#include <optional>
#include <set>
#include <string>
#include <vector>

namespace protunel {

constexpr size_t kMaxControlLineBytes = 1048576; // 1 MiB including '\n'
constexpr int kMinSupportedProtocol = 1;
constexpr int kMaxSupportedProtocol = 1;

enum class Phase
{
    Initial,
    Connecting,
    Connected,
    Reconnecting,
    Disconnected,
};

struct StateError
{
    std::string code;
    std::string message;
    bool retryable = false;
    bool interactive = false;
};

struct PromptChoice
{
    std::string value;
    std::string label;
};

struct PromptField
{
    std::string name;
    std::string kind; // "password" | "otp" | "text" | "choice"
    std::string label;
    std::vector<PromptChoice> options; // only for "choice"
    std::optional<std::string> default_value; // never for "password" | "otp"
    std::optional<bool> required;
};

struct HostHello
{
    int min_protocol = 0;
    int max_protocol = 0;
    std::set<std::string> features;
};

struct StartMessage
{
    json::Object config;
    std::map<std::string, std::string> secrets;
    std::optional<std::string> session_token;

    void zeroize() noexcept;
};

struct AnswerMessage
{
    std::string id;
    std::map<std::string, std::string> values;

    void zeroize() noexcept;
};

enum class IncomingKind
{
    Hello,
    Start,
    Answer,
    AuthResult,
    Stop,
    Eof,
    Signal,
    ProtocolError,
};

struct IncomingMessage
{
    IncomingKind kind = IncomingKind::ProtocolError;
    HostHello hello;
    StartMessage start;
    AnswerMessage answer;
    std::string error_detail;
};

// Thread-safe secret scrubber so secrets never leak into logs, errors, or stderr.
class SecretRedactor
{
  public:
    void add_secret(const std::string &secret);
    std::string redact(std::string text) const;
    void clear() noexcept;

  private:
    mutable std::mutex mu_;
    std::vector<std::string> secrets_;
};

// Manages the JSON Lines control channel over stdin (read) and private control stdout (write).
class ControlChannel
{
  public:
    // Takes ownership of control_out_fd (duped from stdout at startup).
    explicit ControlChannel(int control_out_fd);
    ~ControlChannel();

    ControlChannel(const ControlChannel &) = delete;
    ControlChannel &operator=(const ControlChannel &) = delete;

    // Duplicate fd 1 to a private descriptor and redirect fd 1 to stderr (Section 2.3).
    static int redirect_stdout_to_stderr();

    // Register secrets for automatic redaction in logs and state error messages.
    void register_secret(const std::string &secret);
    void clear_secrets() noexcept;
    std::string redact(const std::string &text) const;

    // Blocking line read from stdin with incremental 1 MiB limit, optionally interruptible
    // by signal_fd (POSIX SignalPipe read end). Pass signal_fd = -1 when not used.
    // timeout_ms < 0 waits indefinitely.
    IncomingMessage read_message(int signal_fd = -1, int timeout_ms = -1);

    // Feature intersection state set after hello handshake.
    void set_active_features(const std::set<std::string> &features);
    bool has_feature(const std::string &feature) const;

    // Protocol v1 Plugin -> Host emitters (all thread-safe, strict schema).
    bool emit_hello(int protocol,
                    const std::string &id,
                    const std::string &version,
                    const std::vector<std::string> &features);

    // Enforces Section 5.2 state machine transitions; returns false if transition was suppressed
    // (e.g. already disconnected).
    bool emit_state(Phase phase, const std::optional<StateError> &error = std::nullopt);

    bool emit_network(const TunSnapshot &net);

    bool emit_prompt(const std::string &id,
                     const std::optional<std::string> &message,
                     const std::vector<PromptField> &fields);

    bool emit_session(const std::string &token);
    bool emit_stats(int64_t bytes_in, int64_t bytes_out);
    bool emit_log(const std::string &level, const std::string &message);

    Phase current_phase() const noexcept;
    bool is_disconnected() const noexcept;

  private:
    bool write_line(const std::string &json_line);
    IncomingMessage parse_line(std::string_view line);

    int out_fd_ = -1;
    std::string read_buf_;
    mutable std::mutex write_mu_;
    mutable std::mutex state_mu_;
    Phase phase_ = Phase::Initial;
    std::set<std::string> active_features_;
    int64_t last_bytes_in_ = 0;
    int64_t last_bytes_out_ = 0;
    SecretRedactor redactor_;
};

} // namespace protunel
