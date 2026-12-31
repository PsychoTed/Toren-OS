# Foreign file systems

How Toren reads disks it did not create: the FAT, ext4 or NTFS partitions
of another operating system on the same disk, or a USB stick. Status
(2026-12-18): the library (`user/foreign-fs`) reads FAT12/16/32, exFAT,
ext2/3/4 and NTFS; the disk driver serves the disk's other partitions
read-only on a second endpoint, and the shell's `foreign` command lists them,
reads directories and files and copies files into TFS (through `fsread`,
below). FAT12/16/32 and exFAT can be written (`foreign put/mkdir/rm`, "Writing FAT"
and "Writing exFAT" below). Where it sits: [STORAGE_DRIVERS.md](STORAGE_DRIVERS.md), "Partition
layer and foreign file systems".

## Rules

* **Read-only first.** A bug in a reader shows wrong data; a bug in a writer
  destroys data that is not Toren's and that TFS snapshots cannot bring
  back. Writing comes later and FAT/exFAT first (shared folders between
  operating systems on a dual-boot machine, decided 2026-12-18), with the
  same testing as TFS (crash simulation, fuzzing) and its own write
  capability. NTFS and ext4 writing come after that, if at all.
* **Read-only by construction, not by care.** `Disk` has no write method
  and `Volume` takes only a `Disk`, and the reader's only way to the disk is
  a block endpoint (`block-ro`) on which the partition server refuses every
  write. A reader can be fooled by the bytes on the disk; it cannot change
  them. Writing is a separate type (`WritableVolume`) over a separate trait
  (`DiskWrite`), reached only through `block-fat`.
