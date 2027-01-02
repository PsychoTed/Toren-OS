### The aarch64 tests no longer stop because QEMU sleeps

- About one run in 350 of `sdhci-driver` stood still until its time limit: QEMU's main loop slept past the timers of all four
  processors. `tests/aarch64.sh` now connects to a monitor of QEMU every five seconds, which wakes it. Nothing is sent, so a kernel
  that waits for something else still fails its test (DOS-372, #1354).
