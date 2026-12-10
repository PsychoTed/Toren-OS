# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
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
- **TRIM:** released blocks go through a TRIM queue and become allocatable only once the queue has been drained.
- `Extent` cannot be copied or created outside the allocator; freeing pointers from disk
  is checked against the allocator's state (double free is rejected).
- Tests (`dfs/tests/space.rs`, 7 tests) against a model with a per-block state.

### DFS: audit findings DFS-001–003
- **DFS-001:** a block pointer's two copies must not overlap on the same device. Previously only
  the start blocks were compared, so 100–103 and 102–105 were accepted. Now the entire intervals
  `[block, block + ceil(psize/4096))` are compared, the end is calculated with checked arithmetic, and the rule is
  frozen in DFS_FORMAT.md. Tested exhaustively against a set model (1–5 blocks, all start pairs in a
  window): partial, full and adjacent (allowed), as well as overflow at `u64::MAX`.
- **DFS-002:** `CrashDevice` modeled discard only as zeroes. Now `DiscardMode`
  (Zeroes/Keep/Random/Any, default Any) with seeded garbage. The model test runs in all modes.
- **DFS-003:** `FaultDevice::fail_writes_partial` lets the blocks before the failing one land before
  `IoError::Medium`. New pool test: partial failure on every label and ring block during `create` over
  an old pool never produces a mix.

### Documentation: Linux personality and ABI requirements (ADR-0017)
- **ADR-0017:** three layers for programs (minimal kernel; native programs via mlibc and own Rust
  `std` target; unmodified Linux programs via a per-process personality). Translation runs in
  the program's own process, not with an IPC hop per call.
- **Ten requirements:** per-process personality, upcalls with security contract (validated context, own
  stack, nesting ceiling, interrupted calls, queues), wait primitives with wait-on-multiple, time page, memory objects
  with cloning and sharing, thread state (FS/GS via syscalls, XSAVE, 32-bit slot in the GDT), one
  unified wait call, on-demand activation, measurement before fast paths in the kernel (with a planned
  performance suite) and unchanged security model for Linux programs.
- **FSGSBASE remains disabled** until `swapgs` handling is safe with user-controlled GS base (DOS-029).
- **Licensing policy** for compatibility work and **GPU strategy are kept open** until a separate
  investigation before 0.12. ABI.md and COMPATIBILITY.md reference the ADR. No code and no change
  to the roadmap.

### DFS: pool, transactions and mounting (step 3)
- `dfs::pool::Pool`: create, mount and commit transactions according to the new section "Create,
  mount and commit" in DFS_FORMAT.md. Mounting tolerates a damaged label, an entire damaged ring,
  corrupted and foreign superblocks, and reports what was damaged (`OpenReport`).
- After a write error the pool refuses further writes until remounted (`PoolError::Failed`).
- `create` zeroes the labels first, so that an interruption never exposes an older transaction from
  a previous pool on the same device (found by the new test).
- `BlockDevice` also applies to `&mut T`, so that a pool can borrow a device.
- Tests (`dfs/tests/pool.rs`, 10 tests): power loss at every call in a workload with 40
  transactions, interruption during recovery, `create` over an old pool, fault injection.
- Known requirement for allocation: freed blocks must not be reused as long as the ring can return
  a transaction pointing to them (documented in `pool.rs`).

### 0.4 step 2: user mode (ring 3) and syscalls
- **Programs in ring 3.** `process::spawn` creates address space, copies the program, maps a stack and
  starts a thread that jumps to user mode. The process is held by the thread in the scheduler, so no
  owned value remains on the kernel stack. (Fixed in the bargain: a thread that never returned leaked its
  start box, 16 bytes, because the box was dropped only after the call.)
- **Syscalls with `syscall`/`sysret`** (ABI 0.1): `abi_version`, `exit`, `yield`; unknown number returns
  `NOT_SUPPORTED`. `SFMASK` clears IF, TF, DF, AC, NT, IOPL and RF. A return address outside
  the user half terminates the process instead of `sysret` (CVE-2012-0217). RFLAGS is cleared of IOPL,
  NT, RF and VM before returning.
- **`swapgs` on all paths** into and out of ring 3, with `lfence` against speculation (CVE-2019-1125).
  The exception stub decides by the GS base itself, so even an exception in the window around `swapgs` gets
  the right base.
- **Per-core TSS with `rsp0`** (set by the scheduler before every thread switch) and **dedicated IST stacks
  for NMI and machine check** in addition to double fault (DOS-025). GDT with user segments.
