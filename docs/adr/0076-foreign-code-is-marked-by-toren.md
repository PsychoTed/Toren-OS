# ADR-0076: Toren decides which programs are foreign, and protects the kernel from them

- **Status:** Decided (John, 2026-12-29)
- **Type:** Security boundary, performance
- **Supplements:** [ADR-0075](0075-the-threads-of-a-core.md)
- **Date:** 2026-12-29
- **Issue:** DOS-303, [#1119](https://github.com/PsychoTed/Toren-OS/issues/1119)
- **Since then:** `VERW` clears on Zen 3 to Zen 5 too (DOS-304, [ARCHITECTURE.md](../ARCHITECTURE.md#x86-64-speculation-barriers)). What is said below about TSA is from before that. The Ryzen 7 3700X (Zen 2) turned out to have no IBRS, so the barrier (IBPB) is used at each way in instead (DOS-315, [#1178](https://github.com/PsychoTed/Toren-OS/issues/1178)), and since DOS-324 ([#1198](https://github.com/PsychoTed/Toren-OS/issues/1198)) on all of Zen 1 and Zen 2, which closes Retbleed there.

## Context

Two things are missing.

**The kernel is open to Spectre v2.** A program can teach the processor where the kernel's indirect jumps go. The kernel then runs the wrong
code for a moment, and leaves traces of memory that the program may not read. The barrier between programs (IBPB) does not help, since program and
kernel share the CPU without a change of program.

**A program chooses its own protection.** ADR-0075 gives a core of its own to a program that has locked itself in with `give_up_syscalls`. Chromium does.
Firefox does not on Toren: without `seccomp` it runs web pages with no sandbox at all (DOS-306, [#1144](https://github.com/PsychoTed/Toren-OS/issues/1144)). And a program that wants to
attack others has no reason to ask. John put it so: if programs can open and close the door as they like, nobody can trust it.

## Decision

### Toren marks what is foreign

**Every Linux program and every Windows program is foreign,** since Windows programs run through Wine. Whoever starts a program says whether it is a Linux program, before
its first instruction, and the kernel never changes that. No call removes the mark, and copies inherit it. So the program has no say. Virtual machines are foreign too.

Toren's own programs are not. They come with the system and are built from this repository.

What follows from the mark, when nothing else is chosen (`branches=guard`), is that the kernel is protected against Spectre v2 from it.

### Cores are shared as before

ADR-0075 still decides who gets a core for itself: virtual machines, and programs that have locked themselves in. That a program chooses this is no hole towards the kernel,
which is protected from it either way. But two ordinary foreign programs on the same core can spy on each other. Closing that too was built and measured, see "Alternatives".

### The kernel against Spectre v2

What is used depends on the processor:

| Processor | What Toren does | Cost |
|---|---|---|
| Intel with enhanced IBRS, AMD with automatic IBRS | Turned on once, at start. Covers all programs | Hardly any |
| Older Intel, and AMD with IBRS alone | IBRS on at each way into the kernel, and off again on the way out | Every system call and interrupt |
| Neither | Nothing. `security` says so | |

In the second row the cost is large, so there is a choice, `branches=` on the boot line or in `toren/boot.conf`, and `protection_set` while the computer runs:

| `branches=` | Protects the kernel from | Level in Settings |
|---|---|---|
| `all` | All programs | Locked |
| `guard` | Foreign programs and virtual machines | Recommended |
| `off` | Nobody | Fast |

`guard` needs the barrier between programs: without it, what a foreign program taught the CPU is still there when one of Toren's own calls the kernel. So while the barrier is off, or
the processor has none, `guard` means all programs.

With `guard` the program also runs with STIBP, if the processor has it, so that the core's other thread cannot steer its jumps.

Retpoline, which compilers use instead on older processors, needs an unstable option in Rust and `core` built anew, so it is not used.

### Only processors with the hole pay

Each protection looks at what the processor says about itself, not at its name. So a processor whose maker has closed the hole does not pay for it. Which generations say what is
from the makers' documents, and only the ThinkPad (Ivy Bridge) has been measured here:

| Protection | Older Intel, to about 2018 (NUC, ThinkPad) | Newer Intel, with enhanced IBRS | AMD Zen 1 to Zen 3 | AMD Zen 4 and later |
|---|---|---|---|---|
| The kernel against Spectre v2 | At each entry, for foreign programs. Costs much | One bit at start | At each entry, for foreign programs. Cost not measured | One bit at start |
| Page table isolation (Meltdown) | On | Off, not needed | Off, not needed | Off, not needed |
| Clearing buffers (`VERW`) | On | Only where the processor says that it needs it | Never. Zen 3 would need it (TSA, DOS-304) | Never. Zen 4 would need it (TSA) |
| Barrier between programs (IBPB) | On | On | On | On |
| A core for web pages and virtual machines | On | On | On | On |

The last two are on everywhere, because no processor keeps two programs' branches apart when they take turns, and any two threads of a core share its caches. Linux uses the barrier only
for programs that ask for it or that use `seccomp`.

## What it costs

Measured on 2026-12-29 in a virtual machine (KVM) on a ThinkPad with a Core i5-3230M from 2013, with two cores of two threads. It needs IBRS at each entry. An empty system call
goes from about 1600 to about 3240 cycles, and a message there and back on one CPU from about 22 to about 34 µs. Real programs, mean of two runs in seconds:

| | Fast (`shared`, `off`), with the barrier | `guard`, `off` (before this) | `guard`, `guard` | The same, and a core for every foreign program |
|---|---|---|---|---|
| Four compilers at once | 10.4 | 10.3 | 10.7 | 12.7 |
| Chrome with one page, from start to end | 3.9 | 4.1 | 4.7 | 5.5 (5.1 and 5.9) |
| Two Chrome at once, one page each | 4.7 | 5.3 | 6.4 | 6.7 |
| Wine's command prompt with a batch file, four times | 13.4 | 13.3 | 16.4 (with `shared`) | 16.1 |

The last row starts many small programs that send each other messages, which is the worst for this. One compiler alone differed more between two runs than between the ways. Processors with enhanced or automatic IBRS have not been measured.

## Not covered

- **Toren's own programs** in Recommended: the kernel is not protected from them. Only Locked covers them. One that has been taken over, for example by a file made
  for it, can attack.
- **Foreign programs from each other** on the same core, when they have not locked themselves in (ADR-0075). That includes Firefox, whose web pages run without a sandbox until DOS-306 is done.
- **The kernel beside a program,** with all but `threads=one` (ADR-0075).
- **AMD Zen 1 and Zen 2** can also be made to mispredict returns (Retbleed). IBRS does not stop that there. Until DOS-324 nothing was done about it where the processor has IBRS.
- **Interrupts that cannot be masked** (NMI) that arrive in the first instructions of an entry, before IBRS is on.
- **TSA on AMD from Zen 3 on** (DOS-304).
- No attack has been run against any of it. The tests see that IBRS is on when it should be.

## Alternatives

- **The program asks** (ADR-0075 until now): the attacker decides.
- **A list of browsers:** other programs run foreign code as well, and are foreign code.
- **All programs, Toren's own too:** the kernel would be safe from those that have been taken over as well. It costs every message between Toren's own services, and there are many for each window that is drawn. It is one choice away.
- **A core of its own for every foreign program,** together with the copies that it makes of itself: keeps them from each other too. It cost 19 % more time for four compilers and about 4 % for two
  Chrome. On processors that leak between the threads (L1TF, MDS, TAA, MMIO Stale Data) a program could still read what the kernel handles beside it, also for other programs, so
  only `threads=one` closes it there. `threads=apart` gives it, and more, to who wants it. Each process alone, also from its copies, cost more still.

## Sources

1. [Linux: Spectre side channels](https://www.kernel.org/doc/html/latest/admin-guide/hw-vuln/spectre.html)
2. [Intel: Indirect Branch Restricted Speculation](https://www.intel.com/content/www/us/en/developer/articles/technical/software-security-guidance/technical-documentation/indirect-branch-restricted-speculation.html)
3. AMD: Software techniques for managing speculation (document 111006)
