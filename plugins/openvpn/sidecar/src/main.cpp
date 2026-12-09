#include "control_channel.hpp"
#include "ovpn_client.hpp"
#include "packet_channel.hpp"
#include "platform.hpp"
#include "profile_builder.hpp"

#include <atomic>
#include <iostream>
#include <set>
#include <string>
#include <thread>
#include <vector>

namespace {

using namespace protunel;

const std::vector<std::string> kPluginFeatures = {"ipv6", "session-token", "parse"};
constexpr int kHandshakeTimeoutMs = 5000;

} // namespace

int main(int argc, char **argv)
{
#ifdef _WIN32
    // Section 2.1: `--packet-handle <decimal>`, an inherited overlapped pipe handle.
    if (argc != 3 || std::string(argv[1]) != "--packet-handle")
    {
        std::cerr << "usage: protunel-vpn-openvpn --packet-handle <handle>\n";
        return 2;
    }
    PacketHandle packet_handle = kInvalidPacketHandle;
    try
    {
        packet_handle = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(std::stoull(argv[2])));
    }
    catch (...)
    {
        std::cerr << "--packet-handle is not a number\n";
        return 2;
    }
    if (::GetFileType(packet_handle) != FILE_TYPE_PIPE)
    {
        std::cerr << "--packet-handle is not an open pipe\n";
        return 2;
    }
#else
    // Section 2.1: Unix session mode expects argc == 1 (no CLI flags).
    if (argc != 1)
    {
        std::cerr << "usage: " << (argv[0] ? argv[0] : "protunel-vpn-openvpn")
                  << " (packet socket on fd 3, JSONL control on stdin/stdout)\n";
        return 2;
    }

    // Section 2.4: Verify fd 3 is valid before doing anything else.
    if (::fcntl(kPosixPacketFd, F_GETFD) < 0)
    {
        std::cerr << "fd 3 (packet channel) is not open\n";
        return 2;
    }
    const PacketHandle packet_handle = kPosixPacketFd;
