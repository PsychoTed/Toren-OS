### Installer: make, format and remove partitions

- `install new 100 exfat Games` makes a partition of 100 GiB with FAT32 or exFAT, or an empty one for Windows or Linux to format. `install format`,
  `install delete`, `install empty` and `install repair` do the rest; `install partitions` lists them. Each shows a plan that names the disk and the partition, and asks for the code.
- No partition is moved or resized. A power cut while the partition table is written leaves the old table or the new one.
- `install` also shows the free spaces on the disk.
- New: `user/fat-format` makes empty FAT32 and exFAT file systems. `fsck.fat` and `fsck.exfat` find nothing wrong with them, from 8 MiB to 4 TB.
