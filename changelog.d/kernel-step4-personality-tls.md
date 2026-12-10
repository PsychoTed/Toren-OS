### 0.4 step 4 A: personality per process and FS/GS base per thread (ABI 0.2)
- **Personality per process** (ADR-0017 requirement 1): `process::Personality` (Native = 0, Linux = 1
  reserved) is set in `process::spawn` and never changed. The scheduler sets a per-CPU table before
  every switch to a user thread, and the syscall path reads it without a lock. Anything but Native
  gets `NOT_SUPPORTED` on every call (no Linux table yet); an unknown number creates no process.
- **ABI 0.2: syscall 9 `thread_set_base(which, value)`** (ADR-0017 requirement 6): FS or GS base for
  the calling thread, only in the user half (DOS-029: the exception stub decides `swapgs` by the sign
  of the GS base). The values are saved per thread and loaded by the scheduler (`FS_BASE`,
  `KERNEL_GS_BASE`); a new thread starts at 0. `abi_version` returns 0.2.
- **GDT:** slot 0x18 reserved (empty) for 32-bit user code, so user data is now at 0x20, 64-bit code
  at 0x28 and the TSS at 0x30, and the `sysret` base is 0x18 (ADR-0017 requirement 6). The TSS
  entry's index is computed from the selector (was hard-coded).
- **Tests (50 self-tests):** `user_tls` (once per CPU and once unpinned: set and read via
  `fs:`/`gs:`, four invalid values refused without change, a new thread starts at 0 and sets its
  own, the bases survive `yield` and interrupts; and an exception with a user GS base),
  `personality` (Linux processes on two CPUs get `NOT_SUPPORTED` on `exit`, `abi_version`,
  `thread_set_base` and `yield` while native programs on the same CPUs work; unknown number
  refused), and `user-cs32` in `user_faults` (selector 0x1b raises #GP). Without the per-CPU
  personality or without loading the bases on switch, `personality` and `user_tls` fail
  (checked).
- **Found on the way:** test mode counted `USER_FAULT` and warnings in the event log, which holds
  only the latest 32 events; with 16 CPUs the self-test produces more, so a warning could be
  evicted unnoticed. Now `event::count(id)` keeps never-evicted counters per id (all, warning or
  higher), and the event check and `test_events` use them.
- **Found on the way:** `user_mem` failed once in three in `ap-alloc-fail` (`Exited(31)`): the
  program waited for its new thread for at most 2000 `yield`s, and a `yield` can return at once, so
  the wait depended on host load. Now the program (and `user_tls`) waits on the clock
  (`clock_get`), at most 10 s.
- **Size:** the kernel is 304 KiB (main: 296), over the soft limit of 300 KiB (hard 384). Growth since 0.3 is mostly self-tests, which are built into the
  kernel; the features themselves are small (one table per CPU, two MSR writes per switch, one
  syscall). Nothing was removed or simplified to stay under the limit.
