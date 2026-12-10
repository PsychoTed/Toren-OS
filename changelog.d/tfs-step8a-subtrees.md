### TFS: subtrees (step 8a, format v0.6)
- **Format v0.6:** the pool's tree can hold subtrees, B-trees whose root pointer is a leaf value
  with `vkind` 2. Their nodes have block pointer `type` 3, and trees nest one level only.
  Described in TFS_FORMAT.md "Subtrees". This is the base for volumes and snapshots.
- `Tree::create_subtree`, `remove_subtree`, `has_subtree` and `Tree::sub(key)`, which gives the
  same operations as the tree (`get`, `insert`, `insert_data`, `remove`, `range`, `range_keys`,
  `scan`). Mounting walks subtrees, scrubbing covers them, and removing a subtree frees all its
  blocks at commit.
- Tests in `tests/subtree.rs` (model with a leak check, power loss at every call, forged trees,
  byte layout) and the fuzz target `subtree_ops`.
