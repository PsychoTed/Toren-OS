# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com). Versions follow
the roadmap in [docs/ROADMAP.md](docs/ROADMAP.md). ABI changes are marked specifically (see docs/ABI.md).

New entries are not written here but as fragments in [changelog.d/](changelog.d/README.md); they are collected
under a version heading at each release (`tools/changelog.sh release`).

## [Unreleased]

### Diagnostics: unexpected exceptions in CI
- `ap-alloc-fail` has failed a few times in CI (never locally): QEMU code 0 (probably triple fault)
  and once a page fault in the kernel at `rip=0x2` (address 0) immediately after boot. In test mode,
  the exception handler now prints all registers, CR3, APIC-ID (via CPUID) and the handler's own address (giving
  the KASLR offset) as `TEST: exception_regs`, and `tests/run.sh` displays them for failed cases.
  The cause has not been found yet.

### Audit finding DOS-030
- **DOS-030:** two threads calling `thread_exit` simultaneously could both read "2 threads", both skip
  the exit and leave the process with 0 threads but without a status (`wait` never returned). Now
  the decrement itself (compare-exchange) determines who is last, and the last one sets `Exited(0)` *before*
  the counter reaches 0. `finish` is first-come, first-served, so an earlier status (`exit` with code, fault in
  the program) is preserved. All exit paths (`thread_exit`, `exit`, `check_killed`, `user_fault`) go through
  the same function.
- **Test:** self-test `thread_exit_race` (41 self-tests): 16 rounds with up to 8 processes, each
  with four threads calling `thread_exit` simultaneously after a shared flag. With the old code
  the test failed in 2 out of 3 runs with 4 cores.
- **Discovered along the way (not fixed here):** a *pinned* thread can be starved out by unpinned threads that
  spin, because the scheduler's round robin has a shared cursor for all cores. The test therefore does not pin
  the processes. Will be fixed in a separate PR.

### DFS: audit findings DFS-004–006
- **DFS-004:** `Pool::rewind` recalculates the mount mode before anything is changed. The mode becomes the
  strictest of the target's and the newest superblock's, so a rewind never grants write access to a
  pool written by newer code. Additionally (found during the work): a superblock with unknown
  incompat features was counted as damaged, so mounting could pick an older one and overwrite
  the newer code's transaction. Now `SlotContent::Unsupported`: newest → no mount, older →
  read-only. The policy is stated in DFS_FORMAT.md.
- **DFS-005:** two valid, different superblocks for the same txg are never selected (previously the one
  read first won). The number is counted as seen, and `OpenReport::conflicting_txgs` reports it.
- **DFS-006:** `Tree::commit` checks write access before anything is written. Repair on read is done only
  on a writable pool. An error after writes have started renders the pool failed. Writing to
  the device goes only through `Pool::device_mut`, which checks write access; `Pool::device` is
  replaced by `read`, `device_mut` and `device_ref`.

### DFS: CoW B-tree (step 5)
- `dfs::tree::Tree`: B-tree (key `u64`, value ≤ 1,024 bytes) with copy-on-write, Merkle
  checksums and two copies of each node, far apart. Modified nodes are written once per
  transaction. The tree node format is in DFS_FORMAT.md.
- Reading repairs a damaged copy. Mounting verifies the entire latest tree and if necessary falls
  back to the latest intact transaction (`Pool::rewind`); the next transaction always gets a higher
  number than all those seen (`Pool::next_txg`).
- The allocator builds itself at mount from all trees in the ring, and TRIM occurs after
  the delay.
- Write amplification measured and with budget in the tests (DFS.md): 455x with one change per
  transaction, 22x with 1,000. Honestly poor for small random entries; therefore batching and later
  intent log.
- Tests (`dfs/tests/tree.rs`, 8 tests): model, deep tree, power loss at every call with TRIM,
  repair and rewind, every transaction in the ring mountable after TRIM (with all discard modes,
  DFS-002), write error in the middle of commit (DFS-003), write amplification.

### Audit findings DOS-026–029
- **DOS-026:** `JitBlock::write` takes `&mut self`. Overlapping concurrent writes were already unreachable
  from safe code (the block is `!Sync`), but protection now rests on the borrowing rules instead of a
  flag. The contract for concurrent writing and execution is in MEMORY.md. Three new
  compile checks (`jit_sync`, `jit_write_shared`, `jit_write_aliased`).
- **DOS-027:** `process::check_image` checks the entire image before anything is allocated: checked
  `pages * PAGE_SIZE` and `vaddr + size`, the entire segment in the user half, no overlaps between
  segments or with the stack *and its guard page* (otherwise a segment directly below the stack could remove
  the guard), at most 16 segments and `MAX_PAGES_PER_PROCESS` pages in total (the limit previously applied
  only to `mem_map`), and W+X is rejected already here. New errors: `BadRange`, `Overlap`, `TooLarge`.
