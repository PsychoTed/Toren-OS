### Linux programs: large files are loaded when they are used (ADR-0061, proposal)

- A Linux program's file, its libraries and other private mappings of more than 256 KiB are loaded 64 KiB at a time when the program touches
  them. Before, each process read all of it at the start. Chromium in QEMU sends its first request after 92 s instead of 190 s, reads
  0.88 GB from the disk instead of 1.99 GB, and uses half the memory. Not measured on real hardware yet.
- A page that cannot be loaded, because the file is shorter now or the disk fails, gives `SIGBUS` as on Linux.
- Kernel (ABI 0.75): `mem_map` can fill the pages that it makes before any thread sees them. They can be code, with a `new-code`
  capability and only in Linux programs. Pages that are writable and executable are still refused.
  The kernel file is 732 KiB with this, against 728 before, still over the soft limit.
- `/proc/self/maps` shows neighbouring private parts with the same access as one line.
- New test program `later`, on Linux and in the QEMU case `linux-shell`, and the self-test `map_filled`.
