#pragma once

#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>
#include <utility>

namespace wffp {
// Caller operations are serialized by the present hook. The watchdog only
// restores visibility: a paused/minimized game must never leave the cursor hidden.
class CaptureCursor {
    std::function<bool()> hide;
    std::function<void()> show;
    std::chrono::milliseconds timeout;
    std::mutex mutex;
    std::condition_variable changed;
    std::thread watchdog;
    bool hidden = false, stopped = true;
    uint64_t request = 0;
    unsigned remaining = 0;

    void restore_locked() {
        if (hidden) {
            show();
            hidden = false;
        }
    }

  public:
    CaptureCursor(std::function<bool()> hide_, std::function<void()> show_,
                  std::chrono::milliseconds timeout_ = std::chrono::milliseconds(250))
        : hide(std::move(hide_)), show(std::move(show_)), timeout(timeout_) {}
    ~CaptureCursor() { cancel(); }
    CaptureCursor(const CaptureCursor &) = delete;
    CaptureCursor &operator=(const CaptureCursor &) = delete;

    void cancel() {
        {
            std::lock_guard lock(mutex);
            stopped = true;
            restore_locked();
        }
        changed.notify_one();
        if (watchdog.joinable())
            watchdog.join();
        request = 0;
        remaining = 0;
    }

    // A hide takes effect after some images may already have been rendered.
    // Cycle the swapchain's in-flight images without sleeping on the render thread.
    bool prepare(uint64_t next, unsigned in_flight) {
        if (!next) {
            cancel();
            return true;
        }
        if (next != request) {
            cancel();
            request = next;
            if (!hide())
                return true; // Unsupported displays must not block capture.
            {
                std::lock_guard lock(mutex);
                hidden = true;
                stopped = false;
            }
            remaining = std::max(1u, in_flight);
            try {
                watchdog = std::thread([this] {
                    std::unique_lock lock(mutex);
                    if (!changed.wait_for(lock, timeout, [this] { return stopped; })) {
                        restore_locked();
                        stopped = true;
                    }
                });
            } catch (...) {
                // Failure to create a watchdog must not strand a hidden cursor.
                cancel();
                request = next;
                return true;
            }
        }
        {
            std::lock_guard lock(mutex);
            if (!hidden)
                return true; // Timeout: proceed without delaying the game further.
        }
        if (remaining) {
            --remaining;
            return false;
        }
        return true;
    }

    void complete(uint64_t captured) {
        if (captured == request)
            cancel();
    }
};

// Install only once the cursor-hidden capture is ready. Every return/error from
// that present call then restores the cursor, even when Vulkan processing fails.
struct RestoreCaptureCursor {
    CaptureCursor *cursor;
    uint64_t request;
    void restore() {
        if (cursor) {
            cursor->complete(request);
            cursor = nullptr;
        }
    }
    ~RestoreCaptureCursor() { restore(); }
};
} // namespace wffp
