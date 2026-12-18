### Review finding DOS-199 (kernel)
- `pci_map_mmio` needs WRITE on the device capability for a writable mapping (flag 1); READ alone
  maps read-only. Driver classes (xHCI, virtio-blk, AHCI) now get READ, WRITE and MAP, other
  assignments READ only. The `pci-device` user test checks the refusal.
