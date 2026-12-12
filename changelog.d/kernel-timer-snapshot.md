### Kernel timers
- Measure TSC and LAPIC between paired counter snapshots so delays outside the reference interval cannot skew the result (DOS-049).
- Exercise CPUID source selection in QEMU with injected scheduling gaps after arming the LAPIC timer.
