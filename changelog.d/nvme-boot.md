### NVMe: started at boot (read-only)

- Without a virtio-blk disk and without an AHCI controller that has an ATA
  disk, the kernel starts `nvme-driver` on each NVMe controller in turn
  until one has an active namespace and serves it (read-only). Never in
  the install boot. `fsread` reads foreign file systems on NVMe disks;
  `lsblk` and `hwinfo` show the disk and driver as for AHCI.
- `nvme-driver` exits with code 4 when its controller has no active
  namespace, so the kernel tries the next one.
- New QEMU case `foreign-fs-mbr-nvme`: the MBR test disk on an NVMe
  controller; foreign file systems read and copied, not one byte changed.
- Block driver starts retry for up to 2 s while the kernel's PCI register
  window is busy: after the AHCI driver exits, its controller's retirement
  holds that window and the NVMe assignment reported `Busy` (seen in CI).
