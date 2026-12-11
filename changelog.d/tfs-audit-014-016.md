### TFS: atomic calls (TFS-014..016, from John's external audit)
- TFS-014: a failed call never becomes partly durable. `Fs::write` reads everything first
  (partial chunks and, with the new `Tree::touch`/`Subtree::touch`, the path to every key it
  changes), so an error leaves the file as it was. Any other change that fails after it has
  changed part of the pending transaction aborts it: `commit` and further changes return
  `FsError::Aborted` until the pool is mounted again. An object number taken by a failed call
  is given back.
- TFS-015: an empty write no longer grows the file or touches its times.
- TFS-016: `resolve` follows Unix: `.` or a trailing `/` after a file gives `NotADirectory`.
- `FaultDevice::fail_reads_after(n)` simulates a disk that fails in the middle of a call; tests
  in `tests/atomic.rs` try every `n`.
- TFS-017 (bounded reads into a caller's buffer) is recorded as open in TFS.md.
