### PCI MSI-X BAR checks

- Probe eligible endpoint BARs through a temporary kernel-only ECAM alias
  and validate MSI-X page exclusions against their measured memory apertures
  (DOS-082).
