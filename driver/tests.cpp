// Run the actual driver's queue in user mode. Exit code identifies a failing line.
#include "fifo.h"
#define CHECK(condition) do { if (!(condition)) return __LINE__; } while (0)

static sv::Fifo fifo{};

int main() {
    sv::Packet packet{sv::Version, sv::Push, 240, 128, {}};
    CHECK(packet.valid());
    packet.frames = 481;
    CHECK(!packet.valid());
    packet.frames = 0;
    CHECK(!packet.valid());
    packet.command = sv::Flush;
    CHECK(packet.valid());
    packet.version = 0;
    CHECK(!packet.valid());
    packet = {sv::Version, sv::Push, sv::Capacity, 128, {}};
    CHECK(!packet.valid());
    packet.target = 240;

    long out[480]{};
    packet.samples[0] = 123;
    fifo.push(packet, 1);
    CHECK(!fifo.used);
    fifo.setRunning(true);
    fifo.push(packet, 2);
    out[0] = 1;
    fifo.read(out, 48, 3);
    CHECK(!out[0] && fifo.used == 128 && !fifo.underruns);
    fifo.push(packet, 4);
    fifo.read(out, 257, 5);
    CHECK(out[0] == 123 && out[128] == 123 && !out[256]);
    CHECK(fifo.underruns == 1 && !fifo.primed);

    packet.frames = 480;
    fifo.push(packet, 6);
    fifo.read(out, 480, 1000007);
    CHECK(!out[0] && !fifo.primed && !fifo.used);
    fifo.push(packet, 1000008);
    fifo.setRunning(false);
    fifo.setRunning(true);
    fifo.read(out, 480, 1000009);
    CHECK(!out[0] && !fifo.used);
    for (unsigned i = 0; i < 9; ++i) fifo.push(packet, 1000010 + i);
    CHECK(fifo.used == 480 && fifo.dropped == 3840);
    fifo.clear();
    fifo.read(out, 480, 1000020);
    CHECK(!out[0] && !fifo.used);

    // Repeated wraparound at WASAPI periods of 128 and 480 frames.
    // Read every millisecond. Every non-silent frame must be bit-exact.
    const unsigned periods[] = {128, 480};
    for (unsigned period : periods) {
        fifo.setRunning(true);
        packet.frames = period;
        packet.target = period + 120;
        unsigned written = 0, received = 0;
        for (unsigned t = 0; t < 30000; ++t) {
            const unsigned long long now = 2000000ull + t * 10000ull;
            if (t * 48 >= written) {
                for (unsigned i = 0; i < period; ++i)
                    packet.samples[i] = static_cast<long>(++written) * -17;
                fifo.push(packet, now);
            }
            fifo.read(out, 48, now);
            if (!received && !out[0]) continue;
            for (unsigned i = 0; i < 48; ++i)
                CHECK(out[i] == static_cast<long>(++received) * -17);
        }
        CHECK(received > 1400000 && written == received + fifo.used);
        CHECK(fifo.underruns == 1 && fifo.dropped == 3840);
    }
    return 0;
}
