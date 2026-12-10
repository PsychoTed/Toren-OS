### DFS: fuzzing (step 6)
- `dfs/fuzz/`: five cargo-fuzz targets (format, tree node, operations against a model, damaged images,
  tampered trees with valid checksums). Own package with its own lock file; the library still only
  needs stable Rust. Described in TESTING.md.
- CI job `fuzz`: saved regression inputs and 60 seconds per target (nightly pinned to a date,
  cargo-fuzz 0.13.2).
- **DFS-007 (found by fuzzing):** a child pointer with level 255 in an inner node gave
  `attempt to add with overflow` in the node decoder (panic in debug builds, wraparound in release).
  Now `checked_add`, and the node counts as broken. Regression test in `tests/tree.rs` (writes such a
  node with valid checksums and requires a fallback without panic) and inputs in
  `dfs/fuzz/regressions/node_decode/`.
