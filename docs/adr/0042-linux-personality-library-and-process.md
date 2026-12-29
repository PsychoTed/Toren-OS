# ADR-0042: The Linux personality is a library with a host interface, tested on Linux

* **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
* **Type:** Architecture
* **Date:** 2026-12-22
* **Supplements:** ADR-0017

## Context

ADR-0017 decided that Linux system calls are translated inside the Linux program's own process. It
left open how that code is organized, how it is tested, and what the first Linux milestone needs.
The work starts now, in parallel with user-space ASLR
([#637](https://github.com/PsychoTed/Toren-OS/issues/637)), which must be done before Linux programs
run on Toren.

State of ADR-0017's requirements on `main` (ABI 0.42):

| Requirement | State |
|---|---|
| 1 personality per process | done: Linux is reserved, every call gets `NOT_SUPPORTED`, `process_spawn` takes only 0 |
| 2 upcalls | system calls since ABI 0.46, faults and interruptions since 0.57 ([ADR-0049](0049-faults-and-interruptions-to-the-linux-runtime.md)) |
| 3 wait on address | missing |
| 4 time page | the numbers for it since ABI 0.70 (`wall_clock_get`), without a page |
| 5 memory objects | sharing done, copy-on-write clones missing |
| 6 thread state | FS/GS base and the 32-bit GDT slot done; **floating point and SSE are off in user mode** |
| 7 one wait call | notifications and endpoints done, wait words missing (requirement 3) |
| 8–10 | rules, followed below |

The FPU row is the surprise. SSE is part of the x86-64 baseline and compilers use it for ordinary
code, so even a `printf` hello world built with musl contains SSE instructions. No Linux program
runs until the kernel saves that state per thread.

## Decision

1. **The translation is a library, `linux/` (crate `toren-linux`):** `no_std`, no `unsafe`, no
   knowledge of Toren. What it needs from below (map memory, write to the console, read a clock) goes
   through one trait, `Host`. The library keeps its own map of the program's address space, and that
   map decides whether a pointer is good.

2. **It is tested with real programs on ordinary Linux, before Toren can run any.** The test host
   starts a traced process, empties its address space, and lets the library load the program and
   answer every system call (`PTRACE_SYSEMU`: Linux never sees them). The same program also runs
   natively, and output and exit status must be equal. This tests loading, the first stack, memory
   and errors against the real thing in CI, and finds what is missing for a new program in seconds.

3. **On Toren the process holds two programs:** the runtime (the library with a host on native calls)
   and the Linux program. The launcher puts the runtime and the program's executable segments into one
   ELF file for `process_spawn`, so the kernel loads both and neither needs the right to create
   executable memory. The kernel's loader does not change. Fixed-address Linux programs are linked at
   low addresses, usually `0x400000`, so native images, stacks and mappings stay above 4 GiB.

4. **A thread is in the program or in the runtime, and the kernel tells them apart by address.** The
   runtime registers its entry and the range of its own code once (`syscall_redirect`). A `syscall`
   instruction in that range is a native call. From anywhere else it continues at the entry in user mode,
   with the program's registers unchanged. The process keeps its one personality all the time (requirement
   1); what changes is only who is running. A program that jumps into the runtime gains nothing: the
   capabilities are those of the process (requirement 10). The way back is an ordinary jump, so one Linux
   call costs one entry into the kernel, plus those that the answer needs.

5. **What programs are told:**
   * `uname` reports Linux **5.15**, the version FreeBSD's Linux layer also reports. Programs that want
     newer calls try them and handle `ENOSYS`. Raising it is a one-line change.
   * User and group 1000. There is no user 0, and no number would give any rights.
   * Memory that is to be writable and executable is one of the two at a time, page by page (W^X, ADR-0015). The library
     switches when the program does the other thing. Without faults from the host it is refused with `EACCES`, which is
     what Linux with SELinux answers.
   * A call the library does not have gets `ENOSYS` and is recorded, never a made-up success.

6. **Order of the work:** see the milestones in [COMPATIBILITY.md](../COMPATIBILITY.md). The kernel
   list there is ordered by what blocks the next milestone.

## Alternatives considered

* **Test only on Toren in QEMU.** Nothing to compare with, minutes per run, and blocked by the kernel
  work above.
* **Test with recorded traces (`strace`).** Shows which calls a program makes, not whether the program
  survives our answers.
* **`Syscall User Dispatch` in the test host** instead of `ptrace`: closer to the final design, since
  the calls are handled in the same process. But the program and the test would share thread-local
  storage, signals and address space, which makes the test host the hard part.
* **The library as a service** or **in the kernel:** rejected in ADR-0017.
* **A switch per thread instead of a range** (as in Linux's Syscall User Dispatch, which has both): the runtime
  would have to turn it on and off around every call, and a signal between the two would find it wrong.
* **A second image loaded by the kernel:** more code in the kernel for what a launcher can do outside it.

## Consequences and accepted drawbacks

* Speed says nothing on the test host. It is measured on Toren (ADR-0017 requirement 9).
* The runtime's memory lies in the program's address space. A broken program can destroy its own
  runtime and then crashes in a confusing way. ADR-0017 accepted that.
* One runtime state per process: calls from several threads have to take turns until the threads
  milestone gives the parts their own locks.
* The launcher copies the program and the runtime into one file at every start, and only the code that was in
  that file can run. For dynamic linking see [ADR-0047](0047-code-made-while-a-program-runs.md).
