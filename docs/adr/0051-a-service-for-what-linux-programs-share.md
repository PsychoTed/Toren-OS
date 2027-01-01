# ADR-0051: One service per `linux` command keeps what the programs share

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md) (requirements 8 and 10), [ADR-0042](0042-linux-personality-library-and-process.md), [ADR-0050](0050-a-copy-of-a-process-shares-its-pages.md)
- **Date:** 2026-12-23

## Context

Each Linux program answers its own system calls, with the library in its own process. After `fork` two processes share things that
neither can keep alone: the position in an open file, pipes, file locks, who is whose parent, signals to each other, and how
a program ended. ADR-0017 says that a service keeps such things, that it only runs when it is needed, and that a program can do
no more with it than without.

## Decision

1. **The command `linux` starts one service, for the programs of that command only.** Other `linux` commands have
   their own, so they do not see each other's programs. They do share the files in `/linux`.
2. **The service is the same program as the runtime** (`user/linux-runtime`), started as an ordinary Toren process. Both sides of the
   messages come from the same source and the same library (`linux/src/shared`), so they cannot be of different versions.
3. **The badge on a program's capability says which process asks** (ADR-0037). The service makes the badge, and checks for each request that
   the process has what it names. A process can ask for no other program, and use nothing that it did not open or inherit.
   A request that the runtime never makes ends that process.
4. **The service keeps a list of what each process holds.** However a process ends, the kernel tells the service, and all of it goes back: the reader
   of a pipe sees its end, locks open, the parent hears of it.
5. **What the files contain does not go through the service.** Each process has the same capability for the folder `/linux` and asks the file
   service itself.
6. **What only one process has stays there.** The position of an open file moves to the service when another process gets the
   file. A program that never starts another one reads, writes and starts threads without any message to the
   service.
   A read or write of more than 64 KiB at a position that is there moves it for the whole call first, so that it is one piece for
   the others, as on Linux, and goes back if it transferred less. If another program has gone on from there meanwhile, it does
   not, and a write that had no room leaves a gap (DOS-358).
7. **The service never waits for a program.** A call that has to wait ends with "not yet". The process then sleeps on a
   notification that the service raises at the next change. The question and the going to sleep are one request, so no change is missed.
8. **Lifetime.** The shell keeps the service's process and the first program's, and the service keeps the others. When
   the first program ends, or the user presses Ctrl+C, the shell ends the service, and the kernel then ends all that
   it kept. So nothing goes on that the user cannot see.

## Alternatives considered

- **One service for all Linux programs of a user.** Programs from two terminals could talk to each other, as on Linux. But one
  that misbehaves would then disturb all of them, and there would have to be a rule for when it ends. Later, when Linux programs get
  windows of their own and must find each other, one service per user session can use the same code.
- **Everything through the service**, also what files contain. Simpler, but each byte would be sent twice. In QEMU, writing a
  file took 45 % longer and reading it 60 %.
- **State in shared memory.** Fastest, but every program could then destroy the state of the others, and one that dies while it
  holds a lock would stop all of them.
- **In the kernel.** The largest and least safe place for it (ADR-0017 requirement 9).

## Consequences

- A Linux program costs one process more than before, also when it never starts another one.
- When a pipe is used, each read and write is a message, and data goes in pieces of about 4 KiB. A later step can use shared memory for that.
- If the service ended by a fault, all its programs would end with it.
- A program that the user wants to go on after the first one has ended (a server in the background) needs something new.
