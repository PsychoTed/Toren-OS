### AHCI (SATA) driver

- The kernel admits AHCI controllers (PCI class 01/06/01) as a third driver
  class. Assignment runs the BIOS/OS handoff (forced with a warning on
  timeout), turns bus mastering off and resets the HBA; retirement resets
  the HBA again before bus mastering goes off.
- New user-space `ahci-driver`: ports, IDENTIFY (model, serial, size, 512 or
  4096-byte sectors), READ/WRITE DMA EXT and FLUSH CACHE EXT on one command
  slot, completion through MSI (polling without it), every wait timed out.
- At boot, without a virtio-blk disk, the kernel serves the first ATA disk on
  an AHCI controller to the file service. Storage controllers in IDE or RAID
  mode get a hint to switch the firmware's SATA mode to AHCI.
- Block protocol: `FLAG_AUTO_FORMAT` (only virtio-blk sets it). `tfs-server`
  never formats a disk without it, so a real disk is never formatted on its
  own, however empty it looks. The serve loop is shared by both drivers
  (`user/block-serve.rs`).
- `limine.conf`: the normal, Swedish and GUI entries load `virtio-blk-driver`
  and `ahci-driver`.
- Tests: `ahci-driver`, `tfs-disk-ahci`, `tfs-disk-ahci-blank`.
- Release kernel 504 KiB (main 496, +8 KiB: class, handoff and reset, boot
  start of the driver).
- libtoren retries the PCI calls (MMIO map, DMA, bus mastering, interrupt
  binding) for up to 2 s when the kernel reports contention (`WouldBlock`):
  with the USB and AHCI drivers starting together at boot, the xHCI driver's
  bus-master call could lose to the AHCI handoff and fail.
