### Review findings DOS-222: time no longer stops when CPU 0 has interrupts off
- Kernel: `time::ticks()` and `uptime_ms()` are derived from the monotonic clock (the calibrated
  TSC on x86_64) instead of counting the BSP's timer interrupts. An interrupts-off section on CPU 0
  no longer stalls `sleep_ms`, `block` timeouts and deadlines on every core, and `uptime_ms` no
  longer drifts behind `monotonic_ns` when timer interrupts coalesce. Every core's timer interrupt
  already wakes due sleepers, so any running core now advances them (#554).
- `sched::deadline_after_ms` rounds up from the exact time: the deadline is at least `ms` and less
  than `ms` + 10 ms away (was `ms` + one extra tick).
- aarch64: `monotonic_ns` reads the Generic Timer counter (CNTVCT_EL0/CNTFRQ_EL0) instead of the
  tick count, which it would otherwise depend on in a loop.
- New self-test `time_without_bsp`: a thread holds CPU 0 with interrupts off for 800 ms while a
  thread on CPU 1 sleeps 3 × 30 ms; all three sleeps must end on time inside the park. On the old
  code it fails (first sleep took 830 ms). `sleep_contract` checks the deadline against the clock.
  Self-test count 78 -> 79. Release kernel size unchanged (536 KiB).
