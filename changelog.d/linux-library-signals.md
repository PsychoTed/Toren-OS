### Linux personality: signals, timers and pipes

- The library in `linux/` runs a Linux program's signal handlers, also for faults such as `SIGSEGV`, with
  the stack frame, alternative stack, masks and restarted system calls that Linux has.
- `alarm`, `setitimer` and pipes work, and waits end when a signal arrives.
- Tests compare what handlers see, and how programs end, with a native run on Linux.
