### Foreign file systems: read-only library

- New `user/foreign-fs`: reads FAT12/16/32 (`hadris-fat` 2.5.0), ext2/3/4 (`ext4-view` 1.0.0) and NTFS (`ntfs` 0.4.0) behind one read-only interface (`Volume`: `info`, `read_dir`, `metadata`, `read`), `no_std` for Toren processes. Recognizes exFAT, BitLocker, LUKS, btrfs, XFS and swap without reading them.
- Read-only by construction (no write method, no write features); per-call work budget against looping structures; truncated files are errors, not short reads; NTFS compressed, encrypted and reparse-point files are refused instead of returned as raw bytes; dirty or hibernated (Fast Startup) volumes are reported.
- Tests against images made by `mkfs.fat`/mtools, `mkfs.ext4` and `mkntfs`/ntfs-3g, and a damaged-image test (two panics inside the crates found and documented in docs/FOREIGN_FS.md).
