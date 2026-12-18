### FAT writing on foreign disks

- `foreign put <n> <tfs path> <path>`, `foreign mkdir <n> <path>` and `foreign rm <n> <path>` write FAT12/16/32 partitions through the `block-fat` endpoint (never the EFI system partition, Toren's, NTFS or ext4). `put` never overwrites and reads the new file back (CRC-32) through a fresh read-only mount.
- The kernel gives `block-fat` to the user shell, which passes it to `fsread` only for these three commands.
- The volume is marked dirty (FAT[1] and the boot sector state byte) before the first change and cleared only after a clean finish, so a crash or failed change makes Windows or Linux offer a check. Already-dirty volumes (Windows Fast Startup or hibernation) are refused, as are names Windows cannot use.
- `user/foreign-fs`: `WritableVolume` over a new `DiskWrite` trait (`hadris-fat` built with `write`); `Volume` stays read-only by type. Host tests check the result with `fsck.fat`; QEMU case `foreign-fs` checks it with `fsck.fat` and mtools. exFAT writing is next.
