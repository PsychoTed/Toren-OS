### TFS: review findings DFS-011 and DFS-012
- **DFS-011 (follow-up to DFS-009):** when the same invalid pointer was in several uberblocks it was
  rejected the first time, but on the cache hit its blocks were still added to the reachable blocks.
  If the block was outside the data area the allocator stopped the mount, even though an older whole
  tree had been found. Now it is recorded whether the node was read and accepted, and only then are
  its blocks counted.
- **DFS-012 (follow-up to DFS-010):** the scrub counted a copy as repaired when the write succeeded,
  without a flush. A power loss right after the report could leave the spare copy broken (John's test
  with `CrashDevice`). Now a repair counts only after a successful flush: the scrub flushes before it
  reports and returns an error if the flush fails, the mount flushes its repairs, and repairs during
  ordinary reads count after the next commit. `TreeStats::repaired` thus means durably repaired
  copies.
