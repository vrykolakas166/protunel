#pragma once

#include <cstddef>
#include <atomic>
#include <cstdint>
#include <string>
#include <vector>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <winsock2.h>
#include <windows.h>
#else
#include <cerrno>
#include <csignal>
#include <fcntl.h>
#include <poll.h>
#include <stdexcept>
#include <sys/socket.h>
#include <unistd.h>
#endif

namespace protunel {

// Zeroize sensitive memory in a way the compiler cannot optimize away.
inline void secure_zero(void *ptr, size_t len) noexcept
{
    if (!ptr || len == 0)
        return;
#ifdef _WIN32
    SecureZeroMemory(ptr, len);
#else
    volatile unsigned char *p = static_cast<volatile unsigned char *>(ptr);
    while (len--)
        *p++ = 0;
#endif
}

inline void secure_zero_string(std::string &s) noexcept
{
    if (!s.empty())
    {
        secure_zero(s.data(), s.size());
        s.clear();
    }
}

inline void secure_zero_bytes(std::vector<uint8_t> &v) noexcept
{
    if (!v.empty())
    {
        secure_zero(v.data(), v.size());
        v.clear();
    }
}

#ifdef _WIN32
using PacketHandle = HANDLE;
// INVALID_HANDLE_VALUE is a cast, so it cannot be constexpr.
inline const PacketHandle kInvalidPacketHandle = INVALID_HANDLE_VALUE;
#else
using PacketHandle = int;
constexpr PacketHandle kInvalidPacketHandle = -1;
constexpr int kPosixPacketFd = 3;
#endif

#ifndef _WIN32

namespace detail {
inline volatile sig_atomic_t g_sig_write_fd = -1;

inline void posix_signal_handler(int) noexcept
{
    const int saved_errno = errno;
    const int fd = g_sig_write_fd;
    if (fd >= 0)
    {
        const char b = 1;
        ssize_t r = ::write(fd, &b, 1);
        (void)r;
    }
    errno = saved_errno;
}
} // namespace detail

// Self-pipe for async-signal-safe SIGTERM / SIGINT delivery into poll().
class SignalPipe
{
  public:
    SignalPipe()
    {
        if (::pipe(fds_) < 0)
            throw std::runtime_error("SignalPipe: pipe() failed");
        for (int fd : fds_)
        {
            ::fcntl(fd, F_SETFD, FD_CLOEXEC);
            int fl = ::fcntl(fd, F_GETFL, 0);
            if (fl >= 0)
                ::fcntl(fd, F_SETFL, fl | O_NONBLOCK);
        }
        detail::g_sig_write_fd = fds_[1];

        // Ignore SIGPIPE process-wide so broken pipes/sockets return EPIPE instead of killing us.
        ::signal(SIGPIPE, SIG_IGN);

        struct sigaction sa{};
        sa.sa_handler = detail::posix_signal_handler;
        sigemptyset(&sa.sa_mask);
        sa.sa_flags = SA_RESTART;
        if (::sigaction(SIGTERM, &sa, nullptr) < 0 || ::sigaction(SIGINT, &sa, nullptr) < 0)
        {
            cleanup();
            throw std::runtime_error("SignalPipe: sigaction() failed");
        }
        installed_ = true;
    }

    ~SignalPipe()
    {
        cleanup();
    }

    SignalPipe(const SignalPipe &) = delete;
    SignalPipe &operator=(const SignalPipe &) = delete;

    void wake() const noexcept
    {
        if (fds_[1] >= 0)
        {
            const char b = 1;
            ssize_t r = ::write(fds_[1], &b, 1);
            (void)r;
        }
    }

    void drain() const noexcept
    {
        if (fds_[0] >= 0)
        {
            char buf[64];
            while (::read(fds_[0], buf, sizeof(buf)) > 0)
            {
            }
        }
    }

    int read_fd() const noexcept
    {
        return fds_[0];
    }

  private:
    void cleanup() noexcept
    {
        if (installed_)
        {
            struct sigaction dfl{};
            dfl.sa_handler = SIG_DFL;
            sigemptyset(&dfl.sa_mask);
            ::sigaction(SIGTERM, &dfl, nullptr);
            ::sigaction(SIGINT, &dfl, nullptr);
            installed_ = false;
        }
        detail::g_sig_write_fd = -1;
        for (int &fd : fds_)
        {
            if (fd >= 0)
            {
                ::close(fd);
                fd = -1;
            }
        }
    }

    int fds_[2] = {-1, -1};
    bool installed_ = false;
};

#else // _WIN32

// Windows has no SIGTERM for a windowless child: protunel stops a plugin with
// `stop`, stdin EOF, or the Job Object. This only lets one thread wake
// another's blocking control read (`ControlChannel::read_message`).
namespace detail {
inline std::atomic<bool> g_win_wake{false};
} // namespace detail

class SignalPipe
{
  public:
    void wake() const noexcept
    {
        detail::g_win_wake.store(true);
    }

    void drain() const noexcept
    {
        detail::g_win_wake.store(false);
    }

    // Non-negative: "watch the wake flag" (see read_message).
    int read_fd() const noexcept
    {
        return 0;
    }
};

#endif // !_WIN32

} // namespace protunel
