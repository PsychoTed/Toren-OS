### Linux programs can be copied while they run

- New system call `process_clone` (57, ABI 0.58, ADR-0050), only for the runtime of a Linux program: a new process with the caller's memory. The two share each page until one of them writes to it. Both pay for the page, and the memory for later copies is promised at the start, so a write never fails. This is the kernel's part of `fork`; Linux programs cannot use it until the service for what they share exists.
- The copy gets only the capabilities that the caller lists. The right to make copies is a `spawner` capability with only `EXECUTE`, with a budget for each shell.
- Only the CPUs that run the program are interrupted when a shared page is replaced.
- Self-tests: `copy`, `copy_limits`, `copy_smp`, `user_copy`.
