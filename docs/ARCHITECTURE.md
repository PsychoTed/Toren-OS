# Architecture: overview

Status: target state, revised 2026-12-08 (rev. 3, after external review). DESIGN.md states *why*,
this states *how* at a high level, and the detail documents below state the rest.

**Current state (`main`, toward 0.5, 2026-12-29):** the kernel has its own memory management with W^X,
KASLR and guard pages, interrupts, kernel threads and multiple cores (SMP), and is tested automatically
in QEMU. Programs are static ELF files loaded from boot modules into their own address spaces
([ABI.md](ABI.md)); a fault in a program ends only that program. Capabilities, IPC, notifications and shared
memory objects exist ([CAPABILITIES.md](CAPABILITIES.md), [IPC.md](IPC.md)). Drivers for USB, disks
(virtio-blk, AHCI, NVMe, SD cards) and I2C touchpads run in user mode with PCI, MMIO, DMA and interrupt
capabilities ([ADR-0026](adr/0026-user-space-driver-abi.md)); TFS runs in the user-mode `tfs-server`
on top of them; the shell, the compositor and the desktop run in user mode, and so do the network, sound and settings services.
Disks can be encrypted. Network cards and built-in sound are driven by Linux in small virtual machines
([DRIVER_VM.md](DRIVER_VM.md)). Linux programs run unmodified, without a Linux kernel, and Windows programs on top of
them with Wine ([COMPATIBILITY.md](COMPATIBILITY.md)). It also runs on aarch64 ([AARCH64.md](AARCH64.md)). **Still in the kernel:** PS/2 and serial input, and a temporary session supervisor. Without an IOMMU,
drivers that do DMA are trusted. **Still plan:** verified boot, graphics cards and swap. [ROADMAP.md](ROADMAP.md) says what has been tried on real computers.

## Document map

|Document|Contents|
|-|-|
|[DESIGN.md](DESIGN.md)|Principles 1–7 and why|
|[ROADMAP.md](ROADMAP.md)|The single roadmap, and where we are on it|
|[SECURITY\_MODEL.md](SECURITY_MODEL.md)|Guarantees (invariants) the system shall provide, and their boundaries|
|[THREAT\_MODEL.md](THREAT_MODEL.md)|Attackers, lessons from real attacks, what is outside our control|
|[CAPABILITIES.md](CAPABILITIES.md)|Capabilities: lifecycle, delegation, revocation|
|[IPC.md](IPC.md)|Communication between processes and services|
|[ABI.md](ABI.md)|Interface between kernel and user mode, versioning, error codes|
|[MEMORY.md](MEMORY.md)|Memory management: built in 0.2 and target state|
|[TFS.md](TFS.md)|Filesystem: pools, volumes, disk format, nonces, recovery|
|[TFS\_FORMAT.md](TFS_FORMAT.md)|TFS disk format byte for byte (draft, not frozen)|
|[STORAGE\_DRIVERS.md](STORAGE_DRIVERS.md)|Disk drivers, block IPC, partition layer|
|[INSTALLER.md](INSTALLER.md)|Installing Toren OS on a disk|
|[CRYPTO.md](CRYPTO.md)|Algorithms, key hierarchy, crypto agility, quantum safety|
|[BOOT.md](BOOT.md)|Boot chain, verified boot, updates, recovery mode|
|[IDENTITY.md](IDENTITY.md)|Identities, ownership (User, Administrator, System Owner)|
|[COMPATIBILITY.md](COMPATIBILITY.md)|Linux layer, Wine, emulators|
|[GUI.md](GUI.md)|Graphical interface and desktop environment (concept, not decision; the built parts follow ADR-0019, 0020, 0024, 0025)|
|[API.md](API.md)|The app-facing Rust API above the syscall ABI|
|[HARDWARE.md](HARDWARE.md), [BARE\_METAL.md](BARE_METAL.md), [HYPERVISOR\_TEST\_RESULTS.md](HYPERVISOR_TEST_RESULTS.md)|Machines tried, real-hardware bring-up, hypervisor test runs|
|[DRIVER\_VM.md](DRIVER_VM.md), [NETWORK.md](NETWORK.md), [SOUND.md](SOUND.md)|Linux drivers in a virtual machine, networking, sound|
|[AARCH64.md](AARCH64.md)|The port to 64-bit Arm and the Raspberry Pi 5|
|[APPS.md](APPS.md), [RHAI\_API.md](RHAI_API.md)|Which apps we build, and what scripts can do|
|[THEMES.md](THEMES.md)|Themes and their files|
|[FOREIGN\_FS.md](FOREIGN_FS.md)|Disks from other systems: FAT, exFAT, ext4, NTFS|
|[HWTEST.md](HWTEST.md)|The hardware test image|
|[HARDWARE\_PORTABILITY.md](HARDWARE_PORTABILITY.md)|Assumptions about hardware that the code must not bake in (NUMA, DMA, IOMMU, interrupts, time, firmware, power)|
|[TESTING.md](TESTING.md)|Automated verification, fuzzing, unsafe audit|
|[RELEASE.md](RELEASE.md)|Making a release: the version, the button on GitHub, what is in it|
|[PROPOSAL-GUI-API.md](PROPOSAL-GUI-API.md)|Proposal for the GUI client API (no implementation)|
|[adr/](adr/)|Decisions with alternatives and accepted drawbacks|

## The layers

