### Added
- **Some built-in Wi-Fi cards from Broadcom are lent to the Linux guest**, with `brcmfmac` and its firmware: BCM4350, 4356, 4358, 43567, 43570, 43602, 4366, 4371 and 54591. In
  the guest driver-vm-6.18.70-8, which no image has yet. Not tried with a real card. The driver needs two registers of the card's real configuration, so there is a new
  system call for them, `pci_config_write` (ABI `pci-config-write`, ADR-0067). The kernel grows by 4 KiB.

### Driver VM: Qualcomm Atheros in the ordinary image
- The image has the guest driver-vm-6.18.70-7, with drivers and firmware for built-in Wi-Fi cards from Qualcomm Atheros. The image is about 3 MB larger.
