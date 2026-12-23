### Linux programs start other programs

- `fork`, `vfork`, `execve` and `wait4` work on Toren, with pipes, file locks, sockets, open files and signals between the programs. BusyBox's `sh` runs scripts with pipelines and background jobs.
- What the programs share is kept by a service, one for each `linux` command (ADR-0051). What files contain, and what only one program has, does not go through it. When the first program ends, or at Ctrl+C, all of them end.
- `execve` no longer needs memory for the whole program file.
- Large reads by Linux programs go through shared memory instead of 4 KiB messages, so large programs start faster.
- New QEMU case `linux-shell`: a BusyBox script must print the same on Toren as on Linux.
