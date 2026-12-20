### Review finding DOS-188: relocated pointer tables are read-only after boot
- The linker script gives `.data.rel.ro`, `.got` and `.dynamic` their own page-aligned
  segment (`relro`) ahead of `.data`. Before, `.data.*` also swallowed `.data.rel.ro.*`, so
  ~24 KiB of relocated pointers (ISR and IRQ tables, the thread trampoline address, vtables,
  panic locations) stayed writable for the kernel's lifetime.
- Limine still writes this range once when it applies the KASLR relocations; `paging::init`
  then maps it read-only and non-executable, like RELRO in ordinary programs, and checks every
  page before switching tables.
- Self-test `sections` checks that the range holds `.data.rel.ro`, that its relocation was
  applied and that every page is read-only. New QEMU cases `crash-relro` (self-test kernel) and
  `release-crash-relro` (shipped kernel) write to it and pass only on a write-to-read-only page
  fault. The shell's `crash` also takes `relro`.
- Size: release kernel 528 -> 532 KiB (one page of alignment padding), still over the soft
  limit of 512 KiB as before this change. `data_kib` in the budget now counts only `.data`
  (7 KiB); the relocated data moved out of it.