```
┌──────────────────────────────────────────────────────────┐
│ Programs                                                 │
│   native programs (Toren API) │ Linux programs (layer) │
├──────────────────────────────────────────────────────────┤
│ System services in user mode                             │
│   filesystem (TFS) · network · window · search index ·   │
│   translation (Fluent) · powerbox · update               │
├──────────────────────────────────────────────────────────┤
│ Drivers in user mode (MMIO, interrupts, DMA via IOMMU    │
│ – everything as capabilities)                            │
├──────────────────────────────────────────────────────────┤
│ Microkernel (ring 0): memory · scheduling · IPC ·        │
│ capabilities · interrupt routing. No loadable modules.   │
├──────────────────────────────────────────────────────────┤
│ Boot chain: firmware → Limine → kernel (verified, BOOT)  │
├──────────────────────────────────────────────────────────┤
│ Hardware and firmware (mostly outside our control)       │
└──────────────────────────────────────────────────────────┘
```

## Decisions in summary

|Area|Decision|Details|
|-|-|-|
|Kernel model|Microkernel. Drivers, filesystem, network, graphics in user mode. **No loadable modules in ring 0**|[ADR-0003](adr/0003-microkernel.md)|
|Authorization|Capabilities, no global paths, no root. The kernel holds permissions and revocation, services hold richer policy|[CAPABILITIES.md](CAPABILITIES.md)|
|ABI|Versioned, language-neutral, not Rust's internal ABI|[ABI.md](ABI.md)|
|Memory|Pools with properties (also cost, bandwidth, DMA addressability, per-device visibility), buddy + slab, W^X without exception in the kernel|[MEMORY.md](MEMORY.md)|
|Filesystem|Own CoW filesystem (TFS) as a separate library, tested on Linux before integration. Open format, `tfs-recovery`|[TFS.md](TFS.md)|
|Disk encryption|Per-block AEAD with per-transaction derived keys. AES-256-GCM-SIV is evaluated against AES-256-GCM|[CRYPTO.md](CRYPTO.md), [TFS.md](TFS.md)|
|Signatures|**SLH-DSA-SHA2-256s + ML-DSA-87**, both must verify, for root, boot and updates (stateless, LMS was rejected)|[CRYPTO.md](CRYPTO.md), [ADR-0009](adr/0009-post-quantum-cryptography.md)|
|Crypto agility|Requirement. Algorithm ID and version in every format|[CRYPTO.md](CRYPTO.md)|
|System volume|Read-only, Merkle-verified, A/B with automatic rollback|[BOOT.md](BOOT.md)|
|Ownership|User, Administrator, System Owner|[IDENTITY.md](IDENTITY.md)|
|License|MIT OR Apache-2.0|[ADR-0008](adr/0008-license.md)|

## The microkernel in brief

* **In the kernel:** physical and virtual memory, address spaces, scheduling, IPC, capability tables,
interrupt routing, timekeeping. Nothing else.
* **The cost, honestly:** more context switches and more complex driver design. seL4 and QNX show that IPC
can be fast enough, and Redox takes the same path. Shared memory and asynchronous queues keep overhead down.
Graphics is the hardest case.
* **User mode is not enough:** a driver in ring 3 that can program DMA to arbitrary memory is
just as dangerous as one in ring 0. Therefore a driver gets exact three kinds of capabilities: its
MMIO registers, its interrupts, and DMA restricted by IOMMU to its own buffers. Without IOMMU (e.g.
partially on Pi 5) protection is weaker, and the system shall state that (`security`).
* **When a driver crashes** the kernel can restart it. However, the function the driver provided (disk,
network, display) may be gone until then, and if it was the disk driver, ongoing writes
may be lost. Isolation limits the damage, it does not reduce it to zero.

## Threads and scheduling (built in 0.3)