#endif

    // Section 2.3: dup fd 1 to a private control descriptor and redirect stdout to stderr
    // so no third-party library output can corrupt the JSON Lines control stream.
    const int control_out_fd = ControlChannel::redirect_stdout_to_stderr();
    if (control_out_fd < 0)
    {
        std::cerr << "failed to duplicate stdout for control channel\n";
        return 1;
    }

    try
    {
        SignalPipe sig_pipe;
        ControlChannel control(control_out_fd);

        // --- Step 1: Protocol v1 `hello` handshake (Section 4.2) ---
        IncomingMessage hello_msg = control.read_message(sig_pipe.read_fd(), kHandshakeTimeoutMs);
        if (hello_msg.kind == IncomingKind::Eof || hello_msg.kind == IncomingKind::Signal)
        {
            return 0;
        }
        if (hello_msg.kind != IncomingKind::Hello)
        {
            std::string detail = hello_msg.kind == IncomingKind::ProtocolError
                                     ? hello_msg.error_detail
                                     : "expected 'hello' as first control message";
            control.emit_state(Phase::Disconnected,
                               StateError{"protocol_error", detail, true, false});
            return 1;
        }

        // Check protocol range overlap with [1, 1].
        if (hello_msg.hello.max_protocol < kMinSupportedProtocol ||
            hello_msg.hello.min_protocol > kMaxSupportedProtocol)
        {
            control.emit_state(
                Phase::Disconnected,
                StateError{
                    "unsupported_protocol",
                    "no overlapping protocol version (plugin supports 1..1)",
                    false,
                    false,
                });
            return 1;
        }

        const int selected_protocol = std::min(hello_msg.hello.max_protocol, kMaxSupportedProtocol);

        // Compute feature intersection.
        std::set<std::string> active_features;
        for (const auto &f : kPluginFeatures)
        {
            if (hello_msg.hello.features.count(f) > 0)
                active_features.insert(f);
        }
        control.set_active_features(active_features);

        if (!control.emit_hello(selected_protocol,
                                PROTUNEL_PLUGIN_ID,
                                PROTUNEL_PLUGIN_VERSION,
                                kPluginFeatures))
        {
            return 1;
        }

        // --- Step 2: Read `start` message (Section 4.3.2) ---
        IncomingMessage start_msg = control.read_message(sig_pipe.read_fd(), -1);
        if (start_msg.kind == IncomingKind::Stop ||
            start_msg.kind == IncomingKind::Eof ||
            start_msg.kind == IncomingKind::Signal)
        {
            control.emit_state(Phase::Disconnected);
            return 0;
        }
        if (start_msg.kind != IncomingKind::Start)
        {
            std::string detail = start_msg.kind == IncomingKind::ProtocolError
                                     ? start_msg.error_detail
                                     : "expected 'start' message after hello";
            control.emit_state(Phase::Disconnected,
                               StateError{"protocol_error", detail, true, false});
            return 1;
        }

        // Register all incoming secrets with the redactor immediately.
        for (const auto &[k, v] : start_msg.start.secrets)
            control.register_secret(v);
        if (start_msg.start.session_token)
            control.register_secret(*start_msg.start.session_token);

        // Rebuild complete OpenVPN profile in memory (never touches disk).
        ProfileBuildResult built = build_profile_in_memory(start_msg.start);
        start_msg.start.zeroize();

        if (!built.ok)
        {
            built.profile.zeroize();
            control.emit_state(Phase::Disconnected,
                               StateError{"invalid_config", built.error_message, false, false});
            return 1;
        }

        // --- Step 3: Start packet channel framing pump + OpenVPN session ---
        std::unique_ptr<OvpnSession> session;
        PacketChannel packets(
            packet_handle,
            [&session](const std::string &reason) {
                if (session)
                {
                    session->request_stop(
                        StateError{"protocol_error", reason, true, false});
                }
            });

        session = std::make_unique<OvpnSession>(control, packets);

        if (!packets.start())
        {
            built.profile.zeroize();
            control.emit_state(Phase::Disconnected,
                               StateError{"internal_error", "failed to start packet pump", true, false});
            return 1;
        }

        // Continuously monitor stdin (answer, stop, EOF) and SIGTERM/SIGINT while session runs.
        std::atomic<bool> session_done{false};
        std::thread control_reader([&control, &sig_pipe, &session, &session_done]() {
            while (!session_done.load(std::memory_order_acquire))
            {
                IncomingMessage msg = control.read_message(sig_pipe.read_fd(), -1);
                if (session_done.load(std::memory_order_acquire))
                    break;

                switch (msg.kind)
                {
                case IncomingKind::Answer:
                    session->deliver_answer(std::move(msg.answer));
                    break;

                case IncomingKind::AuthResult:
                    // Ignored (webview-auth is not advertised).
                    break;

                case IncomingKind::Stop:
                case IncomingKind::Eof:
                case IncomingKind::Signal:
                    sig_pipe.drain();
                    session->request_stop(std::nullopt);
                    return;

                case IncomingKind::ProtocolError:
                    session->request_stop(
                        StateError{"protocol_error", msg.error_detail, true, false});
                    return;

                case IncomingKind::Hello:
                case IncomingKind::Start:
                    msg.start.zeroize();
                    session->request_stop(
                        StateError{"protocol_error", "unexpected duplicate hello/start", true, false});
                    return;
                }
            }
        });

        int exit_code = session->run(built.profile);
        built.profile.zeroize();

        // Shut down control reader and packet pump cleanly.
        session_done.store(true, std::memory_order_release);
        sig_pipe.wake();
        if (control_reader.joinable())
            control_reader.join();

        packets.stop();
        control.clear_secrets();
        return exit_code;
    }
    catch (const std::exception &e)
    {
        std::cerr << "fatal exception: " << e.what() << '\n';
        return 1;
    }
}
