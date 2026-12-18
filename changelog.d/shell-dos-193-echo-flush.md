### Review findings DOS-193

- **User shell: a finished line reaches the console before its command runs** (DOS-193, #402).
  The shell buffered its echo of Enter and flushed it only when it next waited for a key, so a
  program that `run` started could print before the newline: `run elftest from-user-shell`
  showed as `run elftest from-user-shellelftest: OK ...` on screen, and the `user-shell` QEMU
  case failed now and then when it could no longer find the echoed line. The shell now flushes
  the line (and a Ctrl+C-cancelled one) before executing it. Seen in the CI log of PR #400.
- **tests/run.sh shows every failed check:** the summary of a failed case also lists the
  `TEST: ... FAIL` lines (upper case, as `user_shell` writes them), not only lower-case `fail`.
