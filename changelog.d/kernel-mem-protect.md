### Programs can change access to their memory (`mem_protect`)

- New system call `mem_protect` (50, ABI 0.48): changes pages from `mem_map` between no access, read, and read and write. The contents stay. It cannot make memory executable, and cannot undo `mem_read_only`.
- Linux programs get what they ask for with `mprotect`: guard pages in memory that was in use, and read-only memory that becomes writable again. Before, the first was only remembered and the second refused.
- `mem_read_only` on many pages has interrupts off for 64 pages at a time, as `mem_unmap`.
- Self-tests `mem_protect` and `user_protect` (84 in total).
