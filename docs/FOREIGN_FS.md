# Foreign file systems

How Toren reads disks it did not create: the FAT, ext4 or NTFS partitions
of another operating system on the same disk, or a USB stick. Status
(2026-12-18): the library (`user/foreign-fs`) reads FAT12/16/32, exFAT,
ext2/3/4 and NTFS. The server that serves it to programs, the block service's
read-only endpoint for a foreign partition and the shell commands are the
next steps (below). Where it sits: [STORAGE_DRIVERS.md](STORAGE_DRIVERS.md),
"Partition layer and foreign file systems".

## Rules

* **Read-only first.** A bug in a reader shows wrong data; a bug in a writer
  destroys data that is not Toren's and that TFS snapshots cannot bring
  back. Writing comes later and FAT/exFAT first (shared folders between
  operating systems on a dual-boot machine, decided 2026-12-18), with the
  same testing as TFS (crash simulation, fuzzing) and its own write
  capability. NTFS and ext4 writing come after that, if at all.
* **Read-only by construction, not by care.** `Disk` has no write method,
  no crate is built with a write feature, and (next step) the server gets a
  block endpoint that refuses writes. A reader can be fooled by the bytes on
  the disk; it cannot change them.
* **Never in the kernel, never in `tfs-server`.** The parsers read untrusted
  bytes, so they run in their own process (`fsread-server`, next step) that
  holds no TFS keys and no plaintext of Toren's own files.
* **No silent wrong data.** A file whose data ends before its size is
  `Corrupt`, not a short file. Files the crates would return as raw on-disk
  bytes are refused (`Unsupported`): NTFS-compressed, EFS-encrypted and
  reparse-point files (links, and Windows' "compact" system-file
  compression), ext4 fscrypt directories, devices.
* **Bounded work.** Every call has a budget of block reads (`WORK_LIMIT`,
  refilled per directory entry delivered) and a directory has at most
  `MAX_DIR_ENTRIES`, so damaged structures that loop end in `TooMuchWork`.

## The library: `user/foreign-fs`

`Volume::open(disk)` probes the partition and opens it; `info()` gives the
kind, the label and whether the volume was not cleanly unmounted (FAT dirty
bit, NTFS dirty flag, or Windows hibernated or shut down with Fast Startup:
`hiberfil.sys` starts with `hibr`, the same check as ntfs-3g); `read_dir`,
`metadata` and `read` take absolute `/` paths without `.` or `..`.
Directory listings hide `.` and `..`, the FAT and exFAT volume label records, and
NTFS metadata files (records below 24: `$MFT`, `$Extend` and the rest, as
Windows does) and 8.3 alias names. FAT and NTFS look names up
case-insensitively (as Windows does), exFAT too; ext4 is case-sensitive.
Symbolic links are listed, not followed by `metadata` or `read`.

`probe` also recognizes what it cannot read, so a disk manager can name it:
BitLocker, LUKS, btrfs, XFS and Linux swap.

All reads go through one cursor with a 32-block LRU cache (128 KiB), in
4 KiB blocks aligned to the partition start: the block protocol's unit.

## Crates

Checked 2026-12-18: each builds `no_std` with `alloc` for
`x86_64-unknown-none` on stable Rust, licence fits the policy (no GPL),
`unsafe` counted in the crate's own source. Pinned with `=`: an upgrade is
a reviewed change.

