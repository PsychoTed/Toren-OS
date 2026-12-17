### TFS-017, TFS-023

- TFS: `Fs::read_into(vol, obj, pos, &mut buf)` reads into the caller's buffer and returns the
  count; `Fs::read` wraps it. Stored chunks are found with a range query, so holes in sparse files
  cost no lookups, and a chunk key that is not chunk-aligned is reported as `InvalidChunk` (TFS-017).
- TFS: a test-only fault hook makes `create_volume` fail before and after each of its inserts;
  the new test checks the rollback leaves the pool tree unchanged in memory and after a remount,
  and that the volume can then be created (TFS-023).
