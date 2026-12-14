### x86 boot stall diagnostics

- Trace boot stages, MCFG and ECAM accesses, and BAR inventory on request.
- Provide independent PCI bypass and BSP-only boot menu entries.
- Bound AP startup waits with the calibrated TSC and log incomplete startup.
- Preserve TSC frequencies below 1 kHz when computing AP startup deadlines,
  and park secondary CPUs if the TSC has no calibration (DOS-159).
