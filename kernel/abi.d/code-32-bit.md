A Linux program can run 32-bit code: `thread_set_base` (9) has `which` 3, and `thread_upcall` (56) writes 22 words, with CS and SS of 32-bit code before the cause (ADR-0017).
