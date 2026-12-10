### TFS: review findings DFS-008–010
- **DFS-008:** at mount, a node was marked as visited before its children had been verified. An older
  tree that shared a node with a broken child was therefore counted as whole, and the mount could
  choose it. Now the result for each subtree (per pointer) is stored separately from the list of
  reachable blocks, and a broken shared subtree is broken in every tree.
- **DFS-009:** pointers to tree nodes are checked before anything is read or repaired: type, one whole
  block, no compression or encryption, level, and both copies inside the data area. A tampered root
  pointer could previously cause a panic (`psize` larger than a block) or make the repair write a tree
  node over the uberblock ring. New error `TreeError::InvalidNodePointer`.
- **DFS-010:** a broken spare copy was never detected when the first copy was whole. New
  `Tree::scrub()`: reads both copies of every node, reports (`ScrubReport`) and repairs when the pool
  may be written. Ordinary reads and the mount still read only until a copy matches, so as not to
  double the reads. New counter `TreeStats::bad_copies`.
- John's finding about writes to a read-only pool was already covered by DFS-006 (#36), including
  repair during mount; the test `read_only_tree_never_writes` requires zero writes.
