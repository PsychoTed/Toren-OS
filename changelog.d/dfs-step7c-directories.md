### DFS: directories (step 7c)
- **Format v0.4:** directories on top of the tree. Entries live in buckets `(dir, 3, hash)` where hash
  is the first 8 bytes of SHA-384 over the name, the parent in `(dir, 4, 0)`, and the header entry gets
  the field `name_policy` (0 = names compared byte by byte). The root directory is created with the
  file system. Described in DFS_FORMAT.md "Directories".
- `dfs::fs::Fs`: `mkdir`, `create_at`, `link`, `unlink`, `rmdir`, `rename` (replaces like
  `rename(2)`), `lookup`, `read_dir`, `parent` and `resolve`. Every operation checks everything before
  anything is changed. `remove_object` only removes objects without a name.
- Tests in `tests/dirs.rs` (model, power loss at every call, forged entries, byte layout) and the fuzz
  target `dir_ops` with arbitrary names and paths.
