### Linux programs see each other in `/proc`

- `ps`, `pgrep`, `pkill`, `top`, `free` and `tmux` work: there is a `/proc` with the programs of the same `linux` command, their names, arguments, parents and state, and with the memory, the processors and the uptime. Toren's own programs are not in it. What is not measured yet, such as processor time, is 0 (`docs/COMPATIBILITY.md`, "`/proc`"). No kernel change.
- The processor time of a Linux program after `fork` counts from its own start, not from its parent's.
