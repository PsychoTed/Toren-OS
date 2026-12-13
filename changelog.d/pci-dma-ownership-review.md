### DMA ownership follow-up

- Keep published and potentially exposed DMA pages pinned even if bookkeeping
  is removed, with tests for live and orphan record removal (DOS-099, DOS-100).
- Localize orphaned DMA output and count and report orphans in one pass
  (DOS-101). Document xHCI controller reset as an alternative to FLR.
