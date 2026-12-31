### Linux: as many open and shared files as Steam has

- A Linux program can have 8,192 files open when it asks for more than 1,024 with `setrlimit`. Before, 1,024 was the most. Wine has the
  files of all Windows programs open in one, and Steam's client needs 1,400 before anybody has signed in.
- Programs together can share 56 MiB of files on the disk through their memory (`MAP_SHARED`), instead of 6 MiB. One app gets at most three
  times what is left for the others.
- The file service keeps what such a file holds on the disk in its memory. So a save does not read all shared files again to find what changed.
- The test `linux-confine` does not fail now and then any more: its program could take a number of its own for the address of the library's code (DOS-332).
