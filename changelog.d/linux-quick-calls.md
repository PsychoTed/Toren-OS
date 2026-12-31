### Linux: the smallest calls do not wait for the other threads

- `rt_sigprocmask`, `getrusage` and `sched_yield` are answered without the lock that all threads of a Linux program share in
  the library (`linux/src/quick.rs`). Steam and its web part made more than 400,000 of them between the first window and the
  sign-in window, and waited for the lock most of that time.