- **Faults in programs do not halt the kernel:** exceptions in ring 3 terminate the process and log the new
  event `USER_FAULT` (id 10, field key `pid` = 20). Gates in the IDT have DPL 0 and the TSS has no
  I/O bitmap.
- **Floating-point and SIMD disabled in user mode** until state is saved per thread (otherwise a
  program could read another's registers).
- **SMEP/SMAP** verified: new explanations `user_access` and `user_exec` for page faults when the kernel touches
  user memory, and crash cases `smap` and `smep`.
- **Tests:** 36 self-tests (five new: `ist_stacks`, `user_mode`, `user_preempt`, `user_faults`,
  `user_smp`), 27 QEMU cases (`crash-smap`, `crash-smep`). The leak check now waits until the BSP's
  idle thread has started (its start box is dropped then).
- **Size:** kernel 240 → 252 KiB (soft 230, hard 256): GDT/TSS handling, syscall entry and
  exit, processes and the test programs. RAM per extra core 32 → 66 KiB: two new IST stacks of
  16 KiB each (NMI and machine check), as required by DOS-025. The next step (syscalls with pointers) exceeds
  256 KiB; at that point a documented budget revision is proposed according to the principle in TESTING.md.
- **The budget principle** in TESTING.md now mentions performance explicitly: the budget must never justify
  sacrificing system speed.

### DFS: block devices and simulated power losses (step 2)
- `dfs::dev`: the `BlockDevice` interface with an explicit, weak contract (durable only
  after flush, arbitrary ordering between flushes, torn sectors, unspecified content after TRIM),
  `MemDevice` in RAM and `CountingDevice` which counts I/O and write amplification (in thousandths).
- `dfs::dev::sim`: `CrashDevice` (write cache, power loss at chosen call, images with arbitrary
  ordering and torn sectors), `FaultDevice` (read errors, write errors, silent bit flips) and `SimRng`
  (deterministic, for tests only).
- Tests (`dfs/tests/dev.rs`, 11 tests): same contract for all devices, the simulator against an
  independent model with randomized workloads and interruptions, and requirement that every allowed version and
  torn blocks actually occur. TESTING.md describes the simulation.

### 0.4 step 1: per-process address spaces
- **Dedicated user half per process** (`mm::addrspace::AddressSpace`, `arch::paging::UserTables`): own
  page tables for PML4 0–255 that own their pages and tables and return everything when the last
  `Arc` is dropped. W^X, addresses only in `0x1_0000..USER_END`, user pages never global.
- **`translate` redesigned (the DOS-014 assumption):** the kernel's `translate` still reads lock-free,
  but only the kernel half, whose tables are never freed. The user half is accessed only with the space's lock.
- **Frozen kernel half:** all PML4 entries in the kernel half are created at boot and never change, so every
  space's copy remains valid forever. New error code `MapError::KernelSlotMissing`. +8 KiB RAM (the JIT views'
  tables are created immediately).
- **The scheduler switches CR3** when a thread in another space takes over (`sched::spawn_in`). The space
  is marked active on the core before the switch and left after, and `Drop` halts the kernel
  (`address_space_active`) if any core still has it loaded.
- **Tests:** self-tests `address_space` and `address_space_smp` (31 self-tests with `shootdown_stall`).
- **Size:** kernel 232 → 240 KiB (soft 230, hard 256), idle RAM +8 KiB.

### DFS: disk format v0 and the `dfs/` library (first step)
- New standalone crate `dfs/` (`no_std` + `alloc`, `std` mode for tests), completely without `unsafe`
  (`#![forbid(unsafe_code)]`). Not part of the kernel yet (integration in 0.8, ADR-0010).
- **Disk format v0.1 (draft, not frozen)** specified byte for byte in `docs/DFS_FORMAT.md`:
  device layout with two copies at opposite ends, label, superblock ring (32 slots × 2),
  128-byte block pointer with fields for encryption (`key_gen`, salt, nonce, tag), compression and
  two copies. Metadata without a second copy is rejected already in the format. The salt resides in each pointer
  (open question in DFS.md answered).
- Decoding checks magic value, checksum (SHA-384, RustCrypto `sha2` 0.11), version,
  reserved fields and all rules, and cannot panic. The encoder refuses to write invalid superblocks.
- Tests: field positions, all bit flips, reserved fields, rules and randomized inputs
  (`dfs/tests/format.rs`, 23 tests). New CI job `dfs` alongside the kernel's.
- DFS.md: new section on flash wear and fragmentation on hard drives (write amplification must
  be measured with a budget, TRIM, transaction groups, defragmentation only on rotational devices).
