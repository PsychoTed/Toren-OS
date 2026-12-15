### TFS

- Admission (`QuotaExceeded`/`PoolFull` before a change starts) now counts copy-on-write: a write is charged every chunk it touches whole, an estimate of the nodes it rewrites in the volume's and the pool's tree (two copies, one split per level), and the pool tree's pending nodes; the free space must also hold every pending data value contiguously (`Allocator::has_places`). A full pool now refuses the write instead of failing the commit with an allocator error.
- New `Tree::pending_writes`, `Tree::height`; a commit that still runs out of space reports `PoolFull`.
