### PCI boot BAR inventory

- Measure PCI memory BARs and enabled expansion ROMs at boot, with the
  console locked while sizing display functions. Check MMIO against
  measured intervals instead of estimating other devices' BAR sizes
  (DOS-090).
- Return WOULD_BLOCK for temporary PCI probe contention in
  pci_map_mmio (ABI 0.15, DOS-091).
- Run the positive PCI MMIO and revocation test with VGA present.
