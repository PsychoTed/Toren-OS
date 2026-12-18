### exFAT writing on foreign disks

- `foreign put/mkdir/rm` now write exFAT partitions too, with Toren's own exFAT writer (`user/foreign-fs/src/exfat/write.rs`; the `hadris-fat` exFAT write path is a preview).
- Same rules as FAT: `VolumeDirty` set on disk before the first change and cleared only after a clean finish, dirty or media-failure volumes refused, never overwrites (names compared through the volume's up-case table), Windows-invalid names refused, read-back CRC check. TexFAT (two FATs) is refused.
- Host tests run the FAT write tests on exFAT plus directory growth (incl. contiguous directories) and full volumes, checked with exfatprogs' `fsck.exfat`; CI now requires `fsck.fat` and `fsck.exfat`. QEMU case `foreign-fs` writes partition 4 (exFAT) and runs `fsck.exfat -n` on it. Release kernel unchanged (548 KiB).