- Audit findings for DFS are numbered DFS-NNN, the kernel's DOS-NNN (CONTRIBUTING.md).
- New dependencies (only in `dfs/`, all MIT OR Apache-2.0): `sha2` with `digest`, `block-buffer`,
  `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cfg-if`. Only for tests: `proptest`.

### Fix: false timeout for TLB shootdown in CI (main red after #21)
- **Cause 1, the timeout counted waiting instead of stalling.** A core waiting for its
  turn in the shootdown queue had 2 s in total. With 16 cores doing shootdowns simultaneously (self-test
  `paging_smp`) and a lock that is not fair, its turn could take longer than that even though all cores
  responded, and then the system halted and blamed cores that did nothing wrong. Reproduced locally with
  `-smp 20` on a single host core (`taskset -c 0`): failed every time. Now the timeout restarts
  when the queue advances (new request) or someone acknowledges. The error path is unchanged: if completely
  stalled for 2 s the kernel halts with `tlb_shootdown_timeout`, and `unmap` never returns without all
  acknowledgments.
- **Cause 2, the TSC measurement could be too low.** QEMU's PIT counts from when the value is loaded, not from
  the gate, and TSC was read only after loading. If the virtual core did not get to run right there,
  TSC ticks per ms became too few, and all timeouts (shootdown 2 s, panic halt 100 ms) shorter in
  reality. That explains the CI run where not a single core managed to acknowledge the panic NMI
  (`stopped=0`): 100 ms was in practice much shorter. Now TSC and the APIC timer are started before the PIT,
  so an interruption can only make the measurement larger, and the smallest of three measurements applies.
- **Test:** self-test `shootdown_stall` (29 self-tests): a state that changes never triggers a halt,
  one that stalls triggers a halt after the timeout but not before. `crash-tlb-timeout` shows as before
  that a core that never responds halts the system.

### Fixes after audit of 0.3: SMP robustness (DOS-020, DOS-021, DOS-023, DOS-024)
- **TLB shootdown without migration between cores** (DOS-020): `unmap` and `tlb_shootdown` keep interrupts
  disabled from the removal and local invalidation until the last acknowledgment. Previously a
  thread could be migrated between its own `invlpg` and the shootdown, leaving the first core neither
  invalidated nor sent an IPI. `poll` reads, invalidates and acknowledges without interrupts. Check that
  the operation ended on the same core (`shootdown_migrated`).
- **Panic with multiple cores** (DOS-021): one core is chosen atomically and stops the others with directed NMIs.
  The console's lock is broken only if all other cores have confirmed they have stopped; otherwise the error is written
  only to the serial port, lock-free. Panic on another core simultaneously stops it silently, panic during panic
  writes one line and halts. Event and test mode before the console, and neither waits
  indefinitely on a lock.
- **Failed startup of a core** (DOS-023): stacks are allocated before `cpu::register`. On failure they are
  returned, the core is parked and its index goes to the next core, instead of parking all subsequent
  cores.
- **Timeout for TLB shootdown** (DOS-024): 2 s, measured with TSC (calibrated against PIT together with
  the APIC timer), also to be allowed to send. Afterward controlled halt `tlb_shootdown_timeout` with
  the cores that did not respond. Never continues, so the page is never freed. A halted core is
  no longer counted and acknowledges what is waiting.
- **Tests:** `crash-panic-smp` (BIOS and UEFI), `crash-tlb-timeout`, `ap-alloc-fail` and
  the `boot_stacks` check in every run (25 cases). `tests/run.sh` crashed locally (`set -u`) when a
  value exceeded the soft limit: fixed.
- **Size: over the soft limit.** Kernel 220 → 232 KiB (soft 230, hard 256). Justification: the error path
  on panic now exists in two forms (console and lock-free serial port), NMI stop, timeouts with TSC and three
  new crash/fault-injection cases in the same kernel being tested. None of it can be removed without
  losing the guarantees above. The budget is not raised.

### Fixes after audit of 0.3: safe interfaces (DOS-016 to DOS-019, DOS-022)
- **Ownership of JIT blocks** (DOS-016): `JitBlock` has private fields and is created only by `jit::alloc`.
  Safe code can no longer forge a block and make `write` or `free` write into, unmap
  or free memory that the block does not own. The block is freed when dropped (`Drop`), cannot be
  copied and is neither `Send` nor `Sync`. Freeing removes the executable view first and waits
  for TLB shootdown before returning the page. Access via `rw_addr`, `rx_ptr`, `len` and `write`.
