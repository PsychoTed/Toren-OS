# tfs-recovery

Reads your files from a Toren TFS disk on Linux, Windows or macOS, with the 24-word recovery key
or your password. For when Toren itself does not start, or the disk is in another computer.

**It only reads.** The disk is opened without write access, and the TFS layer on top refuses
every write: even the repairs a normal mount makes to a damaged copy of a block are skipped (the
intact copy is read instead, and the tool says how many it skipped).

## Use

```sh
tfs-recovery DISK info            # where the pool is, key slots, volumes
tfs-recovery DISK ls /            # list a directory in the volume `home`
tfs-recovery DISK ls home:/docs   # VOLUME:/path names another volume
tfs-recovery DISK cp / ~/rescued  # everything in `home`, into ~/rescued/home
tfs-recovery DISK cp /docs/a.txt b.txt
tfs-recovery DISK snapshots       # the snapshots of `home`: number, time and name
tfs-recovery --snapshot NAME DISK cp /docs/a.txt b.txt   # the file as it was then
```

A snapshot is the volume as it was at one moment. If a file was removed or changed after it, `--snapshot`
still finds the old one, by the snapshot's name or number.

`cp` copies a file, or a directory with everything in it. It never overwrites a file or
directory that already exists, and keeps each file's modification time. If a file cannot be
read to the end (a damaged block), what was read is kept as `NAME.partial` and the copy goes on
with the rest; every file not copied is listed at the end and the exit status is 1. A name the
computer cannot store (a newline, or on Windows `:` and the like) gets those characters written
as `%XX`, and the new name is listed.

`DISK` is an image file or a whole disk:

| System  | Disk                                | Needs                     |
|---------|-------------------------------------|---------------------------|
| Linux   | `/dev/sdb`, `/dev/nvme0n1`          | root (or the disk group)  |
| macOS   | `/dev/rdisk2` (`diskutil list`)     | `sudo`                    |
| Windows | `\\.\PhysicalDrive1` (`Get-Disk`)   | an administrator terminal |

The Toren partition is found in the disk's GPT. An image of the partition alone works too.

When the pool is encrypted the tool asks for the recovery key or the password without showing
what you type. The words may be written in any case and shortened to their first four letters.
A password slot can need up to 4 GiB of memory and a few seconds to open. For scripts,
`--secret-stdin` reads one line from standard input instead.

Exit status: 0 done, 1 error, 2 wrong usage, 3 wrong recovery key or password.

## Build

```sh
cd tfs-recovery
cargo build --release      # target/release/tfs-recovery
cargo test
```

CI builds a binary for Linux, Windows and macOS (Apple silicon) on every change; they are under
the workflow run's artifacts. It also attaches a disk image as a disk of the system on each of them and reads that
(`tests/raw_disk.rs`), since such a disk has rules that a file does not have: whole sectors only, and no size.

Dependencies: the `tfs` library (this repository), `rpassword` for hidden input and `zeroize`.
