### IPC: a receiver that gave up no longer looks like it is waiting (DOS-058)
- `ipc::recv` removed itself from the endpoint's waiting receivers only after it had released the
  queue lock (in a drop guard). In that window a `call` with deadline 0 saw the stale entry, queued
  its message and waited without end. `recv` now leaves the list under the same lock in every branch
  that ends it (message, `TIMED_OUT`, `WOULD_BLOCK`, `PEER_DEAD`).
- New self-test-only pause points (`kernel/src/testhook.rs`, empty in the release kernel) make such
  races deterministic. The `ipc` self-test pauses a timed-out `recv` right in that window and checks
  that `call(.., 0)` gets `WOULD_BLOCK` (it hung before the fix). `mem_stale_record` pauses an unmap
  before its emptied record is reaped and revokes meanwhile: this catches removing the state check in
  `MemObject::node_gone`, the mutation PR #135 could not test.