- **`map_phys` returns `Result`** (DOS-017) and checks existing mappings: same physical
  page, exact same cache mode, never executable, at least the requested permissions. The entire range
  is checked before anything is changed, and on error the pages the call had mapped so far are unmapped again. ACPI
  skips tables that cannot be mapped; LAPIC and I/O APIC halt with a clear message.
  New error codes in `MapError`: `Conflict`, `InvalidRange`, `InvalidFlags`. New `paging::mapping`.
- **Boot page tables** (DOS-018): a failure in a mandatory mapping (kernel sections,
  HHDM) halts boot with `boot_map_failed`, range, address and error, before CR3 is switched. Only an
  edge page that already points to the same physical address counts as allowed overlap. Every page in
  the kernel's sections is checked against the new tables before the switch.
- **Context switch interrupt state** (DOS-019): `sync::save`, `sync::restore` and `IrqSaved::FRESH` are
  gone. Instead `unsafe fn save_for_switch`, `restore_after_switch` and `reset_for_new_thread`
  with explicit preconditions, used only by the scheduler. `IrqSaved` cannot be created or
  copied outside `sync`. Calling with interrupts enabled halts the kernel (`switch_state_misuse`).
- **Bootloader memory** (DOS-022): `frame::add_free` is removed. Only pages that the memory map
  calls bootloader reclaimable memory are marked at boot and can be reclaimed, once, via
  `unsafe fn frame::reclaim_bootloader`. The kernel and allocator metadata can never end up in the free
  lists. `mm::reclaim_bootloader` is also `unsafe`.
- **Tests:** new `tests/compile_fail.sh` (16 compile checks, first in `make test`), self-tests
  `jit_ownership` and `map_phys` (with fault injection), test cases `crash-switch-state`, `boot-map-fail`
  and `boot-map-fail-uefi` (21 cases, 28 self-tests). `reclaim` checks the marking.
- **Size:** kernel 216 → 220 KiB (the checks and error paths), idle RAM unchanged.

## [0.3] – 2026-12-09

Summary: multiple cores (SMP, up to 16) with kernel threads and scheduler, automated
QEMU tests in CI (18 cases, 26 self-tests), resource budget and metric history, slab caches,
reclaiming bootloader memory, event codes and `--json`. Kernel 336 → 216 KiB, idle RAM
1,244 → 1,264 KiB. Audit findings DOS-001 to DOS-015 are resolved. Details below, step by step.

### Document: hardware portability
- New `docs/HARDWARE_PORTABILITY.md`: twelve assumptions about hardware that the code must not bake
  in (identical cores, identical memory cost, coherent DMA, physical address = DMA address, interrupts to CPU 0,
  periodic ticks, synchronous TSC, ACPI only, UEFI only, x86 memory model, scheduler controls power),
  with current status, interface direction and where on the roadmap it belongs. Division of responsibility
  between the kernel and the drivers' runtime library, sequence when a driver crashes (revoke,
  silence the device, close the IOMMU domain, then reuse; quarantine without IOMMU), and AML interpreter in
  user mode. Linked from ARCHITECTURE.md, README and CAPABILITIES.md. No code and no
  change to the roadmap.

