### Review finding DOS-034
- **DOS-034:** when `mem_map` could not create an intermediate page table (out of memory),
  `MapError::OutOfMemory` became the error code `INVALID_ARGUMENT`. Now `NO_MEMORY`, like every other
  out-of-memory case in `mem_map`. Review of the other system calls: nothing else translates a mapping
  error (`mem_unmap` creates no tables, `thread_create` maps nothing).
- **Test:** self-test `mem_map_table_oom` (48 self-tests): a ring 3 program maps at an address that
  needs new intermediate tables while a failure is injected (only in user address space tables, once)
  and must get `NO_MEMORY`, nothing left at the address, and succeed when the failure is gone. Fails
  with the old translation.