| File system | Crate | Licence | `unsafe` | Notes |
|---|---|---|---|---|
| ext2/3/4 | [`ext4-view`](https://crates.io/crates/ext4-view) 1.0.0 (2026-09) | MIT OR Apache-2.0 | none (`forbid(unsafe_code)`) | Read-only by design; replays the journal in memory. |
| NTFS | [`ntfs`](https://crates.io/crates/ntfs) 0.4.0 (2023-06, Colin Finck) | MIT OR Apache-2.0 | none (`forbid(unsafe_code)`) | Read-only. No release since 2023. Does not decompress or decrypt (refused, above). Its `binrw` 0.11 triggers a future-incompatibility warning on current Rust. |
| FAT12/16/32 | [`hadris-fat`](https://crates.io/crates/hadris-fat) 2.5.0 (2026-10) | MIT | 103 in the crate, about 15 in the read path: reads of a `repr(C)` union of 32-byte plain-data directory records, all bit patterns valid | Built with `read`, `lfn`, `alloc`, `sync` only. 3.0 is in release candidates. |

Rejected:

* `fatfs` 0.3.6: its `no_std` mode needs `core_io`, which does not build on
  stable Rust.
* `exfat-fs` 0.1.3: its `no_std` mode still pulls in `std` (`num-traits`).
* `lwext4_rust`: GPL-2.0.
* `fat32` 0.2.0: last release 2020, FAT32 only, sector size chosen at
  compile time.
* `rust-fs-ntfs`, `rust-fs-ext4`, `rust-fs-exfat` (with `rust-fs-core`):
  not `no_std` (`std::fs`, `std::sync`, `libc`), C-ABI drivers of 25 000 to
  58 000 lines with 90 to 170 `unsafe` each, first published in October and
  December 2026.
* `zfs` 0.1.0: a 2016 prototype that cannot read real pools.
* exFAT in `hadris-fat` (`unstable-exfat`): marked a preview "not for
  irreplaceable data"; an entry set it cannot parse (a damaged one, or one
  with vendor extension entries) silently ends the directory listing, and
  file data past the valid-data length is not returned as zeros. Toren
  reads exFAT with its own reader instead (below).

## exFAT: own reader

`src/exfat.rs`, about 600 lines of safe Rust (unit tests included) after Microsoft's exFAT file
system specification. It checks the boot sector and the boot region
checksum, uses the active FAT (TexFAT's second FAT when the flag says so),
follows FAT chains or reads contiguous (`NoFatChain`) allocations without
the FAT, and checks every entry set's checksum: a damaged set is `Corrupt`,
it never ends a listing silently. Bytes between a file's valid data length
and its size read as zeros. Benign secondary entries (vendor extensions)
are skipped; a file with an unknown critical secondary entry is listed but
reading it is `Unsupported`. Names are looked up exactly, then
case-insensitively with Rust's Unicode upper-casing instead of the volume's
up-case table (two names differing only in case cannot coexist in one
exFAT directory). The `VolumeDirty` flag sets `info().dirty`.

No usable crate exists for btrfs, XFS or ZFS; they would need own readers
and are not planned yet.

## Tests

* `tests/images.rs` reads images made by each file system's own tools
  (`tests/make-images.sh`: `mkfs.fat` + mtools for FAT12/16/32 with a
  fragmented file, `mkfs.exfat` + exfat-fuse for exFAT (fragmented file
  too; the tests patch in `NoFatChain`, a short valid data length and
  broken checksums), `mkfs.ext2`/`mkfs.ext4 -d` with a symbolic link and a
  hash-indexed directory, `mkntfs` + ntfs-3g with an NTFS-compressed file)
  and checks the same tree in each: names with å, ä, ö and an emoji (a
  UTF-16 surrogate pair on FAT and NTFS), 300 files in one directory, a
  300 KiB file read in odd-sized pieces, an empty file, errors. The images
  pass `fsck.fat -n`, `fsck.exfat -n`, `e2fsck -fn` and `ntfsfix -n`.
* `tests/damaged.rs` overwrites random bytes in the used blocks of each
  image and walks the whole tree: every call must return and nothing may
  panic. 256 cases per run (fixed, not `PROPTEST_CASES`; about 15 s with the
  parsers optimized in the test profile; `DAMAGED_CASES` for longer runs); a
  local run of 18 000 cases (optimized) on the crate-backed file systems
  and 3 000 on exFAT found no hang and two panics inside
  the crates (a third came from the budget test), listed in `KNOWN_UPSTREAM_PANICS` and tolerated by the test
  until the crates fix them:
  * `ext4-view` 1.0.0 `src/file.rs:132`: a file whose size is larger than
    its extents map (`file_blocks.next().unwrap()`).
  * `ntfs` 0.4.0 `src/index_entry.rs:205`: an index entry whose key length
    runs past the entry (slice out of range).
  * `ntfs` 0.4.0 `src/error.rs:236`: a read that fails (a bad sector, or
    the work budget running out) inside one of its binrw-derived structures
    reaches `unreachable!`. Found by the budget test, not by damage; it means
    an NTFS disk with a bad sector stops the server instead of returning
    `Io`. The FAT and ext tests check that a failing disk gives `Io`.

  In Toren a panic aborts `fsread-server` (`panic = "abort"`): the volume
  becomes unavailable, nothing else is affected. Both should be reported
  upstream with the reproducer.

## Next steps

1. **Read-only partition endpoint** in the block service: the driver serves
   one foreign partition on a second endpoint that refuses writes, also when
   the partition does not start on a 4 KiB boundary (MBR partitions often
   start at sector 63), and lists plain MBR tables (primary and logical
   partitions).
2. **`fsread-server`** (its own process), the kernel's boot wiring and shell
   commands to list and copy files into TFS; QEMU tests with the images.
3. Later: FAT and exFAT writing (above); a USB mass-storage driver, without
   which USB sticks cannot be read at all; NVMe (0.6).
