# ADR-0018: Real-time and professional low-latency audio as architectural goal

* **Status:** Decided
* **Type:** Architecture
* **Date:** 2026-12-09

## Context

The system's owner wants in the long term to be able to run professional music production, for example Ableton Live with
Windows plugins via Wine, with low and predictable latency. The audio system shall not be built now, but the kernel
built in 0.4–0.6 must not make it impossible.

Audio sets different requirements than games. At 48 kHz there is this little time per buffer period:

|Buffer|Time per period|
|-|-|
|32 samples|0.67 ms|
|64 samples|1.33 ms|
|128 samples|2.67 ms|
|256 samples|5.33 ms|

It is enough for the audio thread to be blocked a single time longer than the period for it to be audible. Therefore
**worst case** is what counts, not the average.

The situation today (December 2026):

* **WineASIO** has existed for a long time and translates Windows ASIO to JACK (and thereby PipeWire). The library
is LGPL-2.1 and the configuration interface GPL-2.0+. The audio path then goes through multiple layers: ASIO, WineASIO,
JACK or PipeWire and ALSA.
* **The problems with Ableton Live 12 in Wine are not only audio.** Wine's bug database has among other things freezes
with Max for Live and older projects (bug 56537) and severe graphics bugs (bug 57260). License activation
and copy-protected plugins are other known obstacles.
* **USB Audio Class 2** is supported by built-in class drivers in Windows (since Windows 10 1703), macOS and
Linux. Many external audio interfaces therefore work without the manufacturer's driver, which makes UAC2 a
realistic starting point, unlike GPUs (ADR-0017).

## Decision

**Professional low-latency audio is a long-term architectural goal**, independent of Wine and Ableton. We
do not build an audio system for Ableton, but an audio system good enough to be able to run
Ableton.

### Requirements on the kernel (not built now, must not be made impossible)

|#|Requirement|Meaning|When|
|-|-|-|-|
|RT1|**Scheduling classes**|At least time-sharing and real-time with fixed priority. Later a reservation class (budget per period, like `SCHED\_DEADLINE`). **Real-time class is a capability:** no process can grant itself real-time priority. A real-time thread always has an upper limit on how large a share of a core it may take (e.g. 95% per period), so that a faulty audio thread cannot lock up the system|0.5|
|RT2|**Priority inheritance**|The wait primitive in ADR-0017 (requirement 3) gets a lock variant with owner (like Linux `FUTEX\_LOCK\_PI`), and IPC calls inherit the caller's priority (planned in [IPC.md](../IPC.md)). A low-priority thread holding a lock must never block an audio thread indefinitely|0.5|
|RT3|**Locked memory**|A real-time thread shall be able to run without page faults: memory can be requested pre-allocated and locked (like `mlock`), without copy-on-write, compression or paging out. Locked memory counts against the process's memory budget and requires a capability|0.6 (with the memory objects, ADR-0017 requirement 5)|
|RT4|**High-resolution timers and deadlines**|One-shot timers with absolute timestamp in nanoseconds (TSC-deadline or LAPIC in one-shot mode, ARM Generic Timer), via the split ClockSource/ClockEvent in [HARDWARE\_PORTABILITY.md](../HARDWARE_PORTABILITY.md). **Done** with the LAPIC's one-shot count and the ARM Generic Timer (DOS-326): waits of programs and guests end within some tens of microseconds, at most one interrupt each 50 µs on a CPU beside the ticks. The kernel's own `sleep\_ms` still ends at a tick|0.6|
|RT5|**Affinity**|Threads can be bound to cores, interrupts can be steered to cores (interrupts as capability with desired affinity, HARDWARE\_PORTABILITY.md), and a core shall later be reservable for real-time work without other threads or periodic timer|0.6|
|RT6|**Bounded time with interrupts disabled**|No work in the kernel with interrupts disabled or under the scheduler's lock may have unbounded length. Long operations (TLB shootdown, cleanup of threads, W^X audit) shall be measured and if necessary made preemptible|Measured from 0.5|
|RT7|**Shared buffers without copying**|Audio buffers are memory objects shared between program, bridge, audio service and driver, with DMA via IOMMU. One notification per period, no syscall per sample|0.6 (shared memory, IOMMU)|
|RT8|**Power must not ruin latency**|A real-time thread shall be able to request an upper limit on wake-up time from idle state and frequency change (like Linux PM QoS). Linked to point 12 in HARDWARE\_PORTABILITY.md|When idle state and frequency are built|

### Measurement: worst case, not average

The performance suite in ADR-0017 (requirement 9) is extended. For scheduling latency (time from wake-up to execution),
interrupt latency and timer precision, **mean, p99, p99.9, maximum observed value and jitter** are measured, and
an audio-like test counts **missed deadlines**: a real-time thread with period 1.33 ms (64 samples at
48 kHz) and 0.67 ms (32 samples) under load on the remaining cores. QEMU only gives trends. Numbers that
are promised apply to real hardware.

### The audio stack (later, in user mode)

```
Ableton Live (Wine)          native audio programs    Linux programs (JACK/PipeWire API)
        │                           │                           │
Toren ASIO bridge        native audio API          compatibility layer
        └──────────── shared audio buffers (memory objects) ────┘
                                    │
                       Toren Audio Service
                                    │
                   audio driver (USB Audio Class 2, later more)
                                    │
                                 hardware
```

* **Toren ASIO bridge:** a Windows DLL in Wine that talks directly to the audio service via shared
buffers, instead of ASIO → JACK → PipeWire → ALSA. Own code under our license. WineASIO may be run
as a standalone alternative (LGPL, according to the license policy in ADR-0017) but is not copied in.
* **Exclusive access:** a program can get a capability to its own channels without mixing or resampling,
without getting the entire audio interface.
* **One clock domain:** the audio service follows the hardware's clock, so that unnecessary resamplings and buffers
between clock domains are avoided.
* **MIDI:** USB MIDI with as few intermediate steps as possible, with timestamps in the same monotonic time as
the time page (ADR-0017 requirement 4).
* **The security model applies unchanged:** direct contact with the audio service does not mean unlimited
hardware access.

### Investigation before the audio milestone

Separately, like the GPU investigation in ADR-0017: how Ableton Live 12 and common plugins actually work in
current Wine, what the ASIO interface requires and which license applies to it (Steinberg's ASIO SDK has
its own terms, WineASIO avoids the SDK), which UAC2 and MIDI drivers with permissive license can be
reused, and how clock domains are handled with multiple audio interfaces.

## Alternatives considered

* **Putting the audio system in the kernel** for lowest latency: violates the microkernel principle (ADR-0003). The requirements
above aim for an audio service in user mode to be able to meet deadlines anyway.
* **Only WineASIO + PipeWire compatibility:** works as an intermediate step, but keeps all layers that
Linux has. We build the operating system and can shorten the path.
* **Waiting with the requirements until audio is built:** the scheduler, the wait primitive and the timer design are built in
0.5–0.6. Adding priority inheritance and real-time classes afterwards is expensive.

## Consequences and accepted drawbacks

* The scheduler becomes more complex in 0.5 (classes, priority inheritance). All requirements have utility even without audio:
user interfaces, networking and drivers also want predictable latency.
* Real-time as capability means that a user must grant the right explicitly. That is intentional.
* RT6 may require existing code (shootdown, cleanup) to be redone when measurements show long windows.
* Ableton in Wine can still be stopped by things we do not control (graphics, license activation, copy protection).
The goal is an audio system that is not the bottleneck.

