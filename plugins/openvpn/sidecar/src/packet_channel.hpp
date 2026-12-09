#pragma once

#include "platform.hpp"

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace protunel {

constexpr size_t kPacketQueueMaxPackets = 512;
constexpr size_t kPacketQueueMaxBytes = 2 * 1024 * 1024; // 2 MiB
constexpr int kDefaultInitialEffectiveMtu = 9000;        // Section 3.2 default before first network msg
constexpr int kFrameMtuHeadroom = 64;                    // Section 3.2: 1 <= Length <= effective_mtu + 64

// The host side of the packet channel (fd 3 on Unix, `--packet-handle` on
// Windows): u16 big-endian length-prefixed IP packets in both directions.
//
// A dedicated thread runs its own asio io_context for the channel's whole
// life, so the framing state survives OpenVPN reconnects. Packets from the
// host go to the attached receiver (the current tun client, which posts them
// onto OpenVPN's own io_context); packets from OpenVPN are queued here and
// written in order. Both directions drop when their queue is full: the
// spec has no backpressure (Section 3).
class PacketChannel
{
  public:
    using ProtocolErrorCallback = std::function<void(const std::string &reason)>;
    using Receiver = std::function<void(std::vector<uint8_t> &&packet)>;

    PacketChannel(PacketHandle host_handle, ProtocolErrorCallback on_protocol_error);
    ~PacketChannel();

    PacketChannel(const PacketChannel &) = delete;
    PacketChannel &operator=(const PacketChannel &) = delete;

    bool start();
    void stop();

    void set_effective_mtu(int mtu) noexcept;

    // Packets from the host go to `receiver` (called on the channel thread)
    // until detach(). Packets arriving with nothing attached are dropped.
    void attach(Receiver receiver);
    void detach();
    bool is_attached() const;

    // Thread-safe: queue one IP packet for the host.
    void send_to_host(const uint8_t *data, size_t len);

  private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

bool is_valid_l3_packet(const uint8_t *data, size_t len) noexcept;

} // namespace protunel
