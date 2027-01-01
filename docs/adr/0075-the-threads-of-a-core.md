# ADR-0075: What the two threads of a core may do at the same time

- **Status:** Decided (John, 2026-12-29): three levels for the user, with `guard` as the one that nothing chosen means. **Amended (John, 2027-01-01):** with at most two cores `guard` covers virtual machines only, see [the amendment](#amendment-2027-01-01-too-few-cores-for-web-pages)
- **Type:** Security boundary, performance
- **Supplements:** [ADR-0044](0044-virtual-machine-capability.md) section 6
- **Date:** 2026-12-29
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

Four ways, strongest first, chosen by the user, because the cost in speed is large and different for each computer:

| `threads=` | What it does | Protects |
|---|---|---|
| `one` | One thread of each core works, and the others rest | Programs and the kernel from each other, on every processor |
| `apart` | Both work, but only on the same program at the same time | Programs from each other. **Not** the kernel, which runs beside a program |
| `guard` | Both work. What runs foreign code has a core for itself (web pages only with more than two cores, see the amendment), and all other programs share freely | All others from a web page or a virtual machine, and those from each other. **Not** the kernel, and not ordinary programs from each other |
| `shared` | Both work, on anything | Nothing. The fastest |

**Without a choice it is `guard`,** on every processor, also one that leaks. The first proposal was `one` where it leaks and `apart` elsewhere. John turned that
down when it was measured: no other system takes such a loss without being asked. Linux lets both threads work and keeps nothing apart unless a program asks for it [2]. Windows
lets both work too, and keeps virtual machines apart [3]. `guard` protects more than either does without being asked.

In Settings there are three levels: Locked has `one`, Recommended has `guard` and Fast has `shared`. `apart` can be chosen by itself.

The choice is `threads = "..."` in `toren/boot.conf`, or `threads=...` on the boot line, which wins. An unknown value counts as no
choice. Whoever can write the file can choose less protection, as they can choose another boot entry. The scheduler can change it while programs run
(`sched::set_sharing`); a call for that, for Settings alone, comes in a PR of its own.

### What runs foreign code

A program that has **locked itself in**: it has given up system calls for good (`give_up_syscalls`, [ADR-0063](0063-confining-chromiums-processes.md)). A copy of it has too. Chromium's
processes do so before they run a web page, and each is a process of its own, so two web pages in different processes are also kept apart. No list of
programs is needed, and a program cannot gain anything by it but a core for itself, in its turn.

What this misses: a browser that does not lock in its processes, or whose own sandbox does not start on Toren; the parts of Chromium that it does not lock in, such as its graphics process; and any
other program that runs foreign code without locking itself in.

### Which threads share a core

CPUID says how many bits of a CPU's hardware number are the thread: leaf `0x1f` or `0x0b`, on AMD `0x8000001e`, and on old Intel
processors leaf 4. Where it says nothing, `security` says that it is unknown, and all work.

The first thread of every core gets the lowest numbers. Whoever looks for an idle CPU from 0 finds a core of its own first.

### How a thread rests

It is started like all others, and the scheduler gives it nothing but what is pinned to it, which is no program. It still answers interrupts and messages from other
CPUs, so a little of the kernel does run there beside a program. Turning it off for good would take that away too, but then the choice could not be
changed without a restart.

### Who changes it while the computer runs

`protection_set` (call 65) changes the choice, and the barrier between programs, at once. It needs a capability `protection` that the kernel gives to `settings-server` and
nobody else, and that cannot be passed on. The kernel does not know the user's password: `settings-server` has to ask for it before it lowers the protection. Whoever takes over
that service can lower the protection, as it could already do for the next start through `toren/boot.conf`.

### How programs are kept apart

- **A group is a process.** Kernel threads and idle ones go with any group. With `guard` all processes that have not locked themselves in are one group.
- **A thread that runs a virtual machine is alone,** also from its own program's threads. So **guests are covered** by all but `shared`.
- **One rule, under the scheduler's lock:** the threads that are current on the CPUs of a core are of one group, apart from kernel threads. A CPU that finds
  nothing of the group idles, and that is the cost.
- **Nobody waits for ever.** A group that has had the core for 8 ms gives way when the turn comes to a thread of another one. That CPU asks for the core, the
  others leave it, and then it goes on. Urgent threads ([ADR-0071](0071-graphics-sound-and-other-devices.md)) ask at once.
- **The branch predictors** can be shared by the core's CPUs. When the group changes, each of them gets the barrier (IBPB) before its next program, unless the user has turned it off.

## What it costs

Only a real computer can say, since QEMU's CPUs share no cores. The self-test kernel measures `one`, `apart` and `shared` in one boot (`test=core_threads_speed`, its own
entry on the hardware test image, [HWTEST.md](../HWTEST.md)): one program with many threads, many programs, and messages between two.

