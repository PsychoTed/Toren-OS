### Linux programs can use threads

- A Linux program on Toren can have up to 16 threads, which run in parallel. Mutexes, condition variables,
  thread-local storage, sleeping, pipes between threads and signals to a waiting thread work as on Linux.
- Nothing changed in the kernel. A signal to a thread that computes still waits for its next system call.