* **Kernel threads** (`kernel/src/sched.rs`) with dedicated 16 KiB stack and guard page. The shell is thread 0
("main"), and an idle thread runs `hlt` when nothing else can run. `ps` (and `ps --json`) shows
the processes (pid, name, personality, threads, memory) and the threads (process, state, CPU time).
`run <program>` starts a user-mode program: a static ELF boot module (`kernel/src/elf.rs`), copied
into a new address space.
* **Round robin with time slicing:** the timer interrupt (100 Hz) switches threads, so a thread that never yields
the CPU cannot stop the others. Threads can also yield the CPU themselves or sleep. No priorities
yet: those come with processes. Each core has its own cursor and advances from the thread it itself
selected last, so every thread that the core is allowed to run is reached within one revolution of the core's own choices. (With a
shared cursor a pinned thread could be starved out when the other cores constantly moved
the cursor; self-test `pinned\_fairness`.)
* **Context switch** (`arch::x86\_64::context`): only the registers the ABI requires preserved, plus RFLAGS,
are saved on the thread's own stack. No FPU state, since the kernel is built without floating-point;
the scheduler moves the x87 and SSE registers of user threads itself (`arch::x86\_64::fpu`, below).
* **Locks disable interrupts** while held (`sync::Mutex`). A thread holding a lock can thus
not be preempted, and no other thread can spin forever on a lock whose owner never gets to run.
See Synchronization below. Stacks for dead threads are freed outside scheduling, with interrupts enabled, and only for
threads that are not running. The thread owns its stack (`KernelStack`, see MEMORY.md) and ownership is passed
to `mm::stack::free` when reaped. `spawn` returns an error instead of panicking when there is no
room for more stacks.
* **The thread table is preallocated** once at boot, so the scheduler never allocates
with interrupts disabled. It has one place for each MiB of memory, at least 512 and at most 8,192, so that all stacks together never take more
than a sixtieth of the memory. `spawn` returns `TooManyThreads` when full. Ordinary programs cannot take the last 64 places,
so Toren's own services and the kernel can always start a thread. One program and its copies (`process_clone`), which is a whole Linux app,
get at most three quarters of what programs have, so that one that never stops starting threads leaves room for others.
* **Many threads cost only memory.** Next to the threads themselves the table has a bitmap of those that are ready, and a
tree with the times at which threads wake by themselves, the first of all at its top. So a switch and a timer tick do not go through the threads that wait. Threads
that wait for the same thing are linked through their places in the table (`sched::Waiters`, `ipc::Queue`), so an endpoint
or a notification has the same small size however many wait. A reply finds its caller by place, without a search.
* **`sleep\_ms(ms)` sleeps at least `ms`**, with 10 ms resolution: the deadline is calculated with one extra tick
since the call can arrive anywhere in a tick interval. At most `ms` + 10 ms plus the time until
the thread gets to run. That is for the kernel's own loops, which look whether something is ready.
* **Waits of programs and guests end on time** (`sched::block`, `kernel/src/alarm.rs`, DOS-326). Each core's timer is set to one time: its next tick, or
the end of a wait if that comes first. Such an interrupt wakes the thread, on an idle core if there is one, and otherwise takes a core only for an urgent
or light thread. Whoever runs keeps its turn. A program chooses how long it waits and the interrupt may hit another program, so two of them lie at least
50 µs apart on a core, whatever anybody asks for. The self-test `short_waits` measures how late they end.
* **Multiple cores (SMP, 0.3 step 5).** Cores are started via Limine's MP request before
bootloader memory is reclaimed. Each core gets its own GDT/TSS, IST stacks (double fault, NMI, machine check), LAPIC timer, boot stack (which
becomes its idle thread) and per-CPU data via the GS base. At most 16 cores (`sync::MAX\_CPUS`):
excess cores, or cores that do not get stacks, are parked with interrupts disabled and
never started (DOS-012). The event `SMP\_STARTED` states how many started out of how many
existed. A core is counted as free from the bootloader only once it has its own stack, own page tables,
own GDT and own IDT. A parked core remains on Limine's stack, GDT and IDT (an NMI can
use them despite `cli`), so **when any core has been parked, none of the bootloader's memory is reclaimed**
(DOS-015, option B). The same applies if not all APs have left it within 1 s. Both emit
a warning in `MEMORY\_RECLAIMED`: better 1–2 MiB left in reserve than a core running in memory that has been handed
out again. Giving parked cores their own stack and own tables (option A) can be done later.
* **One shared queue, one lock.** The scheduler's data (the thread table and each core's current and
previous thread) is protected by a spinlock that is always acquired with local interrupts disabled (DOS-003).
The lock is held *across* the thread switch and released by the thread taking over, and the old thread is marked
`on\_cpu` until then, so no other core can select it or free its stack before registers are
saved. `reap` double-checks against all cores' current and previous thread. Per-CPU queues come
when a single lock becomes a bottleneck.
* **Urgent threads** ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md)): the threads of the sound guest are chosen before all others, and when one
wakes it takes a core from an ordinary thread at once instead of at the next tick. Each may do so for 10 ms of every 40
(counted when it is switched and at each tick), and is an ordinary thread for the rest of them, so a guest that never rests cannot
take a core from everybody else. Only the kernel makes a thread urgent. The self-test `urgent_threads` measures both, with every core busy.
* **Light threads** ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md), "Proposal: programs that wait"): a thread that has
used less than 10 ms of the last 40 mostly waits for something. When it wakes and no core is idle, it takes the core of a thread that
has used more, instead of waiting for that core's next tick. This is no privilege: every thread is light until it has used its part, has
computed for half a tick without a pause or polls with `yield`, and each core gives light threads at most half of its time before others, so a flood of small work cannot shut out a program that computes. Urgent threads
still go first and can take the core of a light one. The self-test `urgent_threads` measures this too.
* **Real-time (goal,** [**ADR-0018**](adr/0018-realtime-and-audio.md)**):** apart from that the scheduler lacks priorities today,
but shall gain classes (time-sharing, real-time with fixed priority as a capability and ceiling limit,
later reservation per period), priority inheritance, affinity
and locked memory. These were planned for 0.5 and 0.6 and are now scheduled before audio
([ROADMAP.md](ROADMAP.md), "Moved, not yet done"). No work with interrupts disabled or under the scheduler's lock may have
unbounded length. Latency is measured in worst case and jitter, not only average. What is built now must
not lock the 100 Hz tick or the 10 ms resolution into any interface.
* **Wake-up IPI (DOS-039):** `sched::wake` that makes a blocked thread ready sends a reschedule IPI
(vector 0xF1) to an idle core that may run it (its pinned core, or any idle core), so the thread runs at
once instead of at that core's next tick (up to 10 ms). A busy core takes it at its next tick
(round robin), unless it is urgent or light. Found by the IPC round-trip measurement: across cores a call took exactly one tick.
A new thread goes the same way (`spawn_boxed`, DOS-319), except that it waits for a tick when no core is idle. A core
that is idle when a device interrupts it looks for ready threads itself after the handler (DOS-243).
* **TLB shootdown:** when a mapping is removed on one core, the others receive an IPI (vector 0xF0) and
flush the address from their TLB before `unmap` returns. `unmap\_range` removes an entire range
(at most 64 pages at a time) with a single shootdown and returns the pages only afterward; kernel stacks
are freed this way (DOS-035: one shootdown per page waits on all cores once per page). Cores spinning on a lock with interrupts
disabled still respond (`arch::smp\_poll` in the spin loop), otherwise two cores could wait on each other.
**No migration mid-way (DOS-020):** `unmap` and `tlb\_shootdown` keep interrupts disabled from
removal and local invalidation until the last acknowledgment, so the core counted as "me"
in the mask is the same core all the way (checked, `shootdown\_migrated`). `poll` reads, invalidates
and acknowledges also without interrupts. **Timeout (DOS-024):** if the shootdown is completely stalled for 2 s (measured with TSC,
which works with interrupts disabled) the kernel halts with `tlb\_shootdown\_timeout` and the mask of
cores that did not respond. "Stalled" means no new acknowledgment and, in the queue, no new request:
waiting a long time for one's turn when everyone responds is not a fault (many virtual cores on few
host cores). TSC is measured against PIT so that error can only make timeouts longer, never shorter. `unmap` never returns without all acknowledgments, so the page is never
freed. A core that is halted (`halt`, panic) is no longer counted and acknowledges what is waiting.
* **Panic with multiple cores (DOS-021):** interrupts are disabled and **one** core is chosen atomically. It
stops other started cores with directed NMIs (which arrive even with interrupts disabled;
parked cores receive none, they sit on Limine's tables) and waits at most 100 ms for acknowledgment.
A core that panics after it is stopped silently; panic during panic writes one line directly to
the serial port and halts. Nothing in the error path waits indefinitely on a lock: the event log tries
with a limit, test mode and emergency output write directly to the serial port. The console's lock is broken **only**
if all other cores have confirmed they have stopped; otherwise the error is written only to the serial port. The same path
is used when a shootdown gives up, since the core that does not respond could hold any lock.
* **Failed startup of a core (DOS-023):** stacks are allocated first and `CpuInfo` is registered
last. If anything fails, whatever was taken is returned, the core is parked and its index is not consumed,
so the next core starts as usual.
* **`sti; nop`:** `sti` takes effect only after the next instruction. With only `sti; ret` and then the next
lock's `cli`, timer interrupts almost never got a slot in QEMU (approx. 4 per second instead of 100 per
core during the stress test). `nop` after `sti` provides a guaranteed window.

