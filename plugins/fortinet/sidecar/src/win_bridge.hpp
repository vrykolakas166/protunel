#pragma once
#ifdef _WIN32
#include "platform.hpp"
#include <atomic>
#include <functional>
#include <thread>

class WinBridge {
public:
    explicit WinBridge(HANDLE host);
    ~WinBridge();
    WinBridge(const WinBridge &) = delete;
    WinBridge &operator=(const WinBridge &) = delete;
    HANDLE tun_handle() const { return tun_; }
    void release_tun() { tun_ = INVALID_HANDLE_VALUE; }
    bool start(std::atomic<bool> &stop, std::atomic<int> &mtu, std::function<void()> on_failure);
    void join();
private:
    HANDLE host_ = INVALID_HANDLE_VALUE, tun_ = INVALID_HANDLE_VALUE, peer_ = INVALID_HANDLE_VALUE;
    std::thread pump_;
    std::atomic<bool> *stop_ = nullptr;
    std::atomic<int> *mtu_ = nullptr;
    std::function<void()> on_failure_;
    void run();
};
#endif
