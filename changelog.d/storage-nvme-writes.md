### Storage: NVMe writes and installs, shutdown notification, DOS-201
- `nvme-driver` serves the disk writable in `serve` and `install` mode, like `ahci-driver`: the
  partition server and the table fence still decide what may be written (Toren partition yes, foreign
  partitions read-only, FAT/exFAT only through `block-fat`, the GPT only from the install boot). Large
  writes are split to the bounce buffer; Flush is skipped when the controller has no volatile write
  cache.
- The install boot starts the NVMe driver too, so Toren installs onto NVMe disks. New QEMU case
  `install-nvme` (the `install-ahci` disk behind an NVMe controller, installed and booted twice from
  the disk alone); `foreign-fs-mbr-nvme` now writes and restores FAT/exFAT through `block-fat`.
- NVMe normal shutdown notification (`CC.SHN`) before every disable: in the driver when it stops
  (timeout from `RTD3E`, 5-60 s) and in the kernel at retirement, power-off and restart (10 s bound).
  Kernel self-test model `pci_nvme::test_shutdown`.
- DOS-201 (#435): the kernel no longer retries a block driver start for 2 s on `Busy`. After a
  driver ends without a disk, the next controller waits until that driver's last thread is gone and
  no retirement worker runs (`pci::retirement_pending`), so the boot no longer depends on timing.
- Release kernel 548 KiB (unchanged).