## User mode and processes (0.4)

* **Process = address space + thread.** `process::spawn` creates an `AddressSpace`, copies the program's
segments to new pages (via HHDM, before they are mapped, so that user code is never writable in
user space), maps a stack (16 KiB at a random address, guard page below) and starts
a kernel thread that jumps to ring 3 with `iretq`. The process is held by the thread in the scheduler and
dropped when the thread is reaped, so no owned value remains on the kernel stack which is never unwound.
* **The image is checked before anything else** (`process::check\_image`, DOS-027, DOS-028): each
segment page-aligned, at least one page, not both writable and executable, entirely in the user half with
checked arithmetic (size and end must not overflow), no overlaps with other segments
or with the stack and its guard page (adjacent is fine), at most 16 segments and at most
`MAX\_PAGES\_PER\_PROCESS` pages including the stack. The entry point must lie in an executable segment and
is thus canonical and in the user half: `iretq` to a non-canonical address would otherwise raise #GP
in ring 0. Nothing is allocated and no thread is created until everything passes.
* **GDT:** kernel code (0x08), kernel data (0x10), nothing (0x18), 32-bit user code (0x20), user data
(0x28), user code 64-bit (0x30), TSS (0x38), nothing (0x48-0x58), a data segment for 32-bit user code (0x60).
The order is fixed by `syscall`/`sysret`: the `sysret` base in STAR is 0x20, so 64-bit code sits at base + 16
and data at base + 8. The user's selectors have the numbers that Linux gives them, because programs can store
them and jump by them.
* **32-bit code** (ADR-0017 requirement 6, `arch/x86_64/compat.rs`): 0x20 and 0x60 are empty entries, and a
selector there raises #GP (self-test `user\_faults`, case `user-cs32`). Only a thread of a Linux program that
has asked for it (`thread_set_base` with 3) has them, while it runs: the scheduler fills them in for the CPU when it
switches to such a thread and empties them when it leaves it, together with DS, ES and FS. The kernel builds both
descriptors, and the program chooses only the base of one, below 4 GiB. The code comes into the kernel by
exceptions and interrupts alone (self-test `user\_compat`).
* **Personality per process** (ADR-0017 requirement 1): `process::Personality`, Native = 0 and Linux = 1,
set in `process::spawn` and never changed. The kernel has no Linux calls. A process with the Linux
personality registers an entry and the range of its own runtime code once (`syscall_redirect`, ABI 0.46),
and every `syscall` from outside that range then continues at the entry in user mode, with `iretq` instead
of `sysret` because `rcx` and `r11` must survive. The scheduler writes the running process's redirection
into a per-CPU table before every switch to a user thread, and the syscall path reads it without a lock and
before interrupts are on. Registering needs a process with one thread, so no other CPU can have an old
copy. An unknown personality creates no process (`SpawnError::NotSupported`).
* **Per-core TSS:** `rsp0` = the running thread's kernel stack, set by the scheduler before every
thread switch (same value in per-CPU data for `syscall`). IST 1 double fault, IST 2 NMI, IST 3
machine check (DOS-025). No I/O bitmap.
* **GS base and `swapgs`:** in the kernel GS points to per-CPU data, in user mode to the user's base.
The FS and GS base are per thread and set only with syscall 9 `thread\_set\_base`, which requires a value
in the user half (ADR-0017 requirement 6). The scheduler writes the thread's values to `FS\_BASE` and
`KERNEL\_GS\_BASE` before every switch to a user thread (the user's GS base sits in `KERNEL\_GS\_BASE`
while the kernel runs, and `swapgs` on the way out swaps); a new thread starts at 0. **CR4.FSGSBASE is explicitly off** on each core and checked
immediately (DOS-029): with it on, ring 3 could set the GS base itself (`wrgsbase`), to an address in
the kernel half, and the exception stub would mistake it for the kernel's. Syscalls and hardware interrupts switch with `swapgs` based on CS;
the exception stub looks at the GS base itself (works even in the window around `swapgs`). `lfence` after
the branch (CVE-2019-1125).
* **Syscalls (`syscall`/`sysret`):** `SFMASK` clears IF, TF, DF, AC, NT, IOPL and RF. All
registers except `rcx`, `r11` (and the return values `rax`, `rdx`) are preserved. A return address outside
the user half terminates the process instead of `sysret` (non-canonical RCX otherwise raises #GP in
ring 0 with the user's stack on Intel, CVE-2012-0217). RFLAGS is cleared of IOPL, NT, RF and VM.
* **Faults in user mode** (page fault, #GP, #UD …) terminate the process and are logged as `USER\_FAULT`; the kernel
continues. In a Linux process they can go to the runtime instead (`kernel/src/upcall.rs`, ADR-0049): the kernel writes the
registers to memory of the thread's choice and continues it in the runtime's code. Exceptions and interrupts from a program
have one way in (`toren_from_user`) and one way out (`toren_irq_return`). NMI, double fault and machine check from user mode count as kernel/hardware faults
(they run on IST stacks which must not be left via a thread switch).
* **SMEP/SMAP** are enabled when the CPU has them: the kernel can neither execute nor read user memory by accident
(`crash smep`, `crash smap`). Syscalls with pointers copy via the space's lock and HHDM, never with
`stac` (MEMORY.md, User pointers).
* **Threads in a process** (`thread\_create`, `thread\_exit`): `exit` sets the process's status, and
other threads terminate at the next syscall or interrupt in user mode (at least every 10 ms with
the timer). The process counts as finished once status is set and all threads have terminated. Who is the last
thread is determined by the decrement itself (compare-exchange), and the last one sets status (`Exited(0)` if
none was set before) before the counter reaches 0 (DOS-030): 0 threads always means status exists.
* **x87, SSE and AVX in user mode, never in the kernel** (DOS-233). Every user thread has a save area of 832 bytes
(XSAVE, or FXSAVE on a processor without AVX), allocated with the thread; no memory for it is an error from its creation. The scheduler saves the registers
of the user thread it leaves and loads those of the one it enters, at every switch, never on demand
through CR0.TS and #NM: that way leaks registers speculatively (LazyFP, CVE-2018-3665). New threads load
defined initial values, so nothing is left from the thread before. The x87 pointers are cleared before every load, since some
processors do not load them (CVE-2006-1056). While the kernel runs, the registers still hold a program's values, so
`tests/check-kernel-simd.py` checks that no instruction in the finished kernel uses them.
Toren's own programs are built without SSE, except those that gain from it
([ADR-0060](adr/0060-programs-that-use-sse-and-aes.md)): `tfs-server`.
AVX is on (XCR0 has x87, SSE and AVX) where its registers stay private. Two families of processors leak them between programs unless
their microcode is new enough: Intel's from Skylake to Rocket Lake (GDS or Downfall, CVE-2022-40982) and AMD's Zen 2
(Zenbleed, CVE-2023-20593). Toren loads no microcode. On such an Intel processor AVX stays off (CR4.OSXSAVE clear, #UD) until
the computer's firmware brings the microcode, which Linux leaves to the user (`gather_data_sampling=force`). On Zen 2 the kernel sets the bit in `DE_CFG`
that stops the leak; in a virtual machine it cannot, and AVX stays off there. The log says which it is at start. All of this is
decided by the first CPU, and another one that differs from it gets no work.
A switch saves with XSAVEOPT where the processor has it, which skips what is unused, so a program that leaves AVX alone does not pay for it.
AVX-512 would make the area 2,688 bytes for every thread, and has not been tried.
* **Limitations (still true on `main`):** memory only at fixed addresses and without executable (JIT
comes with its own capability); every switch of space flushes the TLB (PCID only keeps the
kernel's and the program's root apart on a CPU that isolates them, `arch/x86_64/isolation.rs`); no AVX-512 in programs (see above).

## Synchronization (0.3)

Rules for all code in the kernel (`kernel/src/sync.rs`):

|Rule|How it is enforced|Test|
|-|-|-|
|A lock disables interrupts on its CPU until **all** locks and interrupt guards there are released, in any order|per-CPU counter (`IrqGuard`): first guard saves state, last restores it|self-test `irq\_nesting`|
|A lock cannot be released on a different CPU than where it was acquired|`Guard` and `IrqGuard` are not `Send`|compile-time check in `sync.rs`|
|No voluntary scheduling (`yield\_now`, `sleep\_ms`, `exit`) with a lock held|counter must be zero, otherwise kernel halts (`schedule\_with\_lock`)|`crash:yield\_locked`|
|Per-CPU state is never shared between cores|core index is checked against `MAX\_CPUS` (16), no modulo. An out-of-range index halts the kernel (`cpu\_index\_out\_of\_range`). SMP startup must not start more cores than that (DOS-012)|self-test `cpu\_index`|
|Interrupt state belongs to the thread|saved on the thread's stack at thread switch, zeroed for new threads|all thread tests|
|The interrupt counter cannot be zeroed or overwritten by safe code (DOS-019)|`save\_for\_switch`, `restore\_after\_switch` and `reset\_for\_new\_thread` are `unsafe` with explicit preconditions and used only by the scheduler; `IrqSaved` cannot be created, copied or cloned outside `sync`, and there is no constant for "no guards". Calling with interrupts enabled halts the kernel (`switch\_state\_misuse`)|`tests/compile\_fail.sh`, `crash:switch\_state`|
|No allocation with interrupts disabled in the scheduler|preallocated thread table|audit|
|No reading of locked data without a lock|`Mutex::peek` no longer exists, fault handler reads atomic fields|audit|
|Scheduler data is shared safely between cores (DOS-003)|spinlock + local interrupts off, held across thread switch, `on\_cpu`|self-test `smp`, `spawn\_smp`, `stress-bios`|
|Page tables are accessed memory-safely by multiple cores and by the CPU (DOS-014)|entries are `AtomicU64` via shared references, never `\&mut`; `map`/`unmap` under lock; `translate` reads lock-free, but only the kernel half (those tables are never freed, and PML4 entries are frozen after boot); user-half tables are freed and accessed only with the address space's lock (0.4, MEMORY.md); A/D bits are preserved (only `store` into non-present entries, `swap` on removal)|self-test `paging\_smp` (all cores simultaneously, audit in parallel)|
|`audit` never allocates with the page table lock held|buffer is reserved before the lock; if insufficient the lock is released and the walk is retried|self-test `paging\_smp` (`audit\_with\_capacity(1)` gives the same answer)|
|Bootloader memory is not reclaimed when a core might use it (DOS-015)|AP is counted free only after own GDT/IDT; parked core prevents reclamation|test case `parked-bios-smp20` (nothing reclaimed), self-test `reclaim`|
|A stack is never freed while a core is standing on it|`reap` requires dead thread, `on\_cpu` off, and no core having it as current or previous|self-test `spawn\_smp` (counter `stack\_violations` must be 0, and the check must answer yes for a running thread)|

Lock order (never acquire a lock to the left while holding one to the right): `mm::stack` →
page tables → `mm::frame`, and heap → page tables → `mm::frame`. `audit` allocates only
without the page table lock. TLB shootdown occurs after the page table lock is released but before `unmap`
returns, and waits on the other cores, which respond even while spinning on a lock. A core
auditing (`audit`) with the lock held responds when the audit is done.
Capabilities (0.5): a process's table → the capability arena; neither is held while allocating
(arena chunks are allocated before, freed objects and chunks dropped after), and revocation releases
the arena lock every 64 nodes. IPC (0.5): an endpoint's queue → a call → the scheduler; messages
and the capabilities in them are dropped only after these are released, since closing a capability
can take an endpoint's lock.
The event log, the system log and the console are acquired last and hold no other locks. The scheduler's lock is never acquired
simultaneously with any other lock: with it held no others are acquired, and voluntary thread switches with a lock
held are halted (above), so it cannot be acquired while another is held either.

**The memory model (principle):** common kernel code must never assume x86's memory model (TSO).
Synchronization shall be correct according to Rust's memory model, so that it holds even on weakly ordered
architectures like AArch64, and `unsafe` must never be used to bypass that. In practice: data
between cores passes only via atomic types or locks, never via plain variables or `volatile`.
Acquiring a lock and reading published data is done with `Acquire`. Releasing a lock and publishing initialized data
is done with `Release`. Independent counters (statistics) may use `Relaxed`. `volatile` is only for
device registers (MMIO). What barriers result (none extra on x86, `LDAR`/`STLR` or `DMB` on ARM)
is decided by the compiler. Architecture quirks (like `sti; nop` above) stay in `arch/` and are documented there.

## Cores: identity, topology and plan

Per core there are three kinds of data, logically separated because they change at different rates and by different code.
This is a separation of responsibilities, not three allocations:

|Kind|Contents|Where|Changes|
|-|-|-|-|
|`CpuInfo`|internal index (`cpu\_id`), hardware id (`hw\_id`: APIC-ID, later MPIDR), socket, core, SMT thread, L2 and LLC domain, NUMA node, capacity|`kernel/src/cpu.rs`|once, at boot, thereafter read-only lock-free|
|CPU-local|interrupt nesting (`sync`), index and interrupt counters (`arch::smp`), per-CPU base register (GS\_BASE, later TPIDR\_EL1)|`sync`, `arch`|constantly, only by the core itself, one cache line per core|
|Scheduling|current and previous thread, later run queue and load|`sched`|under the scheduler's lock|

Topology is `None` until actually read in. `None` means "unknown", not "all share the same
cache", which 0 could have been interpreted as. Capacity is 1024 for all cores (same scale as Linux:
the fastest core has 1024). The scheduler uses only which CPUs share a core (SMT) yet.

**How cores are started is a matter for the architecture layer.** On x86\_64 Limine starts them (INIT/SIPI and
the trampoline to 64-bit are handled by Limine). On AArch64 Limine can do the equivalent with PSCI. The rest
of the kernel sees only `crate::cpu` and `arch::smp`: index, `CpuInfo`, IPI and TLB shootdown.

||x86\_64|AArch64|
|-|-|-|
|Hardware id|APIC/x2APIC ID|MPIDR\_EL1 (affinity fields)|
|Topology|ACPI MADT, PPTT, SRAT, CPUID|ACPI or Device Tree|
|Startup|Limine (INIT/SIPI)|Limine or PSCI|
|Local interrupts, IPI|Local APIC|GIC, SGI|
|Timer|LAPIC timer|ARM Generic Timer|
|CPU-local data|GS\_BASE|TPIDR\_EL1|

Plan in phases (no change to the roadmap, phases are inserted where they fit):

|Phase|Contents|When|
|-|-|-|
|Symmetric SMP|all cores equal, unique indices, IPI, TLB shootdown, correct memory ordering|done in 0.3|
|Topology|populate `CpuInfo` from MADT/PPTT/SRAT, CPUID or Device Tree: SMT, cache, clusters, NUMA|package, core and SMT thread on x86-64 (CPUID); the rest later|
|Cache-aware scheduling|avoid unnecessary migration between cores and cache domains|later|
|Capacity-aware scheduling|P/E cores, big.LITTLE, clusters with different cache (X3D)|later, tested separately|
|Energy-aware scheduling|performance vs. energy|considerably later|

Cache and capacity are separate concerns and shall be buildable and testable separately. A single
capacity number is not enough in the long run: a core with more cache is not faster for everything, and SMT threads
share execution resources. Therefore the fields for topology already exist. Only the SMT threads are used so far, for
protection ([ADR-0075](adr/0075-the-threads-of-a-core.md)): the first thread of every core has the lowest indices, so idle cores are taken before second threads.

## Graphics, honestly

A driver for a modern graphics card is among the largest things in an OS, so Toren does not write one. Today everything is drawn by
the processor into the firmware's framebuffer. The way to the graphics card is to lend it to a small Linux guest, and programs reach it
through `virtio-gpu` ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md), being built). The screen stays with Toren. How
the Pi 5's V3D is reached is not decided.