| Computer | One program: `one` / `apart` | Many programs: `one` / `apart` | Date |
|---|---|---|---|
| Ryzen 7 3700X, 8 cores, only `chain` | 54 % / 100 % | 52 % / 52 % | 2026-12-29 |
| Core i5-7200U, 2 cores, only `chain` | 50 % / 100 % | 50 % / 50 % | 2026-12-29 |

The kinds of work: `chain`, where each step waits for the last, is the most that a second thread can ever add, so it shows the largest loss that there can be. `lanes` and
`sort` are nearer to real programs. Nothing is lost while no more threads work than there are cores.

`shared` is 100 %. `guard` costs ordinary programs nothing. A web page or a virtual machine pays as with `apart`, and so does what would have run beside it.

## Not covered

- With all but `one`, a program beside the **kernel**: system calls and interrupts that the core's other thread handles. On
  processors that leak (L1TF, MDS, TAA, MMIO Stale Data) a program, also a web page, can read what the kernel handles there. `security` says so on such a processor. Linux and Windows have the same
  hole unless the user turns the second threads off.
- With `guard`, **ordinary programs from each other**.
- What a program can see of other **cores**, through the caches that all share, and through the memory.
- **AMD family 15h**, where two cores share a front end (CMT). They count as two cores.
- **ARM.** No core of the computers that Toren runs on there has several threads.

## Alternatives

- **One thread per core on processors that leak, without being asked:** the only full protection there, and half the speed in the worst case. Rejected as the default, and one choice away.
- **All programs apart without being asked:** protects Toren's own services from each other too, and costs as much when many programs compute. Rejected as the default.
- **As Linux: nothing apart unless a program asks.** No program that we know asks.
- **A list of browsers,** or a mark from whoever starts them: must be kept up to date, and would keep a whole browser apart, also the parts that run no foreign code.
- **Core scheduling with the kernel included** (every system call stops the other thread): costs an interrupt between CPUs at nearly every
  entry. Linux has never had it in its main version.

## Amendment 2027-01-01: too few cores for web pages

**With `guard` and at most two cores, a program that has locked itself in shares cores like all other programs.** Virtual machines still have a core for themselves, and with
more than two cores nothing changes. The kernel counts cores, not CPUs, once at the start. `apart` and `one` are as before, and the user can choose either on any computer.
John decided this on measured numbers, from a choice between today's rule, the whole browser as one group, and this.

The reason is video. The ThinkPad (Core i5-3230M, two cores with two threads each, Toren in KVM) played a film of 1710 pictures in Firefox, as YouTube sends it, without a graphics card. Dropped pictures, in each run:

| | 1440p | 720p |
|---|---|---|
| `guard` as it was | 1094, 1059, and a picture that stands still for over 30 s | 139, 112 |
| The browser and its services as one group | 508 to 828, and one that stands still for 11 to 24 s | 93 to 105 |
| `shared` | 133, 167 | 89, 45 |
| This rule | 160, 189 | 74 |
| Linux Mint on the same computer, not in a virtual machine | 0 | 0 |

A page's process and the decoder are two locked-in groups, and all else is a third, on two cores. Most of a page's Linux calls are questions to Toren's own services, which are in the third. So the page's core
changes hands thousands of times a second, and a CPU was idle 16 to 21 % of the time though a thread was ready.

**What is given up:** on a computer with at most two cores a web page can watch what runs on the same core at the same time. On a processor that leaks (L1TF, MDS, TAA, MMIO Stale Data) it may
read data from it, as it could from the kernel already. Both threads work that way in Linux and Windows unless the user turns one off. The page is still locked in, and the barrier between programs is unchanged. `security` and Settings say it.

**Turned down after measurement:** handing the core over at once to a thread that needs little time (1700 dropped), and keeping only programs that make new code apart, which exempts the decoder (1359 dropped).

**The lasting way** is a page that asks other programs fewer questions. Then its core need not change hands, and the rule can be measured again with two cores.

## Sources

1. [Linux: MDS](https://www.kernel.org/doc/html/latest/admin-guide/hw-vuln/mds.html)
2. [Linux: Core Scheduling](https://www.kernel.org/doc/html/latest/admin-guide/hw-vuln/core-scheduling.html)
3. [Microsoft: guidance against L1TF and MDS](https://support.microsoft.com/en-us/help/4457951)
