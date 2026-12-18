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
```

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

Dependencies: the `tfs` library (this repository), `rpassword` for hidden input and `zeroize`.
