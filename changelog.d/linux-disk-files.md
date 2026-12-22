### Linux programs keep their files on the disk

- Linux programs read and write real files. They see the folder `/linux` as their `/`, and can reach nothing
  outside it, also not through `..` or symbolic links. The shell makes the folder the first time.
- `tfs-server` can hand out such a folder: a new request opens it for one program, which then names files by
  number and gets hard links, symbolic links, permission bits, times, and files that stay until they are
  closed after they were removed.
- Changes from these programs are saved together, after at most a second or a megabyte, or on `fsync`.
