#include <ntifs.h>
#include "transport.h"
#include "fifo.h"

// SimpleAudioSample permits one adapter and one shared capture stream.
// Do not keep a user pointer or allocate memory in the audio path.
static KSPIN_LOCK lock;
static sv::Fifo fifo;
static ULONG owner;
static ULONGLONG renewed;

void SonvirelInit() {
    KeInitializeSpinLock(&lock);
}

void SonvirelSetRunning(bool running) {
    KIRQL irql;
    KeAcquireSpinLock(&lock, &irql);
    fifo.setRunning(running);
    KeReleaseSpinLock(&lock, irql);
}

void SonvirelRead(LONG* samples, ULONG frames) {
    // At most one ring of valid samples. Clear long DMA tails outside the lock.
    const ULONG take = min(frames, sv::Capacity);
    KIRQL irql;
    KeAcquireSpinLock(&lock, &irql);
    fifo.read(samples, take, KeQueryInterruptTime());
    KeReleaseSpinLock(&lock, irql);
    if (frames > take) RtlZeroMemory(samples + take, (frames - take) * sizeof(LONG));
}

NTSTATUS SonvirelExchange(PPCPROPERTY_REQUEST r) {
    if (r->Verb & KSPROPERTY_TYPE_BASICSUPPORT) {
        if (!r->Value || r->ValueSize < sizeof(ULONG)) return STATUS_BUFFER_TOO_SMALL;
        *static_cast<ULONG*>(r->Value) = KSPROPERTY_TYPE_GET | KSPROPERTY_TYPE_BASICSUPPORT;
        r->ValueSize = sizeof(ULONG);
        return STATUS_SUCCESS;
    }
    if (!(r->Verb & KSPROPERTY_TYPE_GET) || !r->Irp || !r->Instance ||
        r->InstanceSize != sizeof(sv::Packet) || !r->Value || r->ValueSize != sizeof(sv::Status))
        return STATUS_INVALID_PARAMETER;

    // PortCls provides the instance after KSPROPERTY and a separate reply.
    // Copy before validation. Only counters leave the driver, never audio.
    sv::Packet packet;
    RtlCopyMemory(&packet, r->Instance, sizeof(packet));
    ULONG pid = IoGetRequestorProcessId(r->Irp);
    if (!pid || !packet.valid()) return STATUS_INVALID_PARAMETER;

    KIRQL irql;
    KeAcquireSpinLock(&lock, &irql);
    const ULONGLONG now = KeQueryInterruptTime();
    NTSTATUS result = STATUS_SUCCESS;
    if (packet.command != sv::Probe) {
        if (owner && owner != pid && now - renewed < 10000000) {
            result = STATUS_DEVICE_BUSY;
        } else if (packet.command == sv::Acquire || owner == pid) {
            if (packet.command == sv::Acquire) {
                fifo.clear();
                fifo.dropped = fifo.underruns = 0;
                owner = pid;
            } else if (packet.command == sv::Push) {
                fifo.push(packet, now);
            } else {
                fifo.clear();
                if (packet.command == sv::Close) owner = 0;
            }
            renewed = now;
        } else {
            result = STATUS_ACCESS_DENIED;
        }
    }
    const sv::Status reply = { sv::Version, fifo.running, fifo.used, fifo.underruns,
                               fifo.dropped, fifo.primed };
    KeReleaseSpinLock(&lock, irql);
    if (NT_SUCCESS(result)) {
        RtlCopyMemory(r->Value, &reply, sizeof(reply));
        r->ValueSize = sizeof(reply);
    } else {
        r->ValueSize = 0;
    }
    return result;
}
