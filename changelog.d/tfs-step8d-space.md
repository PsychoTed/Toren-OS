### TFS: space accounting per volume (step 8d, part 1, format v0.9)
- **Format v0.9:** a volume space entry at `(vol, 0, 0)` holds the blocks used by the volume and
  its snapshots (each shared block once, node copies counted), a quota and a reservation.
  Described in TFS_FORMAT.md "Volumes".
- The count is kept exact in every transaction from what it writes into and frees from the
  volume's subtrees (`Tree::pending_space`), so quotas need no walk. `Fs::volume_space` reports
  it including pending changes; `Fs::count_volume_space` recounts by walking, for checks.
- Quota counts the volume plus its snapshots (John's decision). Enforcing quota and
  reservation, and a pool-level reserve so that a full pool can still delete, follow in part 2.
- Tests: the counter is compared with a walk after every commit, remount and power cut in the
  volume and snapshot tests and in the fuzz target `snapshot_ops`; 12 intentional bugs caught.
