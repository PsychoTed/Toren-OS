### Shared Intel USB ports

- Route switchable USB ports to supported Intel 7- and 8-series xHCI
  controllers during PCI assignment, before userspace scans the root
  ports. Enable SuperSpeed first and verify both register writes
  (DOS-122).
