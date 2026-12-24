### Linux programs can have 128 threads

- A process can have 128 threads instead of 16 (ABI 0.69; no new system call). Browsers and other large Linux programs
  need more than 16. Toren has room for 512 threads in all, 128 before. The last 64 places are only for Toren's own
  services and the kernel, so no program can keep them from starting a thread. A program that gets no more threads hears it
  and goes on.
- Switches, timer ticks and replies to a call do not become slower with the number of threads that wait. Before, the
  scheduler went through all of them, with interrupts off.
- An endpoint and a notification need a few bytes for those who wait, however many they are. Before, an endpoint had 2 KiB
  for them and a notification 1 KiB.
- The kernel's memory at rest is the same as before (1236 KiB).
- A process of a Linux program is no larger than before: what the runtime needs for a thread is on that thread's stack.
