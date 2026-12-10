### DFS: keys and data values in the tree (step 7a)
- **Format v0.2:** the tree key is 17 bytes (object, kind, position) instead of `u64`, so files and
  directories can keep everything belonging to one object next to each other. A leaf gets a byte that
  says whether the value is in the leaf (at most 1,024 bytes) or in its own data blocks (at most
  128 KiB, one copy), through a block pointer. The minor version goes to 2; v0.1 pools cannot be read
  (major version 0 promises no compatibility).
- `Tree::insert_data`: data values are kept in memory and written at commit, before the leaf, once per
  transaction. Blocks of replaced and removed values are freed with the delay. At mount the data
  blocks are counted as used without being read; they are verified on read and scrub
  (`ScrubReport::data`). Pointers to data blocks are checked when the leaf is read.
- `Tree::range` (range query that only reads the affected subtrees), `Key`, `Prev` (previous value),
  `TreeStats::data_written` and `TreeError::InvalidDataPointer`.
- Tests in `tests/data.rs` (model, power loss at every call, damaged and tampered data blocks, byte
  layout) and the fuzz targets extended with data values and ranges. Write amplification for 128 KiB
  data: 1.18x with one value per transaction, 1.005x with 64.
- The write amplification budget in `tests/tree.rs` is raised for 100 and 1,000 changes per
  transaction (107,000 → 108,000 and 23,000 → 25,000 thousandths) by decision: the larger key gives 84
  instead of 74 bytes per test entry in the leaf. Measured 107.6x and 24.6x (previously 102x and 22x).
