#include "cursor.hpp"
#include <atomic>
#include <iostream>
#include <stdexcept>

static void expect(bool value, const char *message) {
    if (!value)
        throw std::runtime_error(message);
}

int main() try {
    std::atomic<unsigned> hides{0}, shows{0};
    auto hide = [&] { ++hides; return true; };
    auto show = [&] { ++shows; };
    {
        wffp::CaptureCursor cursor(hide, show, std::chrono::seconds(5));
        expect(!cursor.prepare(1, 2), "must wait for cursor-hidden frames");
        expect(!cursor.prepare(1, 2), "must cycle in-flight images");
        expect(cursor.prepare(1, 2), "capture must become ready");
        expect(hides == 1 && shows == 0, "visibility changed during frame cycling");
        {
            wffp::RestoreCaptureCursor restore{&cursor, 1};
            restore.restore();
        }
        expect(shows == 1, "successful capture did not restore cursor");
        cursor.complete(1);
        expect(shows == 1, "cursor restored more than once");

        expect(!cursor.prepare(2, 1), "next capture did not hide");
        cursor.prepare(0, 1);
        expect(shows == 2, "cancelling capture did not restore");
        expect(!cursor.prepare(3, 1), "replacement test setup");
        expect(!cursor.prepare(4, 1), "replaced request must cycle fresh frames");
        expect(hides == 4 && shows == 3, "replacement leaked a hidden cursor");
        cursor.complete(3);
        expect(shows == 3, "stale completion restored newer request");
        expect(cursor.prepare(4, 1), "replacement capture not ready");
        try {
            wffp::RestoreCaptureCursor restore{&cursor, 4};
            throw std::runtime_error("simulated Vulkan failure");
        } catch (const std::runtime_error &) {}
        expect(shows == 4, "capture failure did not restore cursor");
        cursor.prepare(5, 1);
    }
    expect(shows == 5, "shutdown did not restore cursor");
    {
        wffp::CaptureCursor unavailable([] { return false; }, [&] { ++shows; });
        expect(unavailable.prepare(1, 3), "unsupported display stalled capture");
        expect(unavailable.prepare(1, 3), "failed hide retried every frame");
    }
    expect(shows == 5, "failed hide issued an unmatched show");
    {
        std::mutex mutex;
        std::condition_variable restored;
        bool visible = false;
        wffp::CaptureCursor cursor(hide, [&] {
            std::lock_guard lock(mutex);
            visible = true;
            ++shows;
            restored.notify_one();
        }, std::chrono::milliseconds(5));
        expect(!cursor.prepare(6, 3), "watchdog test setup");
        std::unique_lock lock(mutex);
        expect(restored.wait_for(lock, std::chrono::seconds(2), [&] { return visible; }),
               "paused rendering left cursor hidden");
        lock.unlock();
        expect(cursor.prepare(6, 3), "expired hide stalled capture");
        cursor.complete(6);
        expect(shows == 6, "timeout and completion restored twice");
    }
    std::cout << "Cursor frame cycling, cancellation, errors, timeout and cleanup passed.\n";
    return 0;
} catch (const std::exception &error) {
    std::cerr << error.what() << "\n";
    return 1;
}
