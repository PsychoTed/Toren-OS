### Kernel: the theme import worker

- Every desktop session now starts the theme import worker with four narrow capabilities, and restarts it
  after a crash. No app can ask it for anything yet; Settings gets that with its import button (#670).
- ABI 0.47: session-launcher grant bit 4, `theme-import`. No system call changed.
