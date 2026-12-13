### PCI MSI-X discovery

- Discover MSI-X table and pending-bit-array ranges from bounded PCI capability
  lists as preparation for MMIO access checks.
- Report malformed PCI capability lists separately from devices without MSI-X.
