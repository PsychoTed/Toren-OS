### Review findings DOS-193

- **User shell: a finished line reaches the console before its command runs** (DOS-193, #402).
  The shell buffered its echo of Enter and flushed it only when it next waited for a key, so a
  program that `run` started could print before the newline: `run elftest from-user-shell`
  showed as `run elftest from-user-shellelftest: OK ...` on screen, and the `user-shell` QEMU
  case failed now and then when it could no longer find the echoed line. The shell now flushes
  the line (and a Ctrl+C-cancelled one) before executing it. Seen in the CI log of PR #400.
- **tests/run.sh shows every failed check:** the summary of a failed case also lists the
  `TEST: ... FAIL` lines (upper case, as `user_shell` writes them), not only lower-case `fail`.

### Review findings DOS-192, DOS-194

- **tests/run.sh runs a case once more when QEMU itself crashes** (DOS-192 #389, DOS-194 #403).
  CI's QEMU 8.2.2 (Ubuntu 24.04) aborted or segfaulted now and then under multi-threaded TCG
  (`ramblock_ptr` assertion in `parked-bios-smp20`, SIGSEGV in `xhci-driver` before the guest
  did any DMA), the same class as upstream QEMU issue 2220, closed without a fix. Only QEMU exit
  codes 134 (SIGABRT) and 139 (SIGSEGV), in a case's own boot or its first one, start the single
  retry; the guest's checks are unchanged, a second crash fails, and the summary line adds
  `[retried: QEMU crashed, code N]` (a warning in CI). The first attempt's logs stay in
  `build/test/<case>.crash1/`, which CI now uploads with the other logs.
