# ADR-0066: Linux programs of one command share the file pages that they read

- **Status:** Decided (John, 2026-12-26)
- **Type:** Kernel interface, security policy, performance
- **Supplements:** [ADR-0050](0050-a-copy-of-a-process-shares-its-pages.md), [ADR-0052](0052-the-file-service-owns-shared-file-pages.md),
  [ADR-0061](0061-files-are-loaded-when-a-program-touches-them.md), [ADR-0063](0063-confining-chromiums-processes.md)
- **Date:** 2026-12-25

## Context

A Linux program loads a file that it maps when it touches it, 64 KiB at a time (ADR-0061). Each process gets a copy of its own. Only a copy
of a process (`fork`) shares what its original had loaded. Chromium starts about a dozen processes from one file of 311 MB, and in
QEMU they read 924 MB in such parts in three minutes, of which 221 MB were different. The rest was the same bytes once more,
from the disk and into new memory.

Since ABI 0.58 the kernel can let up to 70 processes have the same page until one of them writes. What is missing is a way
to give such pages to a process that is not a copy.

## Decision

1. **`tfs-server` keeps the parts of files that programs have read, and lends their pages** to whoever asks for the same part again (`TREE_PAGES`).
   The program maps them as its own, to read or as code. After that they are ordinary pages of the program: `mprotect`,
   `munmap` and `fork` work as before.
2. **Only within one opened folder**, which is one `linux` command or one app. Two commands or apps never share a page this way, also when they use
   the same library. See "What this protects against".
3. **Nobody can change a page that another one has.** The kernel never makes a page with several owners writable. Whoever writes gets a copy at that
   moment, `tfs-server` included. That is the rule of ADR-0050, and it does not depend on the program or its runtime being honest.
4. **Only `tfs-server` decides what is in the pages.** A program can ask for a part. It cannot offer one.
5. **The kernel gets three small additions (ABI 0.83):** `mem_map` with bit 4 makes filled pages that can be lent, `mem_create` with a source makes an object of the
   caller's own pages, and `mem_map` with bit 5 takes the pages of such an object as the program's own. Code needs what it needs in
   ADR-0061: the `new-code` capability and the Linux personality.
6. **Mappings that are writable from the start share too, while the program has one thread.** They are mapped to read, and made writable after that, so that
   point 3 holds from the first moment. With several threads another one could write in between and be refused, so there they stay copies. So do all when there
   is no room. Sharing saves time and memory, and no program depends on it.

### How much memory it may take

Pages with several owners must come from the memory of ordinary programs. Otherwise a program could use up the system's own reserve by holding on to
pages that `tfs-server` has let go. So `tfs-server`, which has a fixed budget as a trusted program, gets **a second limit beside it, usable for these pages only**:

| Memory in the computer | At most lent | Refused when ordinary programs have less left than |
|---|---|---|
| 1 GiB | 512 MiB | 64 MiB for the first 128 MiB, then 256 MiB |
| 4 GiB | 2 GiB | 256 MiB for the first 256 MiB, then 1 GiB |
| 16 GiB | 8 GiB | 1 GiB for the first 256 MiB, then 4 GiB |

That is half of the memory, and a quarter that must be left. For the first eighth, or 256 MiB if that is less, a sixteenth is enough. Until 2026-12-31 that first
part was all, so a computer with 32 GiB read the files of a game from the disk again and again (John: programs should use what the computer has). Both are set in the kernel, so a fault in `tfs-server` cannot
pass them. The budget for everything else in `tfs-server` is as before.

- **When it is full,** the part that nobody has asked for the longest goes. If that does not help, others need the memory more, and the oldest go, 64 MiB at a time, until there is enough.
- **When memory runs short,** `tfs-server` finds out by asking for one page every two seconds, as long as it keeps parts. A program that takes more than what must be left before that is not
  refused (2026-12-31): the kernel tells `tfs-server`, and the program's call waits until enough has come back, at most five seconds. Meanwhile there is
  nothing more to lend. It is refused at once when all that is lent would not be enough (`kernel/src/mm/given_back.rs`).
