### Kernel memory
- Track every memory-object mapping page by page: a partial or full `mem_unmap` counts pages off exactly the mapping they belonged to, and a fully unmapped mapping drops its record and node at once. A stale writable record can no longer unmap a later read-only mapping of the same object at the same address when the old capability is revoked (DOS-056).
- Revoke a mapping only if its record says it is mapped; a revocation that takes a pending record makes the mapping attempt undo itself (DOS-056).
- `AddressSpace::drop` no longer holds the space's `shared` lock while closing mapping nodes (brief item 5).
- New self-test `mem_stale_record` (66 self-tests).
