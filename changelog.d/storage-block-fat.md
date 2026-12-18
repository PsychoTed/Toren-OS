### Storage: FAT/exFAT write endpoint in the partition server
- New endpoint `block-fat` in `part-server`: reads and writes one FAT or exFAT partition at a
  time, in disk sectors. It opens a partition only on a writable disk with an intact table, of
  type GPT Microsoft basic data or MBR FAT12/16/32/0x07, with a FAT or exFAT boot sector (NTFS
  and BitLocker refused), and outside the partition table's zones. Never the EFI system
  partition, Toren's partition, ext or NTFS.
- The kernel creates it alongside `block-ro` (never in the install boot) and keeps a sender
  (`fs::fat_grant`). Only the test cases use it so far (`fsread fatcheck`/`fatdeny`); FAT write
  support decides which program gets it.
- `foreign-fs` QEMU cases: one sector of each FAT and exFAT partition is written, read back and
  restored (the image must end unchanged); ext, NTFS and Toren's partition are refused; on the
  read-only NVMe disk everything is refused.
- Release kernel 544 -> 548 KiB (the third endpoint, its holder and `fat_grant`; a page
  boundary crossed), idle RAM 1328 -> 1336 KiB (hard 1370).