* **Never in the kernel, never in `tfs-server`.** The parsers read untrusted
  bytes, so they run in their own process (`fsread`) that holds no TFS keys
  and cannot open the Toren partition at all.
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
| NTFS | [`ntfs`](https://crates.io/crates/ntfs) 0.4.0 (2023-06, Colin Finck) | MIT OR Apache-2.0 | none (`forbid(unsafe_code)`) | Read-only. No release since 2023, so vendored with patches for damaged volumes (`user/third_party/ntfs`). Does not decompress or decrypt (refused, above). Its `binrw` 0.11 triggers a future-incompatibility warning on current Rust. |
| FAT12/16/32 | [`hadris-fat`](https://crates.io/crates/hadris-fat) 2.5.0 (2026-10) | MIT | 103 in the crate, about 15 in the read path: reads of a `repr(C)` union of 32-byte plain-data directory records, all bit patterns valid | Built with `read`, `write`, `lfn`, `alloc`, `sync` (`write` since 2026-12-18, used only by `WritableVolume`; about 15 more union reads in `write.rs`). 3.0 is in release candidates. |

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
  and 3 000 on exFAT found no hang. One panic inside a crate is left, listed in
  `KNOWN_UPSTREAM_PANICS` and tolerated by the test until the crate fixes it:
  `ext4-view` 1.0.0 `src/file.rs:132`, a file whose size is larger than its
  extents map (`file_blocks.next().unwrap()`).

  `ntfs` panicked in several places. Toren carries a patched copy
  (`user/third_party/ntfs`, patches in `THIRD_PARTY_NOTICES.md`; DOS-282), and
  a second test puts numbers near the limits into its file and index records.

  Random bytes almost never pass the checksum of an exFAT entry set. So a
  third test puts wrong numbers into the sets and corrects the
  checksums, then reads the tree and also creates and removes files in it
  (DOS-276).

  In Toren a panic aborts `fsread-server` (`panic = "abort"`): the volume
  becomes unavailable, nothing else is affected. The panics should be reported
  upstream with the reproducer.

## Reading from Toren: `block-ro`, `fsread` and `foreign`

```
shell `foreign ...`  --spawn-->  fsread (one command, then exit)
                                   | block-ro: OPEN(partition), READ (sectors)
                                   v
                     part-server: block-serve.rs + gpt.rs (no DMA grant)
                                   ^           | disk: sectors (protocol 6)
                     tfs-server ---+ block     v
                       (the Toren partition)  block driver (virtio-blk, AHCI, NVMe)
```

* **The partition server's second endpoint.** The kernel starts the
  partition server (`part-server`, DOS-180) with `block` (the Toren
  partition, for `tfs-server`) and `block-ro` (never in the install boot).
  Both raise one notification; it takes calls from them in turn. `OPEN` on `block-ro` names a partition as `DESCRIBE` numbers
  it (GPT slot + 1; MBR 1-4 primary, 5 on logical; 0 = a disk without a
  table) and replies with its size in disk sectors and the sector size, so
  partitions that start at sector 63 or end off 4 KiB are read whole. The
  driver refuses the Toren partition (and anything overlapping it), MBR
  extended containers, the partitions of a damaged table, every range
  outside the partition or the window, and every write, flush, discard and
  table change (`block-protocol.rs`). A device error fails the whole disk
  closed, as on `block`.
* **MBR logical partitions.** `gpt.rs` follows the EBR chain of the first
  extended partition (at most 16 logical partitions; every EBR and partition
  must lie inside the extended one and each link must point forward, so a
  damaged or looping chain only ends the list). A list that is not complete
  (damaged chain, more than 16, a second extended partition) says so in the
  driver's log line, `lsblk`, `foreign list` and the installer (DOS-242).
* **`fsread`** (user/fsread) runs one command and exits: `list`, `ls`, `cat`
  (text up to 4 MiB, control characters replaced), `copy`. A one-shot
  process, not a server: each command starts from a fresh address space, and
  a panic or fault in a parser (see "Known upstream panics") ends only that
  command. `copy` writes the file into TFS under a temporary name, reads it
  back and compares its CRC-32 with what the foreign disk gave, and only then
  renames it over the target in one TFS transaction.
* **The shell.** The user shell gets `block-ro` (SEND and GRANT, to pass the
  window) and the `fsread` image when a disk is served, and runs
  `foreign [list] | ls <n> [path] | cat <n> <path> | copy <n> <path> <tfs path>`.
  Paths cannot contain spaces yet (the shell has no quoting).
* **Tests.** QEMU cases `foreign-fs` (GPT: FAT32, ext4, NTFS, exFAT and the
  Toren partition) and `foreign-fs-mbr` (FAT16 at LBA 63, logical ext2 and
  exFAT): listing, `cat`, `ls`, copies whose CRC-32 must match the files the
  images were made from, refusals, and `fsread limits` (13 requests the
  driver must refuse or serve). The disk must not change outside the Toren
  partition. They boot with BIOS: OVMF writes its variables (`NvVars`) into
  the first FAT file system it finds, so under UEFI the firmware, not Toren,
  changes the FAT32 partition. Real dual-boot machines see the same.
* **Not yet:** reading while another program has the partition open
  (`fsread` and the shell run one command at a time; the endpoint serves one
  partition and window, and a new `OPEN` replaces them), paths with spaces,
  a desktop file browser.

## Writing FAT

```
shell `foreign put|mkdir|rm ...`  --spawn-->  fsread (block-ro, tfs, block-fat)
                                                | block-fat: OPEN(FAT/exFAT partition), READ, WRITE, FLUSH
                                                v
                                   part-server (refuses ESP, Toren, NTFS, ext4, the table)
```

* **Who may write.** The kernel gives `block-fat` to the user shell only
  (never in the install boot), and the shell passes it to `fsread` only for
  `put`, `mkdir` and `rm`; `list`, `ls`, `cat` and `copy` run without it.
  The typed command, which names the partition and the path, is the
  confirmation: like the shell's TFS `rm`, there is no second prompt. The
  partition server opens on `block-fat` only partitions whose type and boot
  sector say FAT or exFAT, never the EFI system partition (that one only
  the installer writes). The desktop and other apps get no write access to
  foreign disks; the disk manager will decide that with its own confirmation.
* **Commands.** `foreign put <n> <tfs path> <path>` writes a TFS file as a
  new file (never over an existing name, in any case), then reads it back
  through a fresh read-only mount and compares the CRC-32; if it differs,
  the file is deleted again. `foreign mkdir <n> <path>`, `foreign rm <n>
  <path>` (a file or an empty directory).
* **The dirty mark.** Before the first change the volume is marked "not
  cleanly unmounted" in both places other systems look: `FAT[1]`'s clean bit
  (Windows) and the boot sector's state byte (Linux), and the mark is on the
  disk before anything else is written. It is cleared only after everything
  is on the disk and only if no change failed half-way. A crash, a disk
  error or a failed change leaves it, so Windows (chkdsk) or Linux
  (fsck.fat) offers a check that reclaims what a half-done change left
  behind (an interrupted `put` can leave lost clusters).
* **Refused.** A volume that is already marked (another system may still
  have it mounted: Windows Fast Startup or hibernation keep it mounted, and
  writing under Windows' cached view corrupts it; run chkdsk or shut Windows
  down fully first). Names FAT allows but Windows cannot use: reserved device
  names (`CON`, `NUL`, `COM1`, ...) with any extension, a trailing dot or
  space. Writing NTFS, ext4 (`Unsupported`).
* **Block cache.** `fsread` is a one-shot process, so writes are cached only
  for one command: whole 4 KiB blocks (file data) go straight to the disk;
  partial blocks (directory and FAT entries) are changed in the cache and
  written back in disk order at the end, then the disk is flushed.
* **Tests.** `user/foreign-fs/tests/write.rs`: FAT12, FAT16 and FAT32
  images written, read back through a fresh read-only volume and checked
  with dosfstools' `fsck.fat -n`; the dirty mark while writing, after a
  dropped volume (a crash) and after a failed source; a disk that stops
  taking writes at each of the first 40 writes (never a panic; the volume is
  either untouched or left marked); small changes sharing block writes. QEMU
  case `foreign-fs`: `put`, `mkdir`, `rm`, refusals and a `mkdir` through
  the shell on the FAT32 partition, then `fsck.fat -n` and mtools (an
  independent FAT implementation) read the partition back.
* **Limits.** Files are dated in UTC, while Windows reads FAT's times as local
  time; without a clock they are dated 1980-01-01 (DOS-205). No rename or overwrite yet. Not fuzzed yet: the write path runs
  only after the reader has opened the volume, but a damaged FAT can still
  lead the crate's allocator astray; the dirty mark then makes the next
  Windows or Linux mount check it.

## Writing exFAT

`src/exfat/write.rs`, Toren's own code next to the exFAT reader (the exFAT
write path in `hadris-fat` is a preview). The same commands, endpoint, block
cache and rules as FAT writing above, with these exFAT specifics:

* **The dirty mark** is `VolumeDirty` in the main boot sector's
  VolumeFlags (outside the boot region checksum, so the checksum stays
  valid), set and on the disk before the first change, cleared after a clean
  finish. A volume with `VolumeDirty` or `MediaFailure` set is refused.
  `close` also updates PercentInUse.
* **Names** are compared through the volume's own up-case table (read and
  checksum-checked from the root directory), as Windows does, so `Ärlig.txt`
  and `äRLIG.TXT` are the same name; new entry sets carry the NameHash
  computed through that table. Refused: empty or over 255 UTF-16 units,
  control characters, `" * / : < > ? \ |`, and the Windows rules above.
