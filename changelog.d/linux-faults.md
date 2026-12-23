### Linux programs: handlers for faults, and signals at any time

- A Linux program on Toren can handle its own faults (`SIGSEGV`, `SIGFPE`, `SIGILL`, `SIGTRAP`), and signals and timers reach it while it computes. Memory that is both writable and executable works: the runtime switches each page between the two. `execve` works in a program with several threads.
- New system call `thread_upcall` (56, ABI 0.57, ADR-0049), only for the runtime of a Linux program. The kernel writes the program's registers out and never takes any back, so there is no saved state that a program could forge. Without a handler a fault ends the program as before, with the same lines in the logs. Nothing changes for native programs.
- Exceptions and interrupts that come while a program runs share one way in and out of the kernel instead of three copies.
- `kill` with the program's own group works when there is no other Linux program.
- Tests: the self-test `user_upcall`, and `linux-programs` compares signals, faults, alarms and self-made code with Linux.
