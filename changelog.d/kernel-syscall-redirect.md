### System calls of Linux programs (ABI 0.46)

- `process_spawn` accepts personality 1 (Linux). Such a process can call the new `syscall_redirect` (49) once:
  system calls from outside its own runtime code then continue at an entry in the same process instead of in the
  kernel, with all registers unchanged. The Linux personality library answers them there (ADR-0042). The kernel
  has no Linux calls of its own, and the process gets no capability it did not have.
- The syscall path no longer reads the personality of the running process with interrupts on, where the thread
  could move to another CPU between finding the table and reading it.
