### TFS: snapshots (step 8c, format v0.8)
- **Format v0.8:** a snapshot is a read-only clone of a volume's subtree at `(vol, 4, sid)` with
  a record at `(vol, 3, sid)` (name, creation time); `sid` is the txg that made it. The clone
  shares every block with the volume. A change frees a replaced block only if it is newer than
  the volume's latest snapshot; removing a snapshot frees what only it held; nothing on disk
  tracks sharing, it follows from birth txgs. Described in TFS_FORMAT.md "Snapshots".
- `Fs::snapshot` (commits), `snapshots`, `remove_snapshot`, `rollback` (to the latest
  snapshot), and read-only handles from `open_snapshot` / `close_snapshot` that work with every
  read operation. `remove_volume` also removes the volume's snapshots.
- Tree level: `clone_subtree`, `rollback_subtree`, `remove_clone`, `remove_subtrees`,
  `set_keep`/`keep`, `subtree_birth`, `next_txg`. Scrubbing reads a shared block once.
- Tests in `tests/snapshots.rs` (model with settle checks that the rebuilt free space equals
  the allocator's, read-only handles, byte layout, forged records, power loss at every call),
  17 intentional bugs caught, and the fuzz target `snapshot_ops`.
- Open: snapshot removal reads the nodes of two trees newer than the previous snapshot (no dead
  lists yet); noted in TFS.md "Open questions".
