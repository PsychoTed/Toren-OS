### PCI configuration probe contention

- Return Busy when a PCI assignment would contend for the temporary
  configuration mapping, and retain ownership until its TLB invalidation
  completes (DOS-086).
