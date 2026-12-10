### Review findings DOS-031–033
- **DOS-031:** `mem_map` read the quota (64 MiB) before mapping and took the address space lock once
  per page. Two concurrent calls could both pass the quota and together exceed it, and a rollback after
  an error unmapped with `unmap` on the addresses, which could remove a page that another thread had
  just mapped there. Now `AddressSpace::map_new`: the pages are allocated and zeroed before the lock,
  and the quota, all mappings and the rollback happen under one hold of the lock; the rollback removes
  exactly the pages the call mapped. The error codes are unchanged.
- **DOS-032:** a failed heap growth left the pages that had been mapped in place, so the next attempt
  collided (`AlreadyMapped`) and the heap could never grow again. Now growth is all or nothing: the
  mapped pages are removed (with a shootdown) and given back.
- **DOS-033:** `debug_write` allocated its buffer with `vec!`, which halts the kernel when memory runs
  out. Now fallible, with `NO_MEMORY`. Reviewing the other system calls found the same in
  `thread_create`: the thread's closure was put in `Box::new` (twice). Now `mm::try_box` and
  `SpawnError::NoMemory`, and the closure is allocated before the stack so a failure doesn't take a
  stack slot. `mem_map` (DOS-031) already allocates fallibly; the other calls don't allocate.
- **Tests (47 self-tests with `pinned_fairness`):** `map_new` (range, quota, collision in the middle:
  own pages removed, the other's kept), `map_new_smp` (20 rounds where at least 4 threads on different
  cores map at the same time against a quota that fits exactly three, and the same range from all where
  exactly one wins; then a thread whose `map_new` always fails on the last page against a thread doing
  `unmap` + `map` on the same address), `heap_grow_fault` (fault injection after 2 pages: end
  unchanged, pages unmapped and given back, the next attempt grows), `spawn_oom` and `debug_write_oom`
  (an injected allocation failure gives an error, not a halt, and the next attempt succeeds). Checked
  against the old code: `map_new_smp` fails with 4 cores (quota: 4 winners, 64 pages against the limit
  56; rollback: the other thread's page disappeared), `heap_grow_fault` fails, and `debug_write_oom`
  halts the kernel (panic in `alloc`).
- **Fault injection in the heap** for self-tests: `fail_next_grow_after` and `fail_next_alloc(size,
  cpu)`. Off by default; costs one atomic load per allocation.
