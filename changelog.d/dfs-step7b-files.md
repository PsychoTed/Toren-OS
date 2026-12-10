### TFS: files (step 7b)
- **Format v0.3:** files on top of the tree. Header entry `(0, 0, 0)` with the next object number,
  inode `(obj, 1, 0)` (type, chunk size, links, size, times) and contents in chunks `(obj, 2, pos)`.
  Described in TFS_FORMAT.md "Files".
- `tfs::fs::Fs`: create file, read, write, truncate, remove object, `stat`. Chunk size per file
  4–128 KiB (default 128 KiB), like `recordsize` in ZFS. Holes and all-zero chunks are not stored,
  small chunks live in the leaf. The time is set by the caller (`set_time`), no clock in the library.
- `Tree::range_keys`: keys in a range without reading data blocks (removal and truncation don't read
  the file's data).
- Tests in `tests/fs.rs` (model, power loss at every call, tampered inodes, byte layout) and the fuzz
  target `fs_ops`. Write amplification for a 16 MiB file: sequential 1.03x, random 4 KiB writes 31x
  with 128 KiB chunks and 4.8x with 4 KiB chunks.
