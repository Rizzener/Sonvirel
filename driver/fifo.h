#pragma once
// Shared by the kernel driver and the user-mode transport tests.
// All lengths and counters are in mono PCM32 frames, time is in 100 ns units.
namespace sv {
constexpr unsigned Version = 0x53560001;
constexpr unsigned Batch = 480;
constexpr unsigned Capacity = 4096;
enum Command : unsigned { Probe, Push, Flush, Close, Acquire };

struct Packet {
    unsigned version, command, target, frames;
    long samples[Batch];

    bool valid() const {
        return version == Version && command <= Acquire &&
            (command == Push ? frames > 0 && frames <= Batch && target >= 48 &&
                target <= Capacity - Batch : frames == 0);
    }
};
struct Status {
    unsigned version, running, queued, underruns, dropped, primed;
};
static_assert(sizeof(Packet) == 1936 && sizeof(Status) == 24);

struct Fifo {
    long data[Capacity];
    unsigned head, used, underruns, dropped;
    bool running, primed;
    unsigned long long lastPush;

    void clear() {
        head = used = 0;
        primed = false;
    }

    void setRunning(bool enabled) {
        running = enabled;
        clear();
    }

    void push(const Packet& p, unsigned long long now) {
        if (!running) return; // Never replay audio from before an app opened the mic.
        if (now - lastPush > 1000000) clear();
        lastPush = now;
        if (used + p.frames > Capacity) {
            dropped += used;
            clear();
        }
        for (unsigned i = 0; i < p.frames; ++i)
            data[(head + used + i) % Capacity] = p.samples[i];
        used += p.frames;
        if (used >= p.target) primed = true;
    }

    void read(long* out, unsigned count, unsigned long long now) {
        if (now - lastPush > 1000000) clear();
        unsigned n = primed ? (used < count ? used : count) : 0;
        for (unsigned i = 0; i < n; ++i)
            out[i] = data[(head + i) % Capacity];
        head = (head + n) % Capacity;
        used -= n;
        if (primed && n < count) {
            ++underruns;
            clear();
        }
        for (unsigned i = n; i < count; ++i) out[i] = 0;
    }
};
}
