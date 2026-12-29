# ADR-0054: Files that are only memory belong to the service of the programs

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Supplements:** [ADR-0051](0051-a-service-for-what-linux-programs-share.md), [ADR-0052](0052-the-file-service-owns-shared-file-pages.md)
- **Date:** 2026-12-23

## Context

A graphical Linux program draws into memory that it shares with the window server. It makes that memory with `memfd_create`: a file without
a name, which it makes as long as the picture, maps, and passes on through a socket. `weston-simple-shm`, one of the smallest such
programs, needs nothing else that the library did not have. Shared memory without a file (`mmap` with `MAP_SHARED` and
`MAP_ANONYMOUS`) is the same without the descriptor.

Somebody has to own the memory. It has to stay when the program that made it ends and another one still has it. A window on a 4K screen
has 33 MB for each picture, and most programs have two or three.

## Decision

1. **The service of the `linux` command has these files** (ADR-0051), beside the pipes. Bit 63 of a file's number says that it is one of
   them, so each program knows without asking whether to go to that service or to the file service.
2. **They count in that service's memory.** A program that takes too much gets `ENOMEM`, as do the others that the same command started.
   Nobody else notices anything, and all of it is gone when the command ends.
   *Added:* a file is one or more pieces of memory, and each costs the service two of its capabilities. It has a limited number of
   those, and needs some of them to receive requests at all (DOS-275). So it refuses new pieces while there is still room for itself
   and for new processes. The pieces count for the process that made the file, and nobody gets more than three times what is
   left for the others: a program that takes all it can gets three quarters, the next one three quarters of the rest.
3. **They are never on the disk.** What a program shows in a window is nobody else's business, and writing it would wear the disk.
4. **A file is made of pieces**, memory objects of 64 KiB to 32 MiB, each as long as what the program maps or writes. A picture is one piece.
   What a file grows by is a new one, so programs keep the pages that they have. A process can map 1024 objects (128 before
   ABI 0.71), which parts of 64 KiB as in ADR-0052 would use up with 64 MiB.
5. **Seals are kept and checked by the service**, so that a program can rely on what another one has sealed. When a file is sealed
   against writing, the service takes back the capabilities for writing that it has given out, and nothing else.
6. **Whoever maps a file has to hold it.** The service checks that for each request, by the badge.
7. *Added 2026-12-26:* **`/run` and `/dev/shm` are folders of the same service**, as they are memory on Linux (`tmpfs`). Their files are the
   same files, only with names, so everything above holds for them too. `shm_open` and `sem_open` of the C library work with them, and
   what programs put in `/run` never reaches the disk. The programs of one `linux` command or one installed app share them, and
   nobody else sees them, unlike on Linux, where all of the computer's programs do. They are gone when the command ends. There can be 4096
   names in all of them together (`ENOSPC`). `/tmp` stays on the disk, since programs keep large files there.
8. *Added 2026-12-27:* **`/tmp/.wine-<user>` is one of these folders too.** Wine makes a file there for all memory that its processes share,
   also for the pictures of their windows, and has no setting for another place. On the disk it would wear it, and only 6 MiB of it
   could be mapped (ADR-0052). A program makes the folder as usual, on the disk. Only the way into it leads to memory.

## Alternatives considered

- **Files without a name in TFS.** The least work, but the pictures would be written to the disk, and all shared pages together are limited to 6 MiB.
- **Files in memory in `tfs-server`.** Every operation on files would work unchanged. But the pictures of one program could then use up
  the memory that everybody's files need, or they would need a limit that is too small for large windows.
- **The program that makes the file owns the memory.** Then it counts where it is used. But it would be gone, or need a new owner, when that
  program ends before the others, and each of them would have to ask it.

- **`/run` and `/dev/shm` on the disk, emptied at each start.** No new code for folders. But then memory that programs share would be written to
  the disk, and could only be mapped as long as the file service has room for it (ADR-0052).

## Consequences

- What will show the windows of Linux programs gets the pictures from the same service, without copying them on the way.
- Two pictures for a window on a whole 4K screen fit in what a process can have (64 MiB plus one screen), three do not. If that turns out
  to matter, the limit for the service has to be raised.
- Reading and writing such a file with `read` and `write` goes through messages of 4 KiB. That is slow, and rare.
