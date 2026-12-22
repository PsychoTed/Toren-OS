### Linux programs on Toren

- `linux <program> [arguments]` in the shell runs an unmodified static Linux program (x86-64). The new program
  `linux-runtime` answers its system calls inside the program's own process, with the library in `linux/`.
- Limits for now: one thread and one process, no console input, files only in the program's own memory, and no
  dynamic linking ([COMPATIBILITY](docs/COMPATIBILITY.md#on-toren)).
- New QEMU case `linux-programs`: three programs must print the same on Toren as on Linux.
