### Revocable PCI MMIO

- Add ABI 0.14 for uncached, non-executable mappings of verified PCI BAR
  pages after xHCI handoff.
- Cut both read-only and writable BAR mappings during PCI grant retirement
  and retain the assignment through TLB shootdown (DOS-080).