### Fixes after review of PR #14 (DOS-014, DOS-015)
- **Page tables are memory-safe with multiple cores** (DOS-014): `table() -> &'static mut [u64; 512]`
  is gone. Entries are accessed as `&[AtomicU64; 512]`, so no `&mut` is created and concurrent reads and
  writes (including the CPU's own A/D bits) are atomic. `map`/`unmap` under lock, new
  intermediate tables published with `Release` after zeroing, removal with `swap`. `translate`
  reads lock-free, which is sound because tables are never freed (documented as a precondition).
  `audit` walks the tables with the lock held for a consistent view, but allocates only without the lock:
  the buffer is reserved first and the walk is retried if it is not enough (no lock-ordering conflict
  with the heap).
- **Bootloader memory is not reclaimed when a parked core remains in it** (DOS-015, option B):
  parked cores are no longer counted as free from the bootloader, and a parked core prevents
  reclamation (warning in `MEMORY_RECLAIMED`). Started APs are counted free only after their own GDT and
  IDT, not before.
- `audit` responds to other cores' TLB shootdowns while walking the tables with the lock held.
  Without that every `unmap` waited for the entire audit; with 16 cores on a slow CI machine the
  self-test took over a minute and hit the timeout.
- New self-test `paging_smp`: all cores map, read via, look up and unmap pages in the same
  table simultaneously, look up a neighbor's page, and the main thread runs the W^X audit in parallel; plus
  audit with buffer 1 which must give the same answer (26 tests).
- New test case `parked-bios-smp20` (20 cores, run every time): 16 started, 4 parked,
  no bootloader memory reclaimed, the two warnings logged. Self-test `reclaim` checks
  both cases (18 cases).
- Size: 212 → 216 KiB loaded (code +2 KiB: the self-test and the test case, the audit's retry;
  the rest is page rounding).

### Core identity and topology prepared (0.3, step 7)
- `kernel/src/cpu.rs`: `CpuInfo` per core with internal index, hardware id (64 bits, APIC-ID now,
  MPIDR on AArch64), socket, core, SMT thread, L2 and LLC domain, NUMA node and capacity. Topology
  is `None` (unknown) and capacity 1024 until populated. Written once by BSP before the core
  is started and read thereafter without lock (Release/Acquire). Scheduler is unchanged.
- APIC-ID moved from `arch::smp::PerCpu` to `CpuInfo`. `cpu` shows hardware id, capacity and
  LLC domain; `cpu --json` has `hw_id` (replaces `apic_id`), `capacity` and the topology fields (`null`).
- New self-test `cpu_info` (25 tests).
- ARCHITECTURE.md: principle for the memory model (common code never assumes x86 TSO, `unsafe` is
  not a shortcut), the split CpuInfo / CPU-local / scheduling, and the phases symmetric SMP,
  topology, cache-, capacity- and energy-aware scheduling. The roadmap is unchanged.
- The table of synchronization rules was broken by a blank line: fixed.

### Metric history (0.3, step 6)
- `tests/metrics.tsv`: kernel resource metrics per PR or version, checked in so that slow growth
  is visible (CI artifacts expire after 30 days). Reconstructed retroactively from 0.2.1 to PR #14:
  each merge commit built and tested, measured with the same script.
- `make metrics` shows progression per metric (value, delta, bar, total change),
  `make metrics-add LABEL=...` appends the latest measurement. CI reminds (`::notice`) if size
  differs from the last row, but does not fail.
- Measurement is extracted into `tests/measure.sh`, used by both the budget and the history.

### Multiple cores (0.3, step 5)
- **SMP:** all cores are started (up to 16) via Limine, with own GDT/TSS, IST stack, LAPIC timer and
  per-CPU data (GS base). Excess cores are parked and never started (DOS-012). New event
  `SMP_STARTED` (9), new field keys `cpus` (18) and `expected` (19). Warning if fewer cores
  started than existed.
- **The scheduler is shared between cores** (DOS-003): `static mut SCHED` is replaced by a spinlock that
  is always acquired with local interrupts disabled and held across the thread switch, plus per-core current and
  previous thread. One idle thread per core. A stack is freed only when the thread is dead, not running
  (`on_cpu`) and no core points to it (double-checked with a counter that must be 0).
- **Bootloader memory is reclaimed only when all APs have left it.** If a core did not make it before
  the timeout (1 s), the memory is kept and `MEMORY_RECLAIMED` becomes a warning with 0 KiB. Startup wait
  compares against the number of started cores, not `ONLINE` (an AP that had left the bootloader but not yet
  incremented `ONLINE` caused the wait to end too early; seen under UEFI with `-cpu qemu64`).
  Self-test `bad_event` now shows the fields, so a CI failure can be understood without rerunning.
- **TLB shootdown** via IPI when a mapping is removed. Cores spinning on a lock still respond.
- **`sti; nop`** instead of `sti` when locks are released: with `sti; ret` timer interrupts almost
  never got a slot in QEMU and the stress test took 70–140 s instead of 4 s.
- Scheduler searches only scan used slots, and per-CPU lock counters have one
  cache line each (no false sharing).
- `JitBlock::write` returns `Err` instead of panicking, with checked addition (review of
  PR #13).
- Commands (from John's suggestion list): `cpu` and `cpu --json` list cores and what is running,
  `ps` shows core, new `irq` (`interrupts`) with interrupts per core and `stress [s]`, also `--json`.
  Deferred: central output abstraction (0.5, user mode), `bench` (TCG does not give reliable timings),
  `hexdump` (only in debug build or with capability), `lspci`, VFS, `exec`, networking.
- New self-tests `smp`, `spawn_smp` (create and exit threads from all cores simultaneously, no
  stack freed while running), `tlb_shootdown`, more JIT limits (22 tests). New test cases
  `stress-bios` and `selftest-bios-smp1`, each case has a core count (17 cases).
- **Resource budget (John's decision):** kernel soft limit 230 KiB (warning, requires justification), hard
  256 KiB (fail). The principle that the budget must never justify removing security checks,
  validation, synchronization or error handling is stated in TESTING.md and budget.txt. New metrics: size
  per section, idle heap, RAM per core (36 KiB), RAM per thread (16.5 KiB), interrupt latency
  (informational only).
- **Size:** kernel 196 → 212 KiB (+16 KiB page-rounded, +14.8 KiB in sections):
  code +9.0 KiB, constants +1.2 KiB, relocations +1.1 KiB, data +2.1 KiB, bss +1.3 KiB. Breakdown:
  SMP boot, IPI and TLB shootdown approx. 2 KiB code; multi-core scheduler approx. 0.6 KiB net;
  shell commands `stress`, `irq`, `cpu` with JSON approx. 3 KiB; self-tests for SMP approx. 2.5 KiB; per-CPU
  tables 2.4 KiB (`PERCPU` 1 KiB, lock counters 1 KiB of which 0.9 KiB padding to one cache line per
  core, `AP_ARGS` 0.25 KiB, core thread pointers 0.3 KiB). No duplicate code found. What can
  be omitted are the shell commands and tests (approx. 5.5 KiB), but they are intentional tools.
  Idle RAM with one core unchanged (1,260 KiB).

### Fixes after review of PR #12 (DOS-012, DOS-013)
- **Core index without modulo** (DOS-012): per-CPU state for locks is indexed with a checked
  index (`sync::check_cpu_index`). An index of 16 or more halts the kernel instead of sharing
  state with core 0. The requirement that SMP startup does not start more cores is stated in the architecture layer's
  contract. Self-test `cpu_index`.
- **JIT limits** (DOS-013): 1 to 16384 pages per block, range limited to 256 GiB,
  checked arithmetic, and a failed attempt returns its address space. Self-test
  `jit_limits` (21 tests).

### Synchronization and memory before SMP (DOS-005 to DOS-011)
- **Interrupt protection with per-CPU nesting** (DOS-006): locks released in a different order than acquired do
  not re-enable interrupts until the last one is released. State is saved per thread on thread switch.
- **`Guard` is not `Send`** (DOS-005), checked at compile time. Interrupt state no longer resides
  in the mutex.
- **`Mutex::peek` removed** (DOS-007): the fault handler reads the heap start and stack size
  from atomic fields.
- **Owned physical blocks** (DOS-008): `PhysicalBlock`, `free_block`, and `into_raw`/`free_raw` where a
  mapping owns the page. Double free, wrong size and unknown addresses halt the kernel before
  anything is changed. JIT memory leaked pages if an allocation failed halfway: fixed.
- **Thread switch with a lock held halts the kernel** (DOS-009): `yield_now`, `sleep_ms` and `exit`.
- **`sleep_ms` sleeps at least the requested time** (DOS-010): one extra tick in the deadline.
- **Preallocated thread table** (DOS-011): 128 slots, no allocation with interrupts disabled in
  the scheduler. `spawn` returns `SpawnError` (stack or full table).
- New self-tests `irq_nesting`, `frame_ownership`, `sleep_contract` (19 tests) and test cases
  `crash:yield_locked`, `crash:double_free`, `crash:bad_order` (15 cases).
- Size: kernel 192 KiB, idle RAM 1260 KiB.

### Fixes after review of step 4 (DOS-001, -002, -004)
- **Stack allocation without panic** (DOS-001): `mm::stack::alloc` checks capacity before anything
  is changed and returns `Result`. A halfway failed attempt is rolled back. Previously the limit
  was checked after pages were mapped, with `assert!`. `sched::spawn` now also returns `Result`.
- **Bounded range with reuse** (DOS-002): 128 slots of 256 KiB (32 MiB), freed
  slots are handed out again. Previously addresses were never reused. The guard area below a stack is now
  at least 128 KiB instead of one page.
- **Typed ownership** (DOS-004): `KernelStack` cannot be copied and `free` takes it by value, so
  double free and freeing an arbitrary address cannot be written. `reap` frees only
  stacks for threads that are dead and not running.
- New self-test `stacks` (16 tests): full capacity plus one more attempt, 200 times create and
  free, simulated failure mid-way, size limits, guard area.
- DOS-003 (locks between cores) is addressed in the SMP step, where it can be tested.

### Threads and scheduler (0.3, step 4)
- **Kernel threads** with dedicated stacks (16 KiB, guard page) and a **scheduler** with round robin and
  time slicing via the timer interrupt (10 ms). The shell becomes thread 0, an idle thread sleeps with `hlt`.
  `sleep` and the shell's waiting for keys allow other threads to run, and waiting counts as idle.
- New command **`ps`** (`tasklist`), also `--json`.
- **Locks disable interrupts** while held, so a thread holding a lock cannot be preempted.
  Without that the scheduler could deadlock.
- Stacks can be freed (`mm::stack::free`), and up to 64 stacks simultaneously (previously 16, without free).
  Superseded by the fixes above.
- Self-test for threads (15 tests). Test mode also checks **leaks** (slab objects, heap,
  threads, stacks before and after the self-test) and that no **warning or error events** have been logged.
- Size: kernel unchanged (188 KiB), idle RAM +20 KiB (idle thread's stack and thread table).

### Memory (0.3, step 3)
- **Console grid on the heap** in exact screen size, character and color packed into 4 bytes. The kernel
  image shrinks from 364 to 188 KiB (the static table for 240x100 characters took 188 KiB).
  The budget limit is lowered from 370 to 210 KiB.
- **Bootloader memory is reclaimed** after boot (approx. 2.5 MiB in QEMU with BIOS). What the kernel needs
  is copied first, and reads of Limine responses after reclamation are halted with a panic instead of
  reading freed memory. New event `MEMORY_RECLAIMED` (8). `mem -v` shows the regions as reclaimed.
- **Slab caches** for allocations up to 1 KiB (seven size classes), on top of the heap. Objects
  are zeroed when freed, empty slabs are returned. `mem` and `mem --json` display them.
- New self-tests: the slab caches and reclamation (14 tests).
- Known remaining: the heap never returns pages to the buddy allocator (see MEMORY.md).
- CI uploads the tested ISO as an artifact on every push (30 days).

### Events and `--json` (0.3, step 2)
- **Structured events** (`event.rs`, ADR-0006): stable event IDs and field keys, listed
  in ABI.md. Seven events today, including `BOOT_COMPLETE`, `CPU_EXCEPTION`, `KERNEL_PANIC` and
  `MEMORY_ALLOCATION_FAILED`. The log is a static ring buffer (32 events) that never waits on
  its lock, so it works even in the exception handler.
- New command **`log`** (`dmesg`): description in the user's language, ID and fields untranslated.
- **`--json`** for 12 commands (`ver mem cpu date uptime locale ls pools security acpi selftest
  log`). Custom minimal JSON writer without dependencies (`json.rs`). `help` marks the commands with `*`.
- New self-tests: the event log and JSON writer escaping (12 tests).
- New test case `test=json`: all `--json` outputs are parsed and must be valid JSON.
- Crash tests also show the event that ended up in the log.
- Size: kernel +20 KiB (344 → 364 KiB, limit 370). The JSON writer is intentionally `inline(never)`
  and non-generic, which saved 16 KiB over the first version.

### Tests (0.3, step 1)
- **`make test`**: automated tests in QEMU without graphics. Boot line `test=<case>` starts the kernel's
  test mode instead of the shell, and the outcome is reported via `isa-debug-exit` (33 = pass,
  35 = fail). 11 cases: the self-test on BIOS and UEFI, with `-cpu max` and `-cpu qemu64`, plus all
  `crash` types, where only the exact right caught fault passes.
- Resource budget in `tests/budget.txt`: kernel size (0.2.1: 336 KiB) and idle RAM (0.2.1:
  1,244 KiB) are measured and compared with the previous version. Test mode costs 8 KiB of code.
- Self-tests and intentional faults moved from `shell.rs` to `selftest.rs`, shared by
  the shell and test mode. Every test has a stable name for logs.
- GitHub Actions runs `make test` on every push and pull request.

### Documentation (data protection, 2026-12-09)
- DESIGN.md, principle 1: no backdoors, no key escrow and no weakening of protections because
  they can be abused.
- CRYPTO.md: key locations and portability. The recovery key (256 bits) is hardware-independent,
  TPM is never the only way in. Locking (Standard Lock, Vault Lock, Secure Logout) is described as future
  design concepts with requirements and limitations, not as a guarantee. Freezing and key erasure do not remove
  already decrypted data from RAM or VRAM.
- DFS.md: DFS metadata is authenticated symmetrically (AEAD, MAC). No asymmetrically signed superblock
  without a concrete need. SLH-DSA + ML-DSA applies to signed system artifacts. Redundant critical metadata
  is a core principle, mirroring and parity future options.
- MEMORY.md: DMA buffer ownership and lifecycle ahead of user-mode drivers. IOMMU mappings
  are unmapped and IOTLB flushed with confirmation before buffers are reused or exposed.

## [0.2.1] – 2026-12-08

### Security (fix of 0.2)
- **Physical W^X.** In 0.2 kernel code was writable via its HHDM alias: all 14 code pages could be written via
  the direct mapping of physical memory, even though the code's own mapping was write-protected. Found after
  external review. The kernel image is now mirrored read-only only. See ADR-0015 (replaces ADR-0007).
- `audit()` now also audits per physical page (all aliases), and JIT double mapping is counted separately as
  a controlled exception. `security` displays both levels.
- New tests in `selftest`: kernel code is write-protected via HHDM, and the audit detects a JIT alias
  that disappears when the block is freed (10 tests total). New mode `crash hhdm`.
- The JIT test frees its memory (`mm::jit::free`).

### Documentation (console and resources)
- ADR-0016: the console's color scheme is fixed as the default and is changed only through a new ADR.
  Comment in `console.rs` points there.
- ROADMAP 0.3: tests measure kernel size and idle RAM and compare with the previous version.

### Documentation (GUI)
- New document `docs/GUI.md`: design direction for the desktop environment (concept, not decision). Linked from
  ARCHITECTURE.md, README and ROADMAP (0.12). Section 8 supplemented with security requirements for input,
  clipboard and screen content.

### Documentation (2026-12-08, after second external review)
- ADRs are historical documents: changes are made with new ADRs (the field Replaces / status Superseded by).
  ADR-0001–0014 are the baseline. New field **Type** (core principle, architecture, security policy,
  technology choice, implementation, algorithm choice) in all ADRs (including ADR-0015) and in the template.
- BOOT.md: installed version, confirmed version and minimum security version are distinct concepts, with
  exact rules for when each is advanced, so that automatic rollback and anti-rollback do not collide.
- CAPABILITIES.md: per-process capability budget, tree depth limit and interruptible revocation are
  requirements before v0.5.
- CRYPTO.md: signed crypto policy (mandatory combinations, deprecated and forbidden algorithms,
  verified transitions, downgrade protection) as a requirement for v0.9.
- ADR-0008: MIT and Apache-2.0 require license texts and copyright notices to accompany distribution.
- README and ROADMAP: documentation is sufficient for now, focus back on the code.

### Documentation (2026-12-08, after external review)
- Principles 5–7 added to DESIGN.md: user is in control, transparency by default, faults are isolated.
- A single roadmap, `docs/ROADMAP.md`. New order: tests and user mode first, DFS developed as
  a separate library and integrated in 0.8, verified boot 0.9.
- New documents: SECURITY_MODEL, THREAT_MODEL, CAPABILITIES, IPC, ABI, DFS, CRYPTO, BOOT, IDENTITY,
  COMPATIBILITY, TESTING, `adr/` (ADR-0001–0014), as well as SECURITY, CONTRIBUTING and
  THIRD_PARTY_NOTICES in the root.
- ARCHITECTURE.md is now an overview with a document map. Details have moved to dedicated documents.
- Security promises nuanced: every guarantee states its preconditions (SECURITY_MODEL.md).
- Cryptography: SLH-DSA + ML-DSA-87 for signatures instead of LMS (stateful signing is an
  operational risk). CNSA 2.0 is a reference, not dogma.
- DFS: formal nonce rule that holds across restored snapshots, clones and restored
  disk images. AES-256-GCM-SIV is evaluated as first choice. The disk format has all crypto fields from
  the first writable version. `dfs-recovery` and open format are requirements.
- A unified key hierarchy (random master key, wrapped by password and recovery key).
- Filename policy per volume, with stored Unicode version.
- The kernel shall emit structured events, translation (Fluent) happens in user mode. `--json` early.
- Rhai never runs in ring 0 and gets resource limits.
- Ownership: User, Administrator, System Owner. Identity model.
- CONTRIBUTING: the rule that code and documentation change in the same commit.
- Source code moved to a git repo with history from v0.1 (tags v0.1, v0.1.1, v0.2).

## [0.2] – 2026-12-08
### Added
- Buddy allocator, own page tables, heap in the kernel.
- W^X across the entire kernel with audit of all page tables, KASLR, guard pages, zeroing,
  SMEP/SMAP/UMIP where the CPU has them.
- JIT memory via double mapping.
- APIC timer (100 Hz), keyboard and serial port via interrupts. CPU sleeps when nothing happens.
- Commands: `security`, `selftest`, `pools`, `acpi`, `uptime`, `sleep`, `crash wx|nx|null|stack`.
- License files: MIT OR Apache-2.0.

## [0.1.1] – 2026-12-08
### Added
- Multilingual interface (English, Swedish) via message IDs.
- Language and keyboard layout as separate settings on the boot line.

## [0.1] – 2026-12-08
### Added
- Boot via Limine (BIOS and UEFI) in QEMU x86_64, graphical text console, PS/2 keyboard (se, us),
  serial console, shell with DOS and Linux names, fault screen for CPU exceptions.
- aarch64 skeleton that compiles.
