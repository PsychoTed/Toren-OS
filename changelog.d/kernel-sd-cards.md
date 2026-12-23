### SD cards

- `sdhci-driver`: a user-mode driver for memory cards in a standard SD host controller, on x86-64 and aarch64. The
  kernel resets such a controller before a driver gets it and when the driver ends (driver class `Sdhci`).
- Raspberry Pi 5: files and settings on the memory card are there after a restart. `tools/pi5-image.sh` makes a partition
  for them; Toren never writes to the boot partition and never formats the card.
- A Toren partition on a disk larger than its partition table was made for (an image copied to a larger card or stick) is
  now writable. The table itself is still never written.
- `lsblk` ended with a fault on aarch64: the stack was too small for two of `tfs-client`'s message buffers at once.
- Kernel size: the new driver class adds about 4 KiB.
