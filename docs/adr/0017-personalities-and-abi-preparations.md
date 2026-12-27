# ADR-0017: Layer model for programs, Linux as personality and ten requirements on ABI and compatibility

* **Status:** Decided, supplemented by [ADR-0042](0042-linux-personality-library-and-process.md)
* **Type:** Architecture
* **Date:** 2026-12-09

## Context

ABI v0 is built in 0.4 and capabilities and IPC in 0.5. Linux compatibility lies far ahead in
the roadmap, but several choices in the kernel's ABI determine whether it can be built at all without redoing the kernel.
An investigation (2026-12-09) compared translation layers (FreeBSD's Linuxulator, gVisor, Asterinas,
illumos LX, WSL1), Linux in a virtual machine and recompilation against an own POSIX layer, and what
Proton (Wine, DXVK, VKD3D-Proton) requires from "Linux".

The most important findings:

* **One IPC hop per syscall can become expensive.** The numbers below are *illustrations* from other
systems and hardware, not predictions for Toren OS: seL4's IPC (call + reply ≈ 1,340 cycles
on Skylake) is on the same order of magnitude as an entire Linux syscall (`getpid` ≈ 670–770 cycles),
and gVisor, which sends every call to a separate "kernel" in user mode, measured in 2019 2.2–2.8×
more expensive syscalls and 12–216× more expensive file opening. Our actual cost is measured with the performance suite in
requirement 9 before anything is moved into the kernel.
* **The Linux ABI is large.** Asterinas needs 240+ syscalls to run Firefox, and Proton
furthermore requires futex\_waitv/ntsync, 32-bit code, `/proc`, `/sys`, namespaces and GPU ioctls.
* **Certain primitives cannot be added afterwards without changing the kernel's basic structure:**
how a syscall selects table, how faults are delivered to user mode, how threads wait, how
address spaces are cloned and which registers are saved per thread.

## Decision

### Three layers for programs

1. **Minimal kernel:** capabilities, memory mapping, threads, time, and IPC (synchronous call/reply,
notification, shared queues according to [IPC.md](../IPC.md)). Unchanged from ADR-0003 and ADR-0004.
2. **Native programs:** POSIX via **mlibc** (clean `sysdeps` layer per OS, already used on the microkernel
Managarm) on top of syscalls and IPC, and an **own Rust `std` target** on top of the same layer.
Recompilation is the normal way to bring in existing software.
3. **Unmodified Linux programs:** via a **Linux personality** per process.

**Refinement from the investigation** (not included in the original sketch, where the personality was a service
receiving every call): the translation runs **in the Linux program's own process**, in the style of
Fuchsia's Starnix in "restricted mode". The kernel can handle a small number of hot calls directly
(wait/wake, memory, threads, exit), everything else is reflected to a Linux runtime in the same process,
and shared services are used only for state common to multiple processes (pid table,
`/proc` view, `fork` accounting, Unix sockets). The goal is no IPC hop on the hot path. Which calls
actually end up in the kernel is decided by measurements (requirement 9), not by this sketch. The runtime has no
more capabilities than the program itself (requirement 10).

The kernel does not need to know which language a program is written in, only which contract (personality)
it expects: native ABI, Linux, or future personalities.

A Linux VM is a fallback for what never works in the personality. It is not built now.

### Ten requirements, from the start

Requirements 1–7 apply to the ABI and have uses even for native programs, so none of them is built only for
Linux. Requirements 8–10 apply to the entire compatibility layer. What is locked is **the behavior and
the security contract**, not the implementation: how the kernel internally selects table, how pages or queues
are organized and similar may be changed after measurements.

