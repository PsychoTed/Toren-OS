# ADR-0075: What the two threads of a core may do at the same time

- **Status:** Decided that it can be chosen (John, 2026-12-29). The default is a proposal until its cost is measured on our computers
- **Type:** Security boundary, performance
- **Supplements:** [ADR-0044](0044-virtual-machine-capability.md) section 6
- **Date:** 2026-12-29
- **Built:** `one` and `shared`. `apart` is written and comes next; until then it does as `shared`
- **Issue:** DOS-267, [#858](https://github.com/PsychoTed/Toren-OS/issues/858)

## Context

Most x86 processors run two threads on each core (SMT; Intel calls it Hyper-Threading). The two share the core's caches, buffers and
branch predictors, so a program can learn something about whatever runs beside it. Toren clears buffers and predictors
when a CPU changes program. That does not help between two programs that run at the same time.

How bad it is depends on the processor:

- **It leaks.** On Intel processors with L1TF, MDS, TAA or MMIO Stale Data the other thread can read data itself, also the kernel's. Linux's
  documentation says of MDS that only turning SMT off protects fully [1], and that core scheduling (B below) does not protect the kernel's data [2].
- **It can be watched.** On all others the other thread sees how long things take, and can sometimes steer the branch predictor. That takes
  more work and gives less.

A browser runs foreign code all the time, so [ROADMAP.md](../ROADMAP.md) requires an answer before one is recommended.

## Decision

Three ways, chosen by the user, because the cost in speed is large and different for each computer:

| `threads=` | What it does | Protects |
|---|---|---|
| `one` | One thread of each core works, and the others rest from the start | Fully, on every processor |
| `apart` | Both work, but only on the same program at the same time | Programs from each other. **Not** the kernel, which runs beside a program |
| `shared` | Both work, on anything | Nothing. The fastest |

**Without a choice** the processor decides: `one` if it leaks, otherwise `apart`. Linux leaves both threads on by default and says so in
its log. Toren is stricter until the cost is known.

The choice is `threads = "..."` in `toren/boot.conf`, or `threads=...` on the boot line, which wins. An unknown value counts as no
choice. It applies from the next start: the CPUs start before anything else could ask. Whoever can write the file can choose
less protection, as they can choose another boot entry.

### Which threads share a core

CPUID says how many bits of a CPU's hardware number are the thread: leaf `0x1f` or `0x0b`, on AMD `0x8000001e`, and on old Intel
processors leaf 4. Where it says nothing, `security` says that it is unknown, and all work.

The first thread of every core gets the lowest numbers. Whoever looks for an idle CPU from 0 finds a core of its own first.

### How a thread rests

It leaves the boot loader's memory for tables and a stack of ours, turns interrupts off and halts, for ever. It has no number and is
in no program's page tables. A core beyond the 16 that Toren uses is parked in the boot loader's memory instead, which can then not be reused.

### How programs are kept apart

- **A group is a process.** Two programs never share a core, also when the same user started them. Kernel threads and idle ones go with
  any group.
- **A thread that runs a virtual machine is alone,** also from its own program's threads. So **guests are covered:** on processors that leak by `one`,
  on the others by `apart`. With `shared` they are not.
- **One rule, under the scheduler's lock:** the threads that are current on the CPUs of a core are of one group, apart from kernel threads. A CPU that finds
  nothing of the group idles, and that is the cost.
- **Nobody waits for ever.** A group that has had the core for 8 ms gives way when the turn comes to a thread of another one. That CPU asks for the core, the
  others leave it, and then it goes on. Urgent threads ([ADR-0071](0071-graphics-sound-and-other-devices.md)) ask at once.
- **The branch predictors** can be shared by the core's CPUs. When the group changes, each of them gets the barrier (IBPB) before its next program.

## What it costs

Only a real computer can say, since QEMU's CPUs share no cores. The self-test kernel measures all three in one boot (comes with `apart`): one program with many threads, many programs, and messages between two.

| Computer | One program: `one` / `apart` | Many programs: `one` / `apart` | Date |
|---|---|---|---|
| None yet | | | |

`shared` is 100 %. What can be said before measuring: one program with many threads should lose next to nothing with `apart`, and many programs that
compute can not do better with `apart` than with `one`, since each is alone on its core.

## Not covered

- With `apart` and `shared`, a program beside the **kernel**: system calls and interrupts that the core's other thread handles. On
  processors that leak it can read what the kernel handles there. That is why they get `one`.
- What a program can see of other **cores**, through the caches that all share, and through the memory.
- **AMD family 15h**, where two cores share a front end (CMT). They count as two cores.
- **ARM.** No core of the computers that Toren runs on there has several threads.

## Alternatives

- **Always one thread per core:** simplest and safest, but takes speed also where nothing leaks. It is one choice away.
- **As Linux: both, and a line in the log.** Rejected as the default: few read it.
- **Core scheduling with the kernel included** (every system call stops the other thread): costs an interrupt between CPUs at nearly every
  entry. Linux has never had it in its main version.
- **Groups for each user or each app instead of for each process:** Toren's own services are processes that trust each other little. A Linux
  program's processes could share a group later, if measuring shows that it matters.

## Sources

1. [Linux: MDS](https://www.kernel.org/doc/html/latest/admin-guide/hw-vuln/mds.html)
2. [Linux: Core Scheduling](https://www.kernel.org/doc/html/latest/admin-guide/hw-vuln/core-scheduling.html)
