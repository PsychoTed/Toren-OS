### Linux personality: dynamically linked programs

- The library in `linux/` starts programs through the loader that they name, so unmodified programs from a
  distribution run on it: Bash, coreutils, `tar`, Perl, and Python with SQLite.
- Programs started with `vfork` or `posix_spawn` get their process directly, without a copy of the parent's memory.
- New calls: `statx`, `close_range`, `fadvise64` and `sysinfo`; `/dev/fd` works; sockets and extended attributes get the
  errors that programs expect.