|#|Requirement|What it entails|Latest|
|-|-|-|-|
|1|**Personality per process**|Every process has exactly one personality that is decided when it is created and never switched by the process itself. 0 = native ABI, 1 is reserved for Linux. Unknown personality or unknown call gives `NOT\_SUPPORTED`, never a call in another personality. The personality *never* changes which capabilities the process has. How the kernel selects table (a pointer per process or something else) is not locked|0.4|
|2|**Upcall to user mode**|The kernel can save a thread's register context and continue in a handler that the process registered, for faults, reflected syscalls and later signals. Without a registered handler today's behavior applies: the process is terminated and `USER\_FAULT` is logged. **The security contract below applies from the first version**|0.5|
|3|**Wait primitive on user address**|Futex-like: wait until a 32-bit word has changed, and wake. **Wait on multiple words in one call** from the start. Keys that work even in shared memory. Absolute timeout in monotonic time. Requeue may come later|0.5|
|4|**Time page (vDSO)**|A read-only page in every process with parameters to calculate TSC to nanoseconds, protected with a sequence counter. The address is in the start block. Programs read time without syscalls; `clock\_get` remains as fallback and for hardware without reliable TSC. A Linux vDSO is built as a thin shell on top|0.5|
|5|**Memory objects with cloning and sharing**|Memory is objects (capabilities) that can be mapped in multiple spaces and **cloned with copy-on-write**. Native API continues to have only `spawn` (no `fork`, see [MEMORY.md](../MEMORY.md)), but the personality must be able to emulate `fork` without copying all memory|0.6|
|6|**Thread state that does not close doors**|FS and GS base per thread that programs may set via a syscall (see DOS-029 below). XSAVE area of the size the CPU requires (AVX, AVX-512) when floating point is turned on in user mode. **One slot in the GDT is reserved for 32-bit user code** (see below). A syscall path from 32-bit mode is not built now but must not be made impossible|0.4 (FS/GS via syscall, GDT), with the FPU saving (XSAVE)|
|7|**One wait call for everything**|Notifications and shared queues (completion rings, IPC.md) and the wait words from requirement 3 shall be waitable in *one and the same* call. That is the foundation for `epoll`, `eventfd`, NT synchronization (Wine) and programs' main loops|0.5|
|8|**On-demand activation**|Linux compatibility is included by default but is inactive at rest. Only native programs: no Linux runtime or compatibility service runs and no memory budget is reserved for it. The first Linux program starts what is needed, more Linux programs reuse the shared services, and when the last exits the services can be stopped and the resources freed. The kernel's part (requirements 1–7) holds no threads, services or reserved memory when nobody uses the Linux personality|From the first Linux milestone|
|9|**Measure before anything is moved into the kernel**|Functionality is not moved into the kernel based on theoretical gains or others' benchmarks. A performance suite is added when IPC and user mode exist (see below), and every proposal for a new fast path in the kernel is motivated with measurements from it|The suite when IPC exists (0.5)|
|10|**Unchanged security model**|Linux programs never get more privileges than native programs and can never bypass the capability system. Everything the Linux layer shows (filesystem, `/proc`, network, devices) is a view of what the process has already received as capabilities. `root`, `setuid` and similar in the Linux world grant no rights outside that view|Always|

### Security contract for upcalls (requirement 2)

Upcalls are a new security-critical transition between kernel and user mode. The following applies from the first
version, and every point shall have a test (self-test or crash case) when upcalls are built:

1. **No privilege escalation on return.** When the handler returns (the equivalent of
`sigreturn`) the kernel reads the saved context from user memory and **validates every field as
if it came from an enemy**: CS and SS must be user segments (RPL 3) that the process is allowed to use,
RIP and RSP canonical and in the user half, RFLAGS is cleared of IOPL, NT, RF and VM according to the same rules
as the `sysret` path, and FS/GS base follows requirement 6. Invalid context terminates the process; it
is never silently corrected. The same checks that the `sysret` path already has (CVE-2012-0217) apply.
2. **Own stack for upcalls.** The process registers a separate stack for the handler (like
`sigaltstack`). The kernel checks that the entire frame fits in it, in mapped and writable user memory,
before anything is written. If the stack is insufficient, or lies outside, the process is terminated; the kernel
never writes outside the registered stack.
3. **Nesting and recursion.** An upcall may be nested only up to a fixed ceiling (proposal: 8 levels).
A fault *in* the handler while handling the same kind of fault terminates the process (like a double fault),
so that a broken program cannot lock a core in an infinite loop.
4. **Faults in the handler** (page fault, invalid instruction) are treated as faults in the program: new upcall
according to the ceiling above, otherwise the process is terminated and `USER\_FAULT` is logged.
5. **Interrupted syscalls.** A blocking call interrupted by an upcall returns an explicit
status to the kernel's own ABI (not a hidden restart). The personality can choose Linux semantics
(`EINTR` or `SA\_RESTART`) in the runtime; the kernel never restarts a call on its own initiative with
changed arguments.
6. **Concurrent events.** Upcalls are delivered to a specific thread, in order, and queued in a bounded
queue per thread (no unbounded buffering in the kernel, IPC.md). Full queue gives a counted loss that
the handler can read, never out-of-memory in the kernel. During the handler, new upcalls of the same kind
are blocked until the handler returns or explicitly allows them.