* **Allocation** from the allocation bitmap, first fit from where the last
  allocation ended. New files and directories use FAT chains (`NoFatChain`
  clear). A directory another system made contiguous (`NoFatChain`) grows
  into the next cluster if it is free; otherwise its implicit chain is
  written into the FAT and the flag cleared. Directories grow one zeroed
  cluster at a time, up to the specification's 256 MiB.
* **Order.** `put` writes data, bitmap and FAT first and the entry set
  last; `rm` marks the entry set unused first, then frees the clusters. A
  crash in between loses clusters at most; the dirty mark makes Windows or
  Linux check the volume.
* **Timestamps** carry a valid UTC offset of +0 (Toren's clock is UTC), so
  other systems show them in their own time zone.
* **Refused:** volumes with two FATs (TexFAT), files with an unknown
  critical secondary entry (`rm`).
* **Tests.** `tests/write.rs` runs the FAT tests on the exFAT image too
  (write, read back, dirty mark, failed source, a disk that stops taking
  writes), plus directories that grow past one cluster (a new one, the root
  and a contiguous one from the image, with 200-character names), case
  folding beyond ASCII, freed entries used again, removing everything, and a
  full volume; each result passes exfatprogs' `fsck.exfat -n`. In CI both
  `fsck.fat` and `fsck.exfat` are required. QEMU case `foreign-fs` writes
  partition 4 (exFAT) with `mkdir`, `put`, `rm` and a case-folded duplicate,
  then runs `fsck.exfat -n` on the partition.
* **Limits:** the same as FAT (no rename or overwrite, not fuzzed yet). No
  independent exFAT reader runs in CI without root (exfat-fuse needs FUSE),
  so file contents are checked by Toren's own read-back CRC, structures by
  `fsck.exfat`.

## Making a file system

`user/fat-format` makes an empty FAT32 or exFAT file system in a partition, for the installer (docs/INSTALLER.md, "Partitions") and, later, the disk manager.

* **Sizes.** FAT32 from about 33 MiB to 2 TiB (from 260 MiB to 16 TiB with sectors of 4096 bytes), exFAT from 8 MiB. The clusters have the
  sizes that Windows gives them, and begin at multiples of their size. From 1 GiB on, exFAT's table and files begin at whole MiB.
* **Order.** Both ends of the partition are cleared first (1 MiB each), so no older file system is recognized there. The first block is
  written last. A power cut leaves no FAT or exFAT there, or a complete one.
* **Memory:** the buffer that the caller lends, 4 KiB or more. `hadris-fat` can make both too, but keeps the whole table in memory.
* **Names** have at most 11 characters. FAT32's are ASCII, in capitals.
* **exFAT's letter table** is the one in Microsoft's specification, checked by the checksum that is printed there.
* **Tests** (`tests/format.rs`): 60 combinations of size and sector, up to 4 TB, pass `fsck.fat -n` and `fsck.exfat -n`; Toren writes and
  reads files in them; and a cut after every single write. Not tried: Windows.

NTFS and ext4 are not made. A partition for them is left empty, for Windows or Linux to format.

## Next steps

1. Fuzzing the FAT and exFAT write paths; rename; a
   USB mass-storage driver, without which USB sticks cannot be read at all;
   NVMe (0.6); a long-running reader for the desktop once several programs
   need foreign files at once.
