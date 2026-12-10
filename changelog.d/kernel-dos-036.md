### DOS-036: AP IST stacks without a heap allocation
- **Finding:** `start_aps` kept the IST stacks of each AP in a `Vec::with_capacity`, which has no
  failure path (an out-of-memory heap would abort the boot), and the fault injection in the
  `ap-alloc-fail` case came after it, so the green test did not cover it.
- **Fix:** the stacks are held in a fixed `[Option<KernelStack>; IST_COUNT]` array. Bringing up an
  AP allocates nothing from the heap, and the only failure path left (a stack allocation) gives
  back what was allocated and parks the CPU, as before. Not related to the triple fault seen in
  `ap-alloc-fail`.