## Outside an OS's control

Firmware bugs and firmware rootkits, vendor Secure Boot keys, Raspberry Pi's RSA-based
boot chain, CPU bugs and microcode, closed firmware in GPU/Wi-Fi/SSD/Intel ME/AMD PSP, physical
lab attacks, and a user who gives away their recovery key. See
[THREAT\_MODEL.md](THREAT_MODEL.md).



## x86-64 speculation barriers

Each CPU checks its own CPUID features during initialization. On Intel CPUs
that advertise IBRS/IBPB and AMD or Hygon CPUs that advertise IBPB, the scheduler
issues IBPB before entering a different user address space. A kernel or idle
thread leaves the last user domain recorded. Threads sharing an address space
do not cause a barrier. On AMD and Hygon processors without IBPB_RET, Toren fills the
return stack buffer immediately after IBPB.

**On by default, and the user may turn it off (John, 2026-12-29).** Without a choice the barrier runs on every CPU that has it, also where it is
expensive (48 us per process switch on an AMD E2-9000e, DOS-209, [#475](https://github.com/PsychoTed/Toren-OS/issues/475)). `barrier = "off"` in
`toren/boot.conf`, or `barrier=off` on the boot line, turns off both it and the fill of the return stack buffer, also between a program and a virtual machine. `protection_set` ([ABI.md](ABI.md)) changes it while the computer runs. The boot line wins, so
`barrier=on` there starts a computer with the barrier. Without it a program can steer what the next one on the CPU does speculatively, and learn
from it (Spectre v2). `security` says when it is off. `VERW` and page table isolation below cannot be turned off. This replaces the decision of 2026-12-19, when there was no way to turn it off.

Intel CPUs use memory-operand VERW before the first entry to user mode,
before SYSRET, and before returning from an IRQ to user mode. The selection
uses MD_CLEAR and the MDS_NO, TAA_NO and TSX_CTRL capability bits. The
TAA-only path needs active TSX and the architectural TSX control capability.
FB_CLEAR and the three MMIO immunity bits govern the MMIO Stale Data case.
RFDS_CLEAR and RFDS_NO govern the RFDS case. Both are evaluated independently
of MDS_NO. Toren clears on every user return on affected CPUs, since user-space
drivers can access MMIO. AMD and Hygon do not use these Intel buffer-clearing
mechanisms.

AMD's processors of families 19h (Zen 3 and Zen 4) and 1Ah (Zen 5) are open to TSA (DOS-304): a program can learn what the kernel or
another program handled shortly before. `VERW` clears that too, with new enough microcode. Family 1Ah says when it does (`VERW_CLEAR`). Family 19h does not, so there the microcode's
revision is compared with AMD's list [\[TSA\]](https://www.amd.com/content/dam/amd/en/documents/resources/bulletin/technical-guidance-for-mitigating-transient-scheduler-attacks.pdf). These processors also clear before
they sleep, since the other thread of the core then gets their part of the buffers. Toren loads no microcode: it comes with the computer's firmware, and `security` says when that is too old. Processors that say that they are safe
do not pay.

Before a virtual machine runs, `VERW` clears on every processor that uses it. On AMD the guest is told that it clears, or that the processor is safe, so that it protects its own programs from each other (DOS-325). Selection depends on the CPU and microcode exposing the features.
This does not cover retpoline or CET.

`LFENCE` stops speculation in the kernel's entry code, and keeps the order when the clock is read. On AMD's and Hygon's processors it holds back what comes after it only with a
bit set (`DE_CFG`, MSR C001_1029, bit 1). Each CPU sets it at start, where the processor does not say that it always does so (DOS-317). In a virtual machine that is up to the host.

AMD's Zen 1 and Zen+ (family 17h, models 00h to 2Fh and 50h to 5Fh: Ryzen 1000 and 2000, the first EPYC, and some Ryzen and Athlon 3000 with graphics) and Hygon's family 18h leave parts of a division in the divider, where another program can find them
(CVE-2025-54505, [AMD-SB-7053](https://www.amd.com/en/resources/product-security/bulletin/AMD-SB-7053.html)). Each CPU sets bit 9 of `FP_CFG` (MSR C001_1028) at start, which prevents it (DOS-361). `security` says so. In a virtual machine that is up to the host too.
None of the computers that Toren is tested on has such a processor: the choice of processors is tested, the bit itself is not.

### The kernel against Spectre v2 (DOS-303)

A program can teach the processor where the kernel's indirect jumps go. Processors with enhanced (Intel) or automatic (AMD) IBRS prevent it once a bit is set at start. Older ones with IBRS
must be told at each way into the kernel, and told off on the way out, which about doubles the cost of a system call. There it is done
for Linux and Windows programs and virtual machines, unless the user chooses more or less with `branches=`. While the barrier between programs is off it is done for all.
AMD's processors of family 17h (Zen 1 and Zen 2) and Hygon's are different: some have no IBRS, as the Ryzen 7 3700X, and on the others it does not cover the kernel's returns (DOS-324). There the barrier (IBPB) and a fill of the return buffer do the same work at each way in (DOS-315,
[#1178](https://github.com/PsychoTed/Toren-OS/issues/1178)), for the same programs. That also makes the kernel's returns safe from what the program taught (Retbleed), which IBRS would not there. The program has STIBP meanwhile, if
the processor has it. The program's own branches are forgotten as well, so it goes on more slowly after each call. Interrupts and exceptions meet a few branches before the barrier, which a system
call does not. Older AMD processors without IBRS stay open: on an E2-9000e one barrier takes about 48 µs. `security` says so.
`switch_user_domain` decides when a CPU changes program, after the barrier. [ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md) has the rules, what is not covered, and what it costs. `security` shows the state.

An empty system call on John's Ryzen computers, in cycles, with `test=core_threads_speed` on the hardware test image on 2026-12-30 (two rounds):

| Processor | Neither | IBRS | `VERW` | Both |
|---|---|---|---|---|
| Ryzen 7 5700X3D (Zen 3, microcode 0x0A201213) | 181 / 181 | 431 / 421 | 703 / 690 | 947 / 923 |
| Ryzen 7 3700X (Zen 2, microcode 0x08701035) | 227 / 227 | has none | not needed | |

On the 5700X3D both together add about 0.25 µs to a call from a Linux or Windows program, and `VERW` alone about 0.17 µs to one from Toren's own. A message there and back takes 7 µs on one CPU without them and 8 µs with both.
On the 3700X the barrier takes an empty system call from a Linux or Windows program from 225 to 1891 cycles, and a message there and back from 8 µs to 9 or 10 (the hardware test on 2026-12-30, two rounds). Toren's own programs stay at 225.
Real programs have not been measured on either. In the test of the core's two threads, one thread per core kept 51 to 97 % of the speed on the 5700X3D and 53 to 99 % on the 3700X, depending on the work.

### The two threads of a core (SMT, DOS-267)

What a CPU clears when it changes program does not help against a program that runs on the core's other thread at the same time.
So a program that has locked itself in, as browsers do for web pages, and a virtual machine never share a core with anything else at the same time. With at most two cores only the virtual machine is kept apart, since video in a browser stops otherwise. All other programs share: `sched.rs`, "Two threads of one core".
The user can choose more or less with `threads=` on the boot line or in `toren/boot.conf`: one thread per core, all programs apart, or nothing apart. On processors that leak between the threads
(L1TF, MDS, TAA, MMIO Stale Data) only one thread per core protects the kernel, and that is not the default.
[ADR-0075](adr/0075-the-threads-of-a-core.md) has the rules, what is not covered, and what it costs. `security` shows the state.

### Page table isolation (Meltdown, DOS-247)

On Intel CPUs that do not report `RDCL_NO` (`IA32_ARCH_CAPABILITIES` bit 0), a program can read
kernel memory through a transient load as long as it is mapped, and the kernel maps all RAM. There
each process has a second root for ring 3, next to its kernel root: the same user half, and of the
kernel only the entry code, the IDT, the per-CPU table, and per CPU its GDT, TSS, entry stack and the top
page of each IST stack. AMD and Hygon CPUs are not affected and run as before, with one root and no
extra work per system call. A CPU of any other make counts as affected. There is no boot flag to turn it off.

- **Way in:** the stubs load the kernel's root and move the frame from the CPU's entry stack to the
  thread's kernel stack, with `rsp` as the only scratch register, so no register of a program is left
  in memory that the next program's page tables have. **Way out:** the reverse.
- **If a switch is forgotten,** the program does not run unprotected: the user half is NX in the
  kernel's root, so its first instruction faults.
- **TLB:** global pages are off on these CPUs, since a global entry would survive the switch. With PCID
  the kernel runs as 0 and the program as 1, and the switches flush nothing. A changed or removed user
  mapping, or another process, flushes PCID 1 at the CPU's next return to a program.
- **What a program can still find out:** the addresses of the kernel's entry code, tables and
  stacks, so Meltdown still gives away the kernel's random address, as on Linux. An interrupted program's `rip`,
  `rsp` and flags also stay on the CPU's entry stack.
- **Cost,** measured 2026-12-22 on an Intel i5-3230M (KVM guest, median of 5 boots, TSC ticks): an empty system
  call 658 before, 1110 with isolation (about 0.17 µs more), 1932 without PCID. A message between two processes
  on one CPU went from about 31000 to about 40000, but varies too much between boots for an exact figure.
- **Code:** `kernel/src/arch/x86_64/isolation.rs` (start there). `security` shows the state.