- **DOS-028:** the entry point must lie in an executable segment (thus canonical and in
  the user half) before the process is created; otherwise `BadEntry`. Self-test `user_image` (36 cases plus
  `spawn` with invalid images without memory being taken or threads created).
- **DOS-029:** CR4.FSGSBASE is explicitly disabled on each core in `user::init_cpu` and
  checked immediately (new bug code 11 `fsgsbase_enabled`). Self-test `fsgsbase`: the bit is read on each
  core by a thread running there, and `rdgsbase` in ring 3 raises #UD on each core.
- **`.gitattributes`:** shell scripts are always checked out with LF (`*.sh text eol=lf`), so that `make test`
  works from a Windows clone.
- **Tests:** 40 self-tests.
- **Size:** kernel 256 → 268 KiB (soft 300): mostly the new self-tests (36 image cases, programs
  and checks per core); the checks themselves in `check_image` and `init_cpu` are small.
### 0.4 step 3: ABI v0, syscalls with pointers, memory and threads
- **Syscalls 3–8** (ABI 0.1, docs/ABI.md): `debug_write`, `mem_map`, `mem_unmap`,
  `thread_create`, `clock_get` (TSC, monotonic across cores) and the new `thread_exit`.
- **User pointers** are copied via the space's lock and HHDM (`copy_from_user`/`copy_to_user`), never with
  `stac`: SMAP is enabled at all times. Invalid pointers return `INVALID_ARGUMENT` (MEMORY.md).
- **`mem_map`** provides zeroed memory at fixed addresses, all or nothing, W^X (`WX_VIOLATION`), at most
  64 MiB per process.
- **Threads in processes:** at most 16 per process; `exit` terminates all threads (the others at the next
  syscall or interrupt in user mode).
- **Tests:** 38 self-tests (`user_io`, `user_mem`).
- **Size:** kernel 252 → 256 KiB, right on the old hard limit. **Budget revised**
  (John's decision): `kernel_kib` soft 300, hard 384 KiB (was 230/256). RAM limits unchanged.

### Fixed: two intermittent CI failures
- **`sched::reap` decremented `REAPING` before the reaped thread was dropped.** If the thread held the last
  `Arc<Process>`, the address space (pages and page tables) was freed only afterward, so `wait_threads` on
  another core could measure memory too early: self-test `user_smp` failed occasionally (seen in
  `ap-alloc-fail`). The thread is now dropped before the counter goes down. Confirmed by widening the window:
  with the old order `user_smp`, `user_mode`, `user_mem` and `address_space_smp` fail
  every time, with the new one none do.
- **Self-test `shootdown_stall` required that less than 5 ms elapsed between two lines.** In QEMU
  the virtual core can stall longer than that when the host is loaded, so the test failed occasionally
  (seen in `selftest-bios-qemu64` locally). `Stall` is now tested with a mock clock (exact at
  the limit and one step before, changed mask counts as progress), and with a real clock only in the direction
  that a delay cannot falsify. The actual timeout for shootdown is unchanged.
- **Diagnostics for the third failure** (`ap-alloc-fail` occasionally exits with QEMU code 0 after 3–4 s, only
  in CI and there only in `pull_request` runs so far; 97 local runs under load passed):
  `tests/run.sh` saves QEMU's `-d cpu_reset,guest_errors` and prints the end of
  the serial console and the QEMU log in the output when a case exits without a test result. The cause has not
  been found yet; no retries or changed timeouts.

### Documentation: real-time and audio (ADR-0018)
- **ADR-0018:** professional low-latency audio is a long-term architectural goal. The kernel must not
  make it impossible: scheduling classes with real-time as a capability and ceiling limit, priority inheritance,
  locked memory, high-resolution timers, affinity, bounded time with interrupts disabled, shared buffers
  without copying and latency limits for idle states. Latency is measured in worst case, jitter and missed
  deadlines.
- **Roadmap:** real-time primitives in 0.5 (classes, priority inheritance) and 0.6 (timers, affinity, locked
  memory), new 0.13 (USB) and 0.14 (audio: audio service, USB Audio Class 2, MIDI), ASIO bridge for Wine
  under "later", and a section with investigations (GPU before 0.12, audio before 0.14).
- ARCHITECTURE.md has a short real-time section. No code.

### DFS: space allocation (step 4)
- `dfs::space::Allocator`: contiguous extents, next-fit (blocks written together end up
  in sequence: sequential writes and less fragmentation), coalescing of free extents.
- No free-space map on disk: the allocator is built at mount from what is reachable
  from the ring's superblocks (`from_reachable`), new section "Free space" in DFS_FORMAT.md.
- **Delayed reuse:** freed blocks are reused only after 32 committed transactions,
  so that mounting can safely fall back to an older transaction (the requirement from step 3).
