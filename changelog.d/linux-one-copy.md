### Linux: programs of one command share the file pages that they read (ADR-0066, proposal)

- The programs of one `linux` command, or of one app, have one copy of what they read of a file, instead of one each. `tfs-server` keeps the parts that were asked for, 64 KiB each, and lends their pages. A program that writes to such a page gets a copy at that moment, so nobody sees what another changes. Two commands or apps never share pages this way.
- Chromium in QEMU without hardware support, 4 GiB: the page shows after 49 and 51 s instead of 70 and 76, 38 and 39 % of the memory is in use instead of 50, and 328 MB are read from the disk instead of 958. Not measured on real hardware.
- Kernel (ABI 0.83): `mem_map` can make filled pages to lend (bit 4) and take lent pages as the program's own (bit 5), and `mem_create` can make an object of the caller's own pages. `tfs-server` may lend at most an eighth of the memory and 256 MiB, and nothing while ordinary programs have less than a sixteenth left. New self-tests: `lend`, `lend_limits`, `lend_smp`.
- `linux-shell` reads a file through two mappings and checks that the second takes no memory.
