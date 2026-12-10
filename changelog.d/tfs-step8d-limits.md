### TFS: quota, reservation and pool reserve (step 8d, part 2)
- `Fs::set_volume_limits(vol, quota, reservation)`: a quota caps the volume plus its snapshots
  (John's decision); a reservation sets space aside that no other volume may take. Both are
  stored in the volume space entry from format v0.9; no format change.
- Changes that add data are checked first: `QuotaExceeded` over the quota, `PoolFull` when only
  the pool reserve or other volumes' reservations are left. Removals are always allowed.
- Pool reserve (`Fs::pool_reserve`): 1/32 of the data region, at least 64 blocks, kept for
  removals, because a copy-on-write removal writes before it frees and freed blocks wait 32
  transactions. Tests show a full pool can remove everything, one file per commit or at once.
- Snapshot policy recorded in TFS.md (John's decision): no fixed count in the format; default
  retention 24 hourly / 7 daily / 4 weekly, oldest removed first when space is tight.
- Tests in `tests/limits.rs`; 10 intentional bugs caught.
