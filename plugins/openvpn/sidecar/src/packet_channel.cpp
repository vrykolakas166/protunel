#include "packet_channel.hpp"

#include <array>
#include <atomic>
#include <deque>
#include <mutex>
#include <optional>
#include <thread>

#include <asio.hpp>

namespace protunel {

bool is_valid_l3_packet(const uint8_t *data, size_t len) noexcept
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

#ifdef _WIN32
using HostStream = asio::windows::stream_handle;
#else
using HostStream = asio::posix::stream_descriptor;
#endif

struct PacketChannel::Impl
{
    Impl(PacketHandle handle, ProtocolErrorCallback on_error)
        : handle(handle), on_error(std::move(on_error)), stream(ioc)
    {
    }

    PacketHandle handle;
    ProtocolErrorCallback on_error;

    asio::io_context ioc;
    std::optional<asio::executor_work_guard<asio::io_context::executor_type>> work;
    HostStream stream;
    std::thread thread;
    std::atomic<bool> running{false};
    std::atomic<bool> failed{false};
    std::atomic<int> mtu{kDefaultInitialEffectiveMtu};

    // Host -> VPN decoding state (only touched on the channel thread).
    std::array<uint8_t, 65536> read_buf{};
    std::vector<uint8_t> pending;

    // VPN -> host queue (only touched on the channel thread).
    std::deque<std::vector<uint8_t>> out_queue;
    size_t out_bytes = 0;
    bool writing = false;

    mutable std::mutex recv_mu;
    Receiver receiver;

    void fail(const std::string &reason)
    {
        if (failed.exchange(true))
            return;
        if (on_error)
            on_error(reason);
    }

    void start_read()
    {
        stream.async_read_some(asio::buffer(read_buf), [this](const asio::error_code &ec, size_t n) {
            // Bytes read before a cancel still belong to the stream.
            if (n > 0)
                consume(read_buf.data(), n);
            if (ec)
            {
                if (ec != asio::error::operation_aborted && running.load())
                    fail(ec == asio::error::eof ? "unexpected EOF on packet channel"
                                                : "read error on packet channel: " + ec.message());
                return;
            }
            if (!failed.load())
                start_read();
        });
    }

    void consume(const uint8_t *data, size_t n)
    {
        pending.insert(pending.end(), data, data + n);
        size_t at = 0;
        const int max_len = mtu.load() + kFrameMtuHeadroom;
        while (pending.size() - at >= 2)
        {
            const size_t len = (static_cast<size_t>(pending[at]) << 8) | pending[at + 1];
            if (len == 0 || static_cast<int>(len) > max_len)
            {
                fail("invalid packet frame length " + std::to_string(len) + " (max " + std::to_string(max_len) + ")");
                pending.clear();
                return;
            }
            if (pending.size() - at - 2 < len)
                break;
            const uint8_t *pkt = pending.data() + at + 2;
            if (is_valid_l3_packet(pkt, len))
            {
                std::lock_guard<std::mutex> lock(recv_mu);
                if (receiver)
                    receiver(std::vector<uint8_t>(pkt, pkt + len));
            }
            at += 2 + len;
        }
        pending.erase(pending.begin(), pending.begin() + static_cast<std::ptrdiff_t>(at));
    }

    void enqueue(std::vector<uint8_t> &&framed)
    {
        const size_t payload = framed.size() - 2;
        if (out_queue.size() >= kPacketQueueMaxPackets || out_bytes + payload > kPacketQueueMaxBytes)
            return; // tail drop
        out_bytes += payload;
        out_queue.push_back(std::move(framed));
        if (!writing)
            write_next();
    }

    void write_next()
    {
        if (out_queue.empty() || failed.load())
        {
            writing = false;
            return;
        }
        writing = true;
        // A whole frame per write: a frame is never interleaved or cut.
        asio::async_write(stream, asio::buffer(out_queue.front()), [this](const asio::error_code &ec, size_t) {
            out_bytes -= out_queue.front().size() - 2;
            out_queue.pop_front();
            if (ec)
            {
                writing = false;
                if (ec != asio::error::operation_aborted && running.load())
                    fail("write error on packet channel: " + ec.message());
                return;
            }
            write_next();
        });
    }
};

PacketChannel::PacketChannel(PacketHandle host_handle, ProtocolErrorCallback on_protocol_error)
    : impl_(std::make_unique<Impl>(host_handle, std::move(on_protocol_error)))
{
}

PacketChannel::~PacketChannel()
{
    stop();
}

bool PacketChannel::start()
{
    if (impl_->running.load())
        return true;
    if (impl_->handle == kInvalidPacketHandle)
        return false;
    asio::error_code ec;
    impl_->stream.assign(impl_->handle, ec);
    if (ec)
        return false;
#ifndef _WIN32
    impl_->stream.non_blocking(true, ec);
#endif
    impl_->work.emplace(asio::make_work_guard(impl_->ioc));
    impl_->running.store(true);
    impl_->start_read();
    impl_->thread = std::thread([this]() { impl_->ioc.run(); });
    return true;
}

void PacketChannel::stop()
{
    if (!impl_->running.exchange(false))
        return;
    detach();
    asio::post(impl_->ioc, [this]() {
        asio::error_code ec;
        impl_->stream.close(ec);
        impl_->work.reset();
    });
    if (impl_->thread.joinable())
        impl_->thread.join();
}

void PacketChannel::set_effective_mtu(int mtu) noexcept
{
    if (mtu > 0)
        impl_->mtu.store(mtu);
}

void PacketChannel::attach(Receiver receiver)
{
    std::lock_guard<std::mutex> lock(impl_->recv_mu);
    impl_->receiver = std::move(receiver);
}

void PacketChannel::detach()
{
    std::lock_guard<std::mutex> lock(impl_->recv_mu);
    impl_->receiver = nullptr;
}

bool PacketChannel::is_attached() const
{
    std::lock_guard<std::mutex> lock(impl_->recv_mu);
    return static_cast<bool>(impl_->receiver);
}

void PacketChannel::send_to_host(const uint8_t *data, size_t len)
{
    const int max_len = impl_->mtu.load() + kFrameMtuHeadroom;
    if (!impl_->running.load() || len == 0 || static_cast<int>(len) > max_len || !is_valid_l3_packet(data, len))
        return;
    std::vector<uint8_t> framed;
    framed.reserve(2 + len);
    framed.push_back(static_cast<uint8_t>((len >> 8) & 0xFF));
    framed.push_back(static_cast<uint8_t>(len & 0xFF));
    framed.insert(framed.end(), data, data + len);
    asio::post(impl_->ioc, [this, f = std::move(framed)]() mutable { impl_->enqueue(std::move(f)); });
}

} // namespace protunel
