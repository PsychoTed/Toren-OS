# ADR-0061: Files that a Linux program maps are loaded when it touches them

- **Status:** Decided (John, 2026-12-24)
- **Type:** Kernel interface, security policy, performance
- **Supplements:** [ADR-0039](0039-shared-memory-model-and-swap.md), [ADR-0052](0052-the-file-service-owns-shared-file-pages.md)
- **Changes:** [ADR-0047](0047-code-made-while-a-program-runs.md), points 1 and 6
- **Date:** 2026-12-24

## Context

A Linux program is started by mapping its file and its libraries, and most of what is mapped is never used. Linux reads a page
when the program touches it. Toren read all of it at once, separately for each process. For small programs that hardly
matters. Chromium's program file is 311 MB, and it starts five or six processes from it.

Loading later needs something that the kernel does not have. A page must appear with its contents already there, because other
threads of the program are running: with `mem_map` and then a copy, they could see a page of zeros. For code there is a second
problem: an empty page has to be mapped writable, filled, and turned into code, and another thread must not run it in between.

## Decision

1. **`mem_map` can make pages that are already filled** (bit 3, ABI 0.75). The kernel copies the caller's bytes to new pages
   that nobody else can see, and then maps them with the access that they are to have. The bytes are read once. If they cannot be
   read, also because another thread takes them away meanwhile, nothing is mapped. One call makes at most 1 MiB, so the address space is not locked for long.
2. **Such pages can be code from the start.** This changes ADR-0047, which had `mem_protect` as the only way to new code (point 1) and
   no executable `mem_map` at all (point 6). The conditions are the same as there: the `new-code` capability, named in the call, and
   a process with the Linux personality. Writable and executable together is still refused, with `WX_VIOLATION`.
3. **The Linux library remembers what is not loaded** and loads it when the processor reports a fault there: 64 KiB, at
   multiples of 64 KiB in the file. The kernel knows nothing of files. It reports the fault to the runtime as any other
   ([ADR-0049](0049-faults-and-interruptions-to-the-linux-runtime.md)).
4. **Only private mappings of more than 256 KiB.** Shorter ones are loaded at once, because a few faults cost more than that.
   Shared mappings stay as in ADR-0052.
5. **A page that cannot be loaded gives `SIGBUS`,** as on Linux: the file is shorter now, or the disk cannot be read. If there is no memory left, the
   program is ended with `SIGKILL`.
6. *Added 2026-12-27:* **What other programs change in their memory is not copied.** If a program can write to that part of the file through a shared
   mapping (ADR-0052, ADR-0054), a private mapping gets the same pages, to read. The program sees the changes until it writes to a page. Then the library
   gives it a copy of that page. POSIX leaves this open, Linux does it, and Wine relies on it: its server writes what its clients read so.
   A file in memory is mapped whole, since the kernel allows 64 mappings of one memory object.

## What this protects against, and what not

Nobody gets a right that they did not have. Whoever may call `mem_map` with code could already write the same bytes to a page
and turn it into code with `mem_protect`, with the same capability. The new way is stricter in one respect: the page was never
writable in the program, on any CPU.

## Measured

Chromium 159 loads a page from a web server on the same computer. QEMU without hardware support, 4 processors, 4 GiB, the same build with loading later turned off
and on, one run each:

| | At once | When touched |
|---|---|---|
| Until the first request | 190 s | 92 s |
| Read from the disk | 1.99 GB | 0.88 GB |
| Memory in use with the page open | 1.7 GiB | 0.85 GiB |

The small programs of `linux linux-speed` take the same time as before, within what differs between runs. Not measured on real hardware yet.

## Alternatives considered

- **Share the pages between processes** (a page cache). It would save most of the 0.85 GiB too, and is the next step for programs like this. It needs
  memory objects that can be code, in processes that do not trust each other, which is a larger decision. Loading
  later is needed for it anyway. Decided in [ADR-0066](0066-linux-programs-share-the-file-pages-that-they-read.md).
- **`mem_map` and `mem_protect` as before, with all other threads stopped** for each part. No change in the kernel, but every fault would
  interrupt the whole program twice.
- **The kernel asks a service for the page itself**, as in other microkernels. Then a thread waits in the kernel for a program,
  and each page is a message. The library has the program's map already, and a way to hear of faults.

## Consequences

- A file that is mapped and then changed: what the program has not touched yet can have the new contents. Linux leaves this
  open, and does the same.
- Writing over the file of a program that runs can break the program. Linux refuses it for the program file (`ETXTBSY`), and not for
  libraries. Toren refuses neither. Programs that install others write a new file and rename it, which is safe.
- A slow disk is felt while a program runs, and not only when it starts.
- How often a program touches something new decides the gain: a program that uses all of its file starts a little slower.
