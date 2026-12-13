### PCI MMIO interval checks

- Share checked BAR interval arithmetic between MSI-X page exclusions and
  xHCI handoff register validation.
- Reject handoff accesses to MSI-X table or pending-bit-array bytes in BAR0
  while allowing adjacent ordinary registers on the same page.
