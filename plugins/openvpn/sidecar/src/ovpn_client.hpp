#pragma once

#include "control_channel.hpp"
#include "packet_channel.hpp"
#include "profile_builder.hpp"

#include <memory>
#include <string>

namespace protunel {

// High-level session runner that owns the OpenVPN 3 ClientAPI::OpenVPNClient instance
// (isolated inside ovpn_client.cpp so ovpncli.cpp is compiled in exactly one TU).
class OvpnSession
{
  public:
    OvpnSession(ControlChannel &control, PacketChannel &packets);
    ~OvpnSession();

    OvpnSession(const OvpnSession &) = delete;
    OvpnSession &operator=(const OvpnSession &) = delete;

    // Runs the VPN session to completion (blocking until disconnect, fatal error, or stop).
    // Returns process exit code (0 on clean stop, 1 on error).
    int run(BuiltProfile &profile);

    // Deliver a user's answer to a pending prompt (thread-safe, called from control reader thread).
    void deliver_answer(AnswerMessage &&answer);

    // Request immediate graceful stop (thread-safe, called on stop / stdin EOF / SIGTERM / protocol error).
    void request_stop(const std::optional<StateError> &error = std::nullopt);

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace protunel
