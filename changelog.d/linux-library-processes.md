### Linux personality: several processes

- The library in `linux/` handles `fork`, `vfork`, `execve` (also scripts with `#!`), `wait4`, process groups
  and signals to other programs. The BusyBox shell runs pipelines, background jobs and scripts on it.
- Programs share open files and pipes, and file locks (`fcntl` and `flock`) hold between them.
- Tests compare forks, waits, failed starts, locks and about 40 lines of shell with a native run on Linux.
