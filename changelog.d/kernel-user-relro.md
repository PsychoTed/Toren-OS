### Read-only pointer tables in programs (DOS-234, #675)

- The pointer tables that a program relocates at start (`.data.rel.ro`, `.got`) are read-only before its own code runs, so a memory bug can no longer overwrite them. Address randomization (DOS-228) had made them writable.
- New system call `mem_read_only` (48, ABI 0.44): takes write access away from pages of the process itself. It can only remove access, never add it.
- `user/check-elf.py` requires a read-only-after-relocation range with pages of its own. Self-test `user_relro` (81 in total).
