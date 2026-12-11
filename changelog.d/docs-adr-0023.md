### ADR-0023 (proposal): how capabilities and IPC are built in 0.5
- Handles with a generation (no reuse of a stale handle), 256 entries per process, a per-process
  budget charged to the creator, a fixed kernel arena for the derivation tree (no allocation per
  capability), depth limit 64, `once` included, iterative revocation in batches that returns only
  when all descendants are invalid, and synchronous endpoints with at most 4 KiB + 4 capabilities
  and no kernel buffering. The order of the 0.5 PRs follows from it.
