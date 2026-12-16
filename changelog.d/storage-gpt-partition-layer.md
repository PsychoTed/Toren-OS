### Storage: GPT partition layer and `lsblk`

- The block drivers' block service reads the disk's partition table before it serves
  (`user/gpt.rs`, user space only): protective MBR, primary and backup GPT headers and entry
  arrays with their CRC32s, every field range-checked, overlapping entries refused. TFS now lives
  in a GPT partition of Toren's own type (`74FEEB0D-DC47-4976-8AAB-AE87B2058072`), and
  `tfs-server` sees only that partition: block numbers are relative to it and every request is
  checked against its end after the offset is added. Other partitions are never served.
- Fails closed: a damaged table serves nothing; one damaged GPT copy (the backup is used),
  copies that differ or a missing protective MBR serve the Toren partition read-only; an MBR
  disk is listed, not served.
- A partition table is written only to a blank virtio-blk test disk (one Toren partition,
  1 MiB aligned). Real disks (AHCI) never get one from Toren: only the installer, later.
- Block protocol version 2 (partition-relative blocks, `ERR_NO_VOLUME`, `DESCRIBE`); file
  service op `DISKS`; new shell command `lsblk` (alias `disks`) lists the disk (driver, model,
  size, table) and its partitions (number, type, name, start, size, which one TFS uses).
- Tests: `gpt.rs` host tests (hostile headers, damaged copies, overlaps, 3000 random-byte
  rounds); QEMU cases `tfs-disk-gpt` (sgdisk image with EFI and Windows partitions: TFS persists
  across reboot, no byte outside the Toren partition changes, `lsblk` output) and
  `tfs-disk-gpt-backup` (damaged primary: backup used read-only, image unchanged);
  `tfs-disk` also has `sgdisk -v` accept the table Toren wrote. CI installs gdisk.
- Release kernel unchanged at 508 KiB (shell command only: +0.4 KiB within the same pages).
