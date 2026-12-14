### Shared Intel USB ports

- Route switchable USB ports to supported Intel 7- and 8-series xHCI
  controllers during PCI assignment, before userspace scans the root
  ports. Enable SuperSpeed first and verify both register writes
  (DOS-122).
- Power root ports when per-port switching is supported and wait at least
  20 ms after enabling power. Preserve port-change flags and leave PED
  untouched (DOS-120).
- Read the Supported Protocol capability chain and report each connected
  port's major USB version. QEMU covers both USB 2 and SuperSpeed devices
  (DOS-121).
