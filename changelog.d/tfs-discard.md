### TFS

- `Fs::discard` / `Tree::discard`: drop the pending transaction in memory and continue from the last commit after `Aborted` or a failed commit (full pool, node or key-area write error), without a mount. Blocks the failed commit wrote are free again; staged volume keys are dropped unless the key area may have been written. A failed superblock write still needs a mount. A failed `Fs::commit` now aborts the transaction (its space entries may already be updated).
- tfs-server drops a failed request with `discard` instead of remounting the RAM pool.
