### DMA assignment budgets and DMA32 free lists

- Cap pinned xHCI DMA backing at 2 MiB per assignment, including concurrent
  staged requests (DOS-104).
- Separate free lists at 4 GiB so a DMA32 request does not scan high-memory
  blocks under the frame allocator lock (DOS-105).
- Specify the coherent DMA requirement for write-back mappings and test
  allocation failure, quota rollback and CPU unmap accounting (DOS-106).
