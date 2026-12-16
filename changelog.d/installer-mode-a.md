### Installer: first install to a whole disk (mode A, unencrypted test install)
- New boot menu entry "Install Toren OS" on the same ISO (never the default). Only that boot
  starts the disk driver in install mode and gives the new `installer` program disk access; in a
  normal boot `install` writes nothing and says how to get there.
- Shell command `install` lists the disk and exactly what will be erased; `install <model>` (the
  disk's model typed out) erases it, writes a 256 MiB EFI system partition (Limine at
  `\EFI\BOOT\BOOTX64.EFI`, no NVRAM writes) and a Toren TFS partition, formats TFS, writes the
  GPT last and reads everything back. A crash before the last step leaves a disk without a
  partition table.
- Data on the installed disk is NOT encrypted (warning at install and at every boot); 0.6
  reformats it when encryption lands.
- `make esp-image` builds the ESP with mtools; build hosts need `mtools` and `dosfstools`.
- Block protocol: install-mode requests `ERASE`, `TABLE`, `OPEN` with a partition, `ERR_DENIED`.
  The block drivers' request buffers moved off their 16 KiB stack.
- QEMU cases `install-virtio`, `install-ahci` (both then boot twice from the installed disk
  alone, without the ISO), `install-cancel`, `install-refused`.