- **What it gives back** are the pages that no program has mapped. Those that are mapped stay with their programs, as their copies did before.
- **Every program pays for the whole page** in its own limit, as after `fork`.
- When the last program of a command lets go of the folder, all of its parts go. Those of an app stay since 2027-01-01, see the end.

### When the file changes

| What happens | `tfs-server` | Programs that have the pages |
|---|---|---|
| Somebody writes to the file or changes its size | Forgets the parts it touches | Keep the old contents, as with copies |
| Another file is put in its place by a rename (how programs are updated) | The new file is another file | Keep the old file |
| The file is removed and nobody has it open | Forgets its parts | Keep them until they unmap them |
| Somebody maps it shared and writable (ADR-0052) | Lends none of what is mapped so, since nobody tells it what is stored there | Keep the old contents |
| Changes are lost because the disk fails | Forgets all parts | Keep what they have |

A program can then have old and new parts of a file that is written over while it runs. ADR-0061 already has that, and Linux promises nothing else.

### Several parts for one question

When Firefox starts for the third time, its main thread touches 1,800 parts of files that are all kept, one question and about 0.4 ms each (2027-01-02). So a program that
maps a part to read or to run gets up to three after it with the same answer (`MORE_PAGES`). Measured up to the window: 978 such faults instead of about 1,800, and 0.40 s for them instead of 0.62 to 0.74. Each question takes longer, so the waiting
for `tfs-server` alone did not get shorter.

- **Only what is kept for the same reader.** Nothing is read from the disk for it, and a part that others have read counts as missing, as before.
- **Not for what the program can write to.** It soon has copies of its own of the pages that it writes to.
- A program has more pages mapped this way than it uses, and they count for its own limit. They take no more memory in the computer, as `tfs-server` has them anyway.

## What this protects against, and what not

**A program that is confined (ADR-0063) gets no new way to files.** The request goes where `TREE_READ` goes. Through its door it needs the right to
read that very file, and a file that is not behind the door gives the same answer whether it exists, is kept or neither. The object that it gets reaches
those 64 KiB and nothing else, and what lies after the end of the file is zeros.

**Time tells, and this is the price.** Two programs with the same page in memory can find out through the processor's cache when the other uses it (Flush+Reload). From
that they may learn, for example, what a cryptography library is doing. Linux accepts it between all programs. Here it is only possible between the programs of one command or
app. Inside Chromium the page's own processes shared pages before, as copies of one process. New is that they also share with the browser, network and
graphics processes. A program can also notice from how fast the answer comes that another in the same command has read a part of a file that both may read.

**A program can make `tfs-server` keep parts** of files that it may read, up to the limit, and so push out those of others. They lose the gain and nothing else.

## Measured

Chromium 159 loads a page from a file. QEMU without hardware support, 4 processors, 4 GiB, the same build with sharing turned off and on:

| | Copies (2 runs) | Shared (2 runs) |
|---|---|---|
| Until the page shows | 70 and 76 s | 49 and 51 s |
| Memory in use with the page open | 50 % | 38 and 39 % |

| In the first 130 s | Copies (2 runs) | Shared (2 runs) |
|---|---|---|
| Read from the disk | 958 and 960 MB | 328 MB |
| `tfs-server` at work | 67 and 73 s | 23 s |

About 13,900 parts were lent and 3,400 of them read. None was refused. **Not measured on real hardware,** where the disk and the processor have other proportions.

## Alternatives considered

- **Keep the parts inside `tfs-server`'s present budget, and copy them.** No change in the kernel. Played back with the requests of the same start, 32 MB would have
  answered 27 % of them, 64 MB 39 %, 128 MB 69 % and 192 MB 76 %. The budget has no such room, and the memory in each program would not get less.
- **Share between all commands and apps.** Saves more when several apps use the same libraries, and opens the attack above between them. It can be added later. Taking it
  back is harder.
- **Memory objects as they are** (`mem_map_object`). Their pages cannot be code or be changed with `mem_protect`, they do not follow `fork`, and a process can have 1024 of them.
  Chromium's largest process maps about 2,900 parts.
- **The kernel knows files** and asks a service for pages. A thread would wait in the kernel for a program. Rejected in ADR-0052 and ADR-0061 too.
- **The first program that reads a part shares it.** Nobody else could trust what is in it.
- **The kernel tells `tfs-server` when memory runs short,** instead of the question every two seconds. Better, and other programs could use it too. It is a decision of its own.

