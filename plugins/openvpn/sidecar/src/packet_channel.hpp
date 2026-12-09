#pragma once

#include "platform.hpp"

#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace protunel {

// Section 3.3 recommended bounded tail-drop limits.
constexpr size_t kPacketQueueMaxPackets = 512;
constexpr size_t kPacketQueueMaxBytes = 2 * 1024 * 1024; // 2 MiB
constexpr int kDefaultInitialEffectiveMtu = 9000;        // Section 3.2 default before first network msg
constexpr int kFrameMtuHeadroom = 64;                    // Section 3.2: 1 <= Length <= effective_mtu + 64

// Bridges the host's framed SOCK_STREAM packet channel (fd 3 on Linux) to an internal
// SOCK_DGRAM socketpair whose other end is returned by OpenVPN 3's tun_builder_establish().
//
// Guarantees:
// - Non-blocking I/O on both sides; never blocks OpenVPN 3's event loop.
// - Bounded tail-drop queues in both directions.
// - Whole-frame write atomicity onto fd 3.
// - Synchronous barrier on attach_tun() so the pump is actively polling the new dgram fd
//   before network + connected are emitted.
class PacketChannel
{
  public:
    using ProtocolErrorCallback = std::function<void(const std::string &reason)>;

    PacketChannel(PacketHandle host_handle, ProtocolErrorCallback on_protocol_error);
    ~PacketChannel();

    PacketChannel(const PacketChannel &) = delete;
    PacketChannel &operator=(const PacketChannel &) = delete;

    // Start the background framing pump thread.
    bool start();

    // Stop the pump thread cleanly (does not treat subsequent host fd EOF as protocol error).
    void stop();

    // Update effective_mtu used for frame length validation (Section 3.2).
    void set_effective_mtu(int mtu) noexcept;

    // Create an internal SOCK_DGRAM socketpair, attach our end to the running pump
    // (blocking until the pump has swapped it in and flushed stale packets), and return
    // the OpenVPN 3 core's fd (which OpenVPN 3 owns and closes on teardown).
    // Returns -1 on failure.
    int create_and_attach_tun();

    // Detach and close our end of the internal SOCK_DGRAM socketpair.
    void detach_tun();

    bool is_tun_attached() const noexcept;

  private:
    void pump_loop();
    void wake_pump() noexcept;

    static bool is_valid_l3_packet(const uint8_t *data, size_t len) noexcept;

    PacketHandle host_handle_ = kInvalidPacketHandle;
    ProtocolErrorCallback on_protocol_error_;

    std::atomic<int> effective_mtu_{kDefaultInitialEffectiveMtu};
    std::atomic<bool> running_{false};
    std::atomic<bool> shutting_down_{false};
    std::atomic<bool> tun_attached_{false};

#ifndef _WIN32
    int wake_fds_[2] = {-1, -1};

    // Pending tun fd swap protected by swap_mu_ / swap_cv_.
    std::mutex swap_mu_;
    std::condition_variable swap_cv_;
    bool swap_pending_ = false;
    int pending_tun_fd_ = -1;
#endif

    std::thread pump_thread_;
};

} // namespace protunel