### FS/GS base and DOS-029

The exception stub decides today whether `swapgs` is needed by looking at the GS base itself (ARCHITECTURE.md,
User mode). That works only as long as programs cannot set an arbitrary GS base. According to
audit finding DOS-029, the following therefore applies:

* **FSGSBASE (CR4.FSGSBASE, the instructions `wrfsbase`/`wrgsbase`) is disabled** until the kernel's
handling of `swapgs` is safe even when user mode itself controls the GS base (e.g. by deciding
the mode in another way than via the GS base's value, as Linux does with "paranoid entry").
* FS/GS base per thread (requirement 6) is introduced first **via a syscall** where the kernel validates the value
(canonical, in the user half). Turning on FSGSBASE later requires an own ADR and tests showing that
DOS-029 does not return. The Linux personality's `arch\_prctl` goes through the same syscall.

### Performance suite (requirement 9)

Added to the test suite when IPC and user mode exist. Measured in QEMU for trends and on real
hardware for absolute numbers, with results in the same history as the size measurements (TESTING.md):

|Metric|Purpose|
|-|-|
|Native syscall|Base cost|
|Linux call via fast path in kernel|Translation cost|
|Linux call via upcall|Cost for reflection to the runtime|
|IPC call + reply|Communication between processes|
|Wait/wake (requirement 3)|Synchronization|
|Shared memory|Data transfer|
|Thread switch|Scheduling|
|Time via the time page|Time without syscall|
|Page fault on copy-on-write|Memory sharing and process cloning|

### License policy for the compatibility work

* **Into our codebase:** only code under permissive licenses compatible with MIT OR Apache-2.0 (e.g.
BSD, MIT, Apache-2.0, zlib), with notice in THIRD\_PARTY\_NOTICES.md. **The license is verified for the
specific component, file and version being reused**, not only the project's main license.
* **MPL and CDDL** (e.g. Asterinas, illumos LX): only as inspiration for the architecture, no code.
* **GPL:** no GPL code in Toren OS's own codebase. The prohibition does not apply to standalone programs:
GPL applications, development tools, test programs (e.g. LTP) and any driver VMs with
Linux keep their licenses and may be run and distributed as separate programs.
* **Test suites** with permissive license (e.g. gVisor's syscall tests, Apache-2.0) shall be reused
to test the Linux personality. That is an explicit goal.

**The 32-bit slot in the GDT.** Today the order is kernel code, kernel data, user data, user code
(64-bit), TSS, and `sysret` points out kernel data as "32-bit user code" (the slot is never used,
since the kernel only does 64-bit `sysret`). A 32-bit code segment is therefore placed in a new slot
after the TSS when needed, and 32-bit programs enter and exit via `iretq`, not `sysret`. Nothing in
today's order needs to be changed. Nor may the order be changed so that this possibility disappears.

*Amended 2026-12-27: 32-bit code exists, for one purpose.* The installers of many Windows programs are 32-bit even when
the program is not (Notepad++, and everything that is made with NSIS). On Linux, Wine runs such a program inside a 64-bit process:
the program's own code is 32-bit, and everything below it, also every call to the system, is 64-bit. The two jump into each other
with a far jump. So Toren needs no table of 32-bit Linux calls and no 32-bit ELF programs, only this:

* The user's selectors got the numbers that they have on Linux, since Wine has them written in its code. The slot for 32-bit code is
  therefore directly before user data, where `sysret` with a 32-bit operand would look for it, and not after the TSS.
* A thread asks for it with `thread_set_base` (3), with the base of one data segment, in which such code finds what belongs to its
  thread. On Linux that is `set_thread_area`, and the library answers it.
* An exception tells the runtime which code it was in, and the runtime goes back with a far jump.

What it adds for an attacker, all of it only for a Linux program that has asked:

| New | What holds |
|---|---|
| Two descriptors that user mode can load | The kernel builds them, always for ring 3 and always one code segment and one data segment. The program chooses 32 bits of a base. No LDT, no call gates, no 16-bit segments, no other types. |
| Exceptions and interrupts from 32-bit code | The same gates, stubs and stack as before. The processor saves CS and SS, and `iretq` takes them back. The kernel never uses a program's segment itself. |
| `syscall` from 32-bit code, on AMD only | An entry of its own of two instructions, which answers "no such call" and touches no memory. |
| `sysenter`, `int 0x80` | #GP, as before. The registers of `sysenter` are now set to 0 at start instead of left as the firmware had them. |
| DS, ES and FS follow the thread | Only selectors that the kernel knows are loaded again, all others become 0. The next thread gets none of them. |
| Addresses in 32-bit code | They reach the lowest 4 GiB of the process's own memory, through the same page tables. |

It is off for all other threads, whose slots are empty while they run. A program that locks itself in (`give_up_syscalls`), as the browser's
sandboxed processes do, cannot ask for it and loses it if it had it. Native programs cannot ask at all.

**Proton** is a goal for 1.x or later. The foundation is the mechanisms above, not Proton-specific code.

**Not decided now:** which Linux version the personality reports, `/proc` and `/sys`, namespaces,
which Linux calls are supported, and which calls get a fast path in the kernel (requirement 9). Those are taken when the first
Linux milestone begins ([COMPATIBILITY.md](../COMPATIBILITY.md)). **The GPU strategy is kept open longer
than the Linux ABI**: own drivers, ported drivers (via a LinuxKPI-like layer), Magma, a
Linux-based driver domain and virtio-gpu (as first development platform) are investigated separately before 0.12.

## Alternatives considered

* **The personality as a service receiving every Linux call via IPC:** cleanest for a microkernel,
but gVisor's experience indicates a significant cost (see Context). Rejected as starting point
for the hot path; services are used for shared state. The measurements in requirement 9 may change
the distribution.
* **The Linux ABI directly in the kernel** (Linuxulator, WSL1, Asterinas): fastest, but moves hundreds of
calls and Linux semantics into ring 0, in violation of ADR-0003.
* **Only Linux in a virtual machine:** almost full compatibility, but requires a hypervisor, more
memory, and does not solve the GPU question by itself. Kept as fallback.
* **Only recompilation (no Linux layer):** cheapest, but locks out everything without source code, like
Steam and games.
* **musl instead of mlibc for native programs:** musl assumes Linux syscalls and Linux semantics
throughout the library, so a port to an own ABI becomes practically a rewrite. musl is used
instead as a test target for the Linux personality (statically linked programs).
* **WebAssembly runtime in the kernel:** violates W^X without exception in the kernel (ADR-0015) and
the microkernel principle. A Wasm runtime as a regular program with JIT capability is still possible.

## Consequences and accepted drawbacks

* Upcalls are a new path where a saved context comes from user memory. It is a known source of
serious bugs in other systems, hence the security contract and the requirement for tests for every point.
* The kernel gets a few more primitives earlier than otherwise (upcalls, wait-on-multiple, time page,
memory objects). Each one is also needed by native programs (JIT, GC, mutexes, time without syscalls,
shared memory), so nothing is built only for Linux.
* The Linux runtime in the process cannot protect itself against the program it translates. That is intentional:
it has the same rights as the program, so a bug there gives nothing the program did not already have.
* The own Rust `std` target practically requires `-Zbuild-std` (nightly) or that the target is accepted into
rustc. That clashes with ADR-0001 (stable Rust) for that specific build until it is solved. The kernel is not
affected.
* Proton is still far away. The GPU stack (Vulkan 1.4 via Mesa requires a kernel driver with
the Linux DRM interface) is one of the biggest obstacles, but the Linux ABI, synchronization, containers
(pressure-vessel) and drivers are together equally extensive. Games with kernel-level anti-cheat are assumed
never to work.
* FSGSBASE remains disabled for a time, so setting FS/GS base costs a syscall (relevant for certain
runtimes and Wine). That is accepted until DOS-029 is resolved.
* The timeframes in the table are requirements on when the primitive shall exist at the latest, not a change to
[ROADMAP.md](../ROADMAP.md).

