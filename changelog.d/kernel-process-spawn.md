### User-space process creation (ADR-0030, ABI 0.26)

- New syscalls `process_spawn` (37) and `process_ctl` (38), and capability
  kinds `spawner` (8) and `process` (9). A holder of a spawner starts a
  static ELF from a memory object with up to 16 explicit grants, each
  derived under its own capability (subset rights, revocable). The kernel
  checks a private copy of the ELF header and program header table, then
  copies the segments into the child's own pages.
- The parent gets a `process` capability: status, kill, and a notification
  bound to the child's full end. `KILL_ON_CLOSE` ends the child when the
  last capability to its handle closes.
- Each spawner object admits a fixed number of live children; a unit
  returns only after the child's threads are gone and its capabilities
  closed. Spawned processes are always named `spawned`, so no caller can
  pose as a program the kernel recognizes by name.
- No program gets a spawner yet; the user-space shell (next step of moving
  the shell out of the kernel) is the first. ELF parsing is split into
  `elf::header` and `elf::layout` (same checks, same codes).
- New self-test `process_spawn` (72 self-tests): `elftest` as a parent
  checks a full start and exit, grant refusals (more rights, a
  non-transferable spawner, duplicate names), bad images and arguments,
  kill, `KILL_ON_CLOSE` with a derived copy, and budget exhaustion and
  return, with no leaked threads, frames or capability nodes.
- Size: release kernel 532 -> 540 KiB (over the soft 512 KiB limit, under
  the hard 640). This is the API the shell move needs; moving the shell
  and its translations out afterwards is expected to save about 70-80 KiB.