## Consequences

- A program that runs alone gains nothing the first time it reads a part.
- `free` memory looks smaller after a command has read much, until the command ends or others need the memory.
- A page with 70 owners is copied for the 71st.
- The process's lock is still held while a part is fetched, so its other threads can have to wait. In QEMU that queue is now the largest part of what
  Chromium's main thread waits for.

## What programs read is kept too (2026-12-29)

Wine does not map all of its files. It reads many of its libraries with `read`, in each of its processes, and starts a dozen of them for one
Windows program. Each read went to the disk. So `tfs-server` now answers `TREE_READ` from the same parts, and keeps them when they are read.

- **The bytes are copied to the program.** Nobody gets pages by reading, and what a program may read is decided as before.
- **The same limits** as above: only within one opened folder, the same memory, the same order in which parts go.
- **When a part is kept:** if a program reads from its beginning, or comes back to it. A few bytes in the middle of a large file are read alone, as before. So are
  files that have less than 4 KiB in the part.
- **What was written** is forgotten at once. A part that was written to lately is not kept again by a read, or a program that writes and reads small pieces in turn
  would read 64 KiB each time.

**Measured** by starting an installed Notepad++ after a restart. QEMU without KVM, 4 processors, 4 GiB, one run each. The slow disk is limited to 60 requests each second, about
what a hard disk does when it has to move for each of them:

| | Before | After |
|---|---|---|
| Read from the disk | 446 MB in 48,300 requests | 133 MB in 10,100 requests |
| Until its window shows | 208 s | 135 s |
| The same with the slow disk | 905 s | 281 s |

With the slow disk most of Wine's services gave up waiting before the change (`service "Winedevice1" failed to start` and so on). After it one did.
**Not measured on real hardware.**

## What an app read stays when it ends (2027-01-01)

Firefox read about 450 MB from the disk until its window showed, and as much again at the fourth start in a row, since all parts went when it ended. On a ThinkPad (Core i5-3230M, KVM)
its window took 10 to 12 s each time. On Linux Mint, on the same computer and not in a virtual machine, it took 1.4 s.

So **what an app read stays in memory** until others need that memory, and the app gets it from there the next time it starts.

- **Still only its own.** Whoever starts an app tells `tfs-server` which folder is the app's own (`TREE_FOR_APP`). No two apps share one, and what counts is its object number, which nothing else ever gets, also when
  the app is removed and another one comes with the same name. Only the desktop's worker and the shell can say it, never the app. What one app read never makes an answer faster for another, also not in a runtime that both use, so nobody finds out what others have read.
- **What an app can learn** is what it read itself the last time. It could have written that down.
- **Every request is checked as before.** That a part is in memory gives nobody the right to read it. A part goes when its file changes or is removed, and all of them when the disk is locked.
- **A change that is refused drops nothing.** Until now every failed request made `tfs-server` drop all that it kept, also one that changed nothing. Whoever starts an app makes its folder, which is there since the
  first time, so each start began by emptying the memory. Now that happens only when part of a change may have to be taken back (`Fs::is_changed`).
- **The limits are those above,** and a program that needs memory gets it: then the parts that nobody asked for the longest go first. So less memory looks free after an app has ended.
- A `linux` command and the user's home as a folder are as before: what they read goes with them.

**Turned down:** sharing the parts of a runtime between apps. It would save one more reading for each app, and tell each what the others use.

Measured on the same ThinkPad (KVM, two cores with four threads), four starts in a row after a restart. MB is what was read from the disk until the window showed:

| Start | Window before | Window after | Page before | Page after | MB before | MB after |
|---|---|---|---|---|---|---|
| 1 | 14.0 s | 13.4 s | 17.9 s | 19.6 s | 457 | 449 |
| 2 | 10.3 s | 6.6 s | 14.9 s | 12.6 s | 448 | 85 |
| 3 | 11.5 s | 5.7 s | 17.3 s | 8.0 s | 439 | 29 |
| 4 | 11.6 s | 5.7 s | 17.5 s | 7.8 s | 431 | 27 |

The first start after a restart is as slow as before. What is left of the others is not the disk.
