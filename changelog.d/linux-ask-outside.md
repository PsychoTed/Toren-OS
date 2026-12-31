### Threads of a Linux program no longer wait for each other's files and network

- While one thread of a Linux program reads, writes or saves (`fsync`) a file, or receives or sends over the network, the others go on (ADR-0080). Before, all of them waited until the
  file service or the network service had answered. Firefox and Steam have dozens of threads.
- `pread64` and `pwrite64` keep the file they were called with, as `read` and `write` do, if another thread closes the descriptor meanwhile.
- Firefox shows about 30 % more pictures of a 1080p film while it is still being downloaded (QEMU with two processors, a USB network card).
