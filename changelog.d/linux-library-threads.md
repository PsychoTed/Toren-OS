### Linux personality: threads

- The library in `linux/` runs programs with threads: `clone`, `futex`, signals to one thread, and `exit`, `fork`
  and `execve` in a program with several threads. Rust programs, Python with a thread pool and `xz -T3` give the
  same answers as on Linux.
- A system call that has to wait no longer blocks inside the library. It returns to the host, which can let other
  threads go on.
