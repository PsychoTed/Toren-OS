# Testing and verification

Testing is a separate part of the architecture, not something added later. AI makes it cheap to
write code, but not to trust it. Generating 100,000 lines of kernel code is one thing, being able to trust
them is another, especially when security is the main purpose of the project.

Rule: a milestone in [ROADMAP.md](ROADMAP.md) is complete when its tests exist and pass.

## Status (`main`, 2026-12-29)

- **`make test`** runs 151 QEMU cases (`CASES` in `tests/run.sh`), without graphics: BIOS and UEFI,
  1–20 cores, the self-test kernel with 115 self-tests and the release kernel, crash and fault-injection
  cases, user-mode drivers (xHCI, virtio-blk, AHCI), TFS on disk, the installer (its encrypted disk is then read back from the host with `tfs-recovery`), signed update files (`update-file`, which boots four times on its own, [INSTALLER.md](INSTALLER.md) "Update files"), the daily look for updates (`update-watch`, against a server of its own), power off and restart.
  See the next section. The graphical session is checked against QEMU framebuffer dumps by
  `user/check-gui-control.py` (user workflow).
- `selftest` in the shell (self-test kernel only) runs the same self-tests by hand.
- `crash wx|hhdm|relro|nx|null|stack|ud` shows that the protections stop faults.
- The libraries are tested on the host: `tfs/` (TFS workflow), `gui/` (GUI workflow) and `user/`
  (user workflow); `cargo-deny` checks dependencies and licenses (dependencies workflow).
- GitHub Actions runs `make test`, split over parallel jobs, on every pull request and on `main`
  (`.github/workflows/test.yml`, "In CI" below).
  The logs and the tested ISO are saved as artifacts (the ISO for 30 days), so a new version can
  be tried without building it yourself: Actions → the run → Artifacts.

## In CI

- **When.** Every workflow runs once per pull request (whatever its base branch, so stacked pull
  requests are tested too) and once on `main` after the merge. A branch without a pull request is
  not tested. A new push to a pull request cancels the checks of the commit it replaces.
- **QEMU cases** run in five `qemu-cases` jobs, `TEST_SHARD=1/5` to `5/5`; `tests/check_shards.sh`
  checks that every case is in exactly one of them or in the timer job. The cases the resource budget
  is measured on stay together in shard 1, and the others are dealt so that all jobs take about as long, the
  longest cases first. `SECONDS_IN_CI` in `tests/run.sh` says how long they take: a new case of more than 50
  seconds is added there. To repeat a shard: `TEST_GROUP=general TEST_SHARD=2/5 tests/run.sh`. The timer cases stay in their own job, one at a time.
- **`qemu`** is the check that `main` requires. It runs no test itself: it passes only when
  `kernel-lint` (clippy, aarch64 and compile checks) and every `qemu-cases` job passed.
- **Documentation only:** when a pull request changes nothing but `docs/**.md`, `changelog.d/*.md` and
  `.md` files in the root (`tools/docs-only.sh`), the jobs above are skipped and `qemu` passes. On
  `main` nothing is skipped.
- **GUI checks** (`user/gui-checks.sh`, user workflow) run in one `gui-control` job per group. A
  group builds its own ISOs and runs its checks one at a time. `user/gui-checks.sh boot` repeats one group.
- **Build cache.** Jobs that build the ISO in a pull request restore third-party crates already
  compiled on `main` (`.github/actions/qemu-build-setup`). Toren's own crates are always rebuilt.
  `main` builds from scratch, and only `main` writes the cache.
- **Package cache.** Pull requests install QEMU and the other Ubuntu packages from files that `main`
  downloaded (`.github/actions/apt-packages`), because Ubuntu's servers are sometimes very slow. The
  files are renewed every week and with every new runner image. If they are missing or do not install,
  the job downloads as before. `main` and the hardware test release always download.

## Automated QEMU tests (`make test`)

The boot line `test=<case>` starts test mode (`kernel/src/test.rs`) instead of the shell. The tests
themselves reside in `kernel/src/selftest.rs` (and the modules they test) and are shared with the shell's
`selftest`, so what is tested automatically is exactly what can be run manually on a self-test kernel.

### Secure Boot (`make test-secure-boot`)

`tests/secure_boot.py` starts ISOs in OVMF with Secure Boot on. It makes its own keys for each run, and the firmware trusts only one of them. An ISO
signed with that key must reach the shell's prompt, also through BIOS. The firmware must refuse an unsigned ISO and one signed with another key. With one byte changed in the
kernel, in the shell or in `limine.conf`, Limine must refuse. Then disks as the installer leaves them (`make esp-image` with the key): the usual slot starts, a
person can choose the other, and a slot with an unsigned Limine is refused and the other version started. A damaged menu starts nothing by itself, and a slot with a changed kernel does not start. The kernel must take the settings in `toren/boot.conf`, and start with the defaults when the file is missing, broken, or full of other values and kernel arguments. Needs `sbsigntool` and `python3-virt-firmware` besides the usual tools. CI runs it in shard 3.

### Three kernels

The kernel that ships has no test code (decided by John 2026-12-11, on the condition that everything stays tested
just as rigorously): no self-tests, no user-mode test programs, no fault-injection setters (the checks those setters
arm stay, so the code paths are the same), and since 2026-12-24 none of the cases that type into the shell and use
disks. Those had grown to 68 KiB of it (732 KiB with them, 664 without).

- **Self-test kernel** (`make iso-selftest`, `make run-selftest`; `--features selftest`, own target
  directory `kernel/target/selftest`): the cases that `tests/run.sh` lists with `selftest`.
- **Test case kernel** (`make kernel-cases`; `--features test-cases`, `kernel/target/test-cases`): the shipped
  kernel, built the same way, plus `kernel/src/test/cases.rs`: the shell, the file service, foreign file systems,
  the installer and updates, USB keyboards, power-off and restart, and `test=json` (every command with `--json`). `tests/run.sh` puts it
  on a copy of the shipped ISO. The installer there still carries the shipped system, so what the install cases put on
  the disk, and compare with `build/system.img`, is what ships. To run a case from the installed disk they then change its boot line and its kernel.
- **Release kernel** (`make`): the `release-*` cases boot it with `test=boot` (boot stacks, idle
  resources, cost per thread, leak and event checks, BIOS + UEFI, with and without protections)
  and with crash cases (W^X, RELRO, panic on several cores). The Linux, network, USB log, driver VM and `update-file` cases also run on it.
  The budget's sizes and idle RAM are measured on it, since it is what ships.
- **`install-by-hand`** (`tests/install_by_hand.py`) starts the ISO of `make iso` with nothing changed and has only a
  keyboard: it chooses "Install Toren OS (text)" in the boot menu, installs an encrypted system with the 24 words read off the
  screen, and starts the disk alone twice. It unlocks it with the password, writes a file, turns the machine off with
  `shutdown`, and finds the file again. In a third start, with two threads per core, more protection holds at once,
  and to take it back must wait for the password behind Ctrl+Alt+Del. The kernel on the disk must be the one of `make iso`, byte for byte.
  `install-by-hand-usb` does the same on a USB disk, beside three disks inside the computer that must not change
  (docs/INSTALLER.md, "On a USB disk"), and `install-by-hand-stick` on the stick that has the ISO.
  `install-beside` puts Toren in free space beside another system's partitions (docs/INSTALLER.md, "Beside another system").
  `install-disks` chooses among three disks (docs/INSTALLER.md, "Several disks"), and `install-partitions` makes partitions first
  (docs/INSTALLER.md, "Partitions").
- **Test code stays out.** `tests/check-shipped-kernel.py` looks at the kernel's symbols. It fails if there is a test
  function in the shipped kernel, or more than 12 KiB of test mode (`kernel::test`, `kernel::selftest`). `make iso` and
  `make update-file` run it, so no image can be made with `test-cases` on. `make iso-hwtest`
  checks that the hardware test, which has the self-tests on purpose, does not have the cases. `tests/run.sh` also
  requires that the check finds the test code in the test case kernel.
- **Kernel stack.** A kernel thread has 16 KiB, and what the compiler inlines decides how much a system call needs.
  `tests/check-kernel-stack.py` adds up the frames of the deepest chain of calls in the shipped kernel, and `make iso`
  fails above 13.5 KiB. It does not see calls through pointers, so it complements the cases, not replaces them.
- **Guards.** Each kernel prints `TEST: build selftest=<0|1> tests=<n> cases=<0|1>` first of all (also in cases that
  stop during boot), and `tests/run.sh` fails a case that ran on the wrong kernel. On the self-test kernel
  `n` must be the number of names in `tests/selftests.txt`, and the names must be those in `kernel/src/selftest.rs`, so a self-test cannot be lost to a wrong `cfg` or by
  mistake without that file changing in the same PR. It has names and not a number, since two PRs that both write 117 merge without a conflict when there are 118 (#1149). A case that needs the self-tests (`selftest`, `stress`, `parked`, `ap_alloc_fail`)
  fails on a kernel without them (`error selftests_not_built`), and one of `cases.rs` on a kernel without that (`error unknown_case`), never an empty pass.
- `make check-arm` builds all three for aarch64.

- The kernel writes machine-readable lines starting with `TEST: ` on the serial port and exits QEMU via
  the `isa-debug-exit` device (port 0xF4): QEMU code **33 = pass, 35 = fail**. Timeout, panic,
  triple fault and reboot also count as fail. An unknown test case is a fail, not skipped.
- `test=json` runs all commands with `--json` in the user shell's script mode (`script=json`:
  no prompt, the shell prints the `TEST: json-begin`/`json-end` markers itself), except
  `selftest --json`, which the kernel runs between the two parts. `tests/check_json.py` requires that each gives
  exactly one valid JSON object, that the event log contains `BOOT_COMPLETE`, and that `run hello`
  started a process that exited with 0 and wrote exactly its line.
- `test=parked` (the case `parked-bios-smp20`, 20 cores): the self-tests plus check that exactly 16
  cores started, that the rest were parked, that **none** of the bootloader's memory was reclaimed and that
  the warnings `SMP_STARTED` and `MEMORY_RECLAIMED` were logged (DOS-015). Takes approx. 10 s and runs every time.
- `core-threads-*`: the two threads of a core (DOS-267, [ADR-0075](adr/0075-the-threads-of-a-core.md)) on QEMU CPUs that have two: what is used without a
  choice, with one from the boot line and with one from `toren/boot.conf`, and with more CPUs than Toren uses. All self-tests also run with `threads=apart` and
  with `threads=one`. The self-test `core_groups` changes between all four ways while programs run; the scheduler counts every time that two groups would share a core, there and in all other
  tests: never. `core-threads-speed` only checks that the measurement works, since QEMU's CPUs share no cores. Whether anything *leaks* is not tested.
- `test=selftest` runs all self-tests (they are listed in `tests/selftests.txt`; including capabilities, `cap list` and IPC from the kernel, on several cores and from ring 3, and user mode: a program that makes
  syscalls and checks that registers are preserved, one that just spins and must be preempted by
  the timer in ring 3, eleven programs that fault (privileged instructions, I/O port, `int 0x20`,
  kernel memory, writing to own code, executing on the stack, invalid instruction, SSE, x87 and the
  empty 32-bit code selector 0x1b) and must
  terminate with the exact right exception while the kernel continues, a syscall on the last byte of the user half
  (non-canonical return address), syscalls with valid and invalid pointers (kernel memory, unmapped,
  0, overflow, too long, into unmapped page, invalid UTF-8), `mem_map`/`mem_unmap` (W^X,
  all-or-nothing), threads and that `exit` terminates all threads, two programs per core simultaneously, concurrent `thread_exit` in four threads per process on multiple cores
  (the process must always receive an exit status; DOS-030), program images and
  entry points that must be rejected before anything is allocated (extreme sizes, address overflow, partial,
  full and directly adjacent segments, the stack and guard page, entry point in unmapped memory, in
  NX segment, in the kernel half, non-canonical; DOS-027, DOS-028), that FSGSBASE is off on each core
  (CR4 read on the core itself, and `rdgsbase` in ring 3 raises #UD on each core; DOS-029), and dedicated IST stacks for
  double fault, NMI and machine check on each core (DOS-025); further JIT block ownership and `map_phys`
  with fault injection (DOS-016, DOS-017), `mem_map` on all cores simultaneously (the quota holds, exact one
  winner for the same range, a failed mapping never removes another thread's page; DOS-031),
  that the heap grows again after an injected fault mid-growth (DOS-032), and that `debug_write`
  and thread creation return errors instead of halting the kernel when an injected allocation
  fails (DOS-033), that `mem_map` returns `NO_MEMORY` when a page table cannot be created (DOS-034), FS/GS base per
  thread via `thread_set_base` (set and read via `fs:`/`gs:`, invalid values refused, a new thread starts
  at 0, the bases survive switches and interrupts, an exception with a user GS base set; ADR-0017
  requirement 6), personality per process (a process with the Linux personality redirects its
  system calls with `syscall_redirect` and finds every register unchanged at the entry; hostile ranges
  and entries, a second registration, a second thread and a native caller are refused, while native programs on the same CPUs work; ADR-0017 requirement 1), 32-bit code (`user_compat`: only for a thread
  that asked, its segments survive switches and are gone for the next thread, its exceptions reach the handler with their selectors, its
  system calls are refused, and a process that has given up calls or is native cannot ask), the demo programs for
  `run` (`hello` and `ticker`, boot modules from user/demos; each is listed as a process while it runs, writes exactly its output and exits with 0), page tables on all cores simultaneously, the CPU info, the event log, the JSON writer's
  escaping, core index and JIT limits, the slab caches, reclamation of bootloader memory, locks released out of order,
  owned physical blocks, the sleep timing contract, the kernel stacks and kernel threads).
  `aslr` starts `elftest` and `hello` eight times each and requires a new address for code, stack,
  startup page and mapping window every time (DOS-228), and checks the extreme random values.
  `user_relro` checks `mem_read_only` and that a program that writes to its relocated tables is
  stopped by a page fault (DOS-234).
  `mem_protect` changes 130 pages between all kinds of access and checks contents, quota, shootdowns, refusals and that no
  page is lost; `user_protect` does it from a program, with a second thread that uses the page 2000 times
  right after a change, and with a last access that must end the program. QEMU's TCG looks up a page again before it
  faults, so a missing shootdown after added access would show only in the count, under KVM or on hardware.
  `user_replace` runs two programs at once that give a page back and take a new one at the same address 500 times, while their other
  threads read there: one whose CPU still had the old page would find what the other program wrote.
  `user_code` does the same with code (ADR-0047): what is refused, in a native program everything, then new code in the same
  place 1000 times, which two threads run, and a last access that must end the program. It also makes pages that are filled from the
  start (ADR-0061), and `map_filled` checks from the kernel that a bad source leaves nothing behind.
  `user_upcall` sends a program's faults to a handler in the same process (ADR-0049): eleven faults of different kinds with
  every register checked, 300 interruptions of a loop, some by another thread and some at a time, and that none comes while the
  handler's own code runs. A fault in the handler and an area that cannot be written end the program, and without a
  handler the report is the same as when the handler gives the fault back.
  `on_demand` maps 512 pages on demand and counts what each touch costs, by a program and by the kernel, through
  `mem_protect`, `mem_read_only`, a mapping in the way, unmapping and the end of the space. `on_demand_smp` lets several CPUs touch
  the same pages while one changes and unmaps them. `user_demand` does it from a program: two threads add to the same
  1000 new pages 20 times, and a last access that the memory does not allow must end the program.
  `user_fpu` runs more programs than CPUs with every x87 and SSE register full, checks that each keeps its own
  through system calls, preemption and moves between CPUs, and that new processes and threads find only the
  initial values (DOS-233). QEMU's TCG never raises #XM, so that part is only tested under KVM and on hardware.
  Before the first case, `tests/check-kernel-simd.py` disassembles the kernels and fails if an instruction uses
  those registers. The line `fpu_switch_cost` is the time a switch takes for them, for information. `syscall_cost` is
  one system call that does nothing, from a program and back, in TSC ticks (meaningful only under KVM or on hardware).
  The stack test fills all slots, reuses a slot 200 times and simulates a page fault mid-allocation
  (see MEMORY.md, Kernel stacks). The test for
  threads requires time slicing: a thread that spins without yielding the CPU must not stall the test.
- **Leak check:** before and after the self-test, slab objects, heap used bytes (outside
  the slab pages), thread count and stack count are compared. The slightest difference fails. Verified that an
  intentionally leaked `Box<u64>` (8 bytes) fails.
- **Event check:** if any event with severity `warning` or higher was logged during
  boot and self-test, it fails. It uses per-id counters (`event::count`), not the 32-entry log, so no
  warning can be evicted unnoticed. Exception: `USER_FAULT` from the programs that fault intentionally,
  but exact the same number as the self-test provoked. Runs for **BIOS and UEFI** (OVMF), and with `-cpu max` (all
  protections) and `-cpu qemu64` (without SMEP, SMAP, UMIP and RDRAND). `-cpu Skylake-Client` is an Intel CPU open to
  Meltdown, so with page table isolation: the test `page_table_isolation` lists what a program's page tables have of
  the kernel, and reads kernel addresses from ring 3. The page fault's error code says that nothing is mapped there. It
  is no attack. QEMU emulates no PCID, so that half needs KVM on an Intel CPU. The line `TEST: cpu` shows which protections
  were actually on.
- `test=crash:<type>` provokes a fault. Passes only if the exception handler catches **exact** the
  expected fault (right vector or right explanation, e.g. write to read-only page for
  `wx`, `hhdm` and `relro`, guard page for `stack`). All types on BIOS, `wx` also on UEFI; `wx` and `relro`
  also on the release kernel. The log also shows
  the `CPU_EXCEPTION` event that the exception handler placed in the log.
- Three cases show that the kernel itself detects programming errors and halts (`panic::bug`) instead
  of continuing with broken state: `yield_locked` (thread switch with a lock held),
  `double_free` (same page freed twice) and `bad_order` (block freed with wrong size).
  Passes only if the panic concerns exact the expected error. `switch_state` (DOS-019) does the same
  for the context switch's interrupt state touched with interrupts enabled.
- `panic_smp` (DOS-021, BIOS with 4 cores and UEFI with 2): a thread on core 1 takes the console's lock and
  counts forever, then panic on core 0. Passes only if all other cores have confirmed they were
  stopped by the panic NMI and the counter stands still afterward. `tlb_timeout` (DOS-024): core 1 disables
  interrupts and never responds, core 0 unmaps a page. Passes only if the shootdown gives up with
  `tlb_shootdown_timeout`, the mask is exact core 1, and the kernel halts (the page is never freed).
  All crash and panic cases also write `TEST: panic_stop stopped=N expected=M`.
- `smap` and `smep` (BIOS, `-cpu max`): a kernel thread in an address space with a user page reads
  and calls it respectively. Passes only if the page fault has the explanation `user_access` and
  `user_exec` respectively.
- `test=ap_alloc_fail` (the case `ap-alloc-fail`, 4 cores, DOS-023): fault injection when the first AP's
  IST stack is to be allocated. Passes if that specific core was parked, the others started with indices without gaps,
  no index was registered without a core, and the stack was returned. Every test run also checks
  the number of kernel stacks after boot (`boot_stacks`: 6 for BSP + 5 per AP).
- `test=boot_map_fail` (the cases `boot-map-fail` and `boot-map-fail-uefi`, DOS-018): fault injection when
  the page tables are built. Passes only if boot halts with `boot_map_failed` (region, address and
  error in the panic) before CR3 is switched, instead of an incomprehensible page fault later.
- **Compile checks** (`tests/compile_fail.sh`, first in `make test`): code that must be impossible
  to write is placed in a copy of the kernel and must give exact the expected error code in that specific
  module. A first control case with allowed usage must compile. Cases: forge, read
  the fields of, copy or send a `JitBlock` (DOS-016); share it between threads or write to it
  through a shared reference or while another reference is alive (DOS-026); read, restore or reset
  the context switch's interrupt state without `unsafe`, create or copy it, or use the old safe
  functions (DOS-019); add arbitrary memory as free or reclaim bootloader memory
  without `unsafe` (DOS-022). Takes a few seconds.
- `make check-arm` is included.
- **aarch64** (`make test-arm`, `tests/aarch64.sh`, [AARCH64.md](AARCH64.md)): boots the aarch64 kernels in
  QEMU `virt`, in EL1 and EL2, with one, four and eight cores: the self-tests,
  the stress test, the PCI, USB and storage driver cases, typing in the shell on a USB keyboard (also behind a hub),
  the shell, the file service, a restart, a core that cannot start and the crash cases. QEMU code 16 = pass, 17 = fail
  (semihosting). `tests/aarch64-selftests.txt` lists the self-tests that cannot pass yet; the case fails
  if another one fails, and also if a listed one starts to pass. In CI it is the job `aarch64`, which
  `qemu` does not require yet.
  `tests/wake_qemu.py` connects to a monitor of each QEMU every five seconds: now and then QEMU 8.2 sleeps past the machine's
  timers, and a connection wakes it (DOS-372).
- The test script is `tests/run.sh`. Logs: `build/test/<case>.log` (serial console) and `build/test/<case>.qemu.log` (QEMU's
  resets and guest errors). If QEMU exits without a test result (timeout, triple fault = QEMU code 0)
  the end of both is written directly in the output, so that a failure in CI can be read without the artifacts. On
  timeout, `tests/qemu_hang.py` also fetches, 30 s before QEMU is stopped, each core's registers from
  QEMU's monitor and prints RIP and function (with inlined callers) per core (saved as
  `build/test/<case>.hang`, uploaded with the logs in CI); the KASLR offset
  comes from the line `TEST: kaslr exception=...` that test mode writes first (DOS-035). The case `ap-alloc-fail` also logs
  every interrupt (`-d int`) until the kernel has written its first line, and shows the exception chain before a triple fault. `TEST_FILTER=crash make test`
  runs only certain cases. General cases run in parallel (`TEST_JOBS`). Timer cases run serially afterward, and CI
  gives them a separate job. `TEST_GROUP=general` or `TEST_GROUP=timer` selects either set, and `TEST_LIST=1`
  prints the selected names without running them. Each self-test prints its duration
  (`TEST: selftest <id> pass ms=<time>`), so it is visible which tests make a case slow.
- **One retry, only when QEMU itself crashes** (John, 2026-12-18): exit code 134 (abort) or 139
  (segmentation fault) on the host reruns the case once. The verdict is then marked
  `[retried: QEMU crashed, code N]`, and the first attempt's logs are kept in
  `build/test/<case>.crash1/`. A failed test, a timeout or a guest crash is never retried.

- **Multiple cores:** each case has a core count (`-smp`). Self-tests run with 4, 2 and 1 core,
  `stress-bios` runs `test=stress` (threads on all cores for 3 s, shared lock, allocations) with 4.
  The self-test `many_threads` fills the thread table, except for the last 64 places, with threads that wait for the same thing (448 with 512 MiB of memory). Some give up by
  themselves and the others are woken together; a program cannot start meanwhile, but the kernel can start a thread. The line
  `many_threads_cost` shows what a switch and a wake cost with few and with many threads, for information.
  The self-test `many_objects` gives a program as many mapped memory objects as it can have, and lets programs take all the
  capability nodes that they can: one more is refused without any change, Toren's own services still get theirs, and
  everything is back afterwards. The line `many_objects_cost` shows the longest step with interrupts off, for information.
  The self-test `user_counter` computes the time from the processor's counter on every core, as programs may, and compares it
  with the kernel's just before and after.
  The self-test `spawn_ipi` checks that a new thread runs at once on a core that rests, and not at its next tick. The thread looks at
  what woke its core: the interrupt that tells of it, with no timer interrupt since before it was made. How long it took does not count, for
  that says more about how busy the computer is that runs QEMU. A thread that does not run although its core gets timer ticks and has nothing
  to do fails it too.
  The self-test `spawn_smp` creates and exits threads from all cores simultaneously and checks that
  no stack was freed while a core stood on it, `tlb_shootdown` that another core forgets an
  old mapping.

- **Races with a narrow window:** `kernel/src/testhook.rs` has pause points (self-test kernel only;
  in the release kernel `pause` is an empty inline function). A thread arms itself with
  `testhook::arm_me(point)`, stops when it reaches the point (no lock held there), the test acts from
  another thread and then calls `testhook::release()`. `ipc` uses it for a `recv` leaving with
  `TIMED_OUT` (DOS-058), `mem_stale_record` for an unmap before its record is reaped.

Limitations: no KVM in the tests (TCG). Keyboard and screen are not tested (only that the kernel
boots to the point where the shell otherwise takes over). Timings under TCG are noisy: interrupt latency
is measured and displayed, but not used as a limit.
Run the high-memory matrix on demand with `make iso iso-selftest` followed
by `TEST_RAM_MATRIX=1 bash tests/run.sh`. It runs the full self-test suite
with 2, 4, 5, 16 and 64 GiB of RAM, one VM at a time. The sparse case uses
16 GiB and reserves 2 MiB at both 4 GiB and 8 GiB in a self-test fixture.
It checks that those holes are unmanaged and absent from the kernel direct
map, and that RAM immediately after each hole remains writable.
It also simulates one missing bootloader direct-map page below 4 GiB.
The kernel must log the skipped page, keep it out of the allocator and
complete the entire self-test suite.
On Linux hosts with limited RAM, QEMU's transparent huge pages can make
the large fixtures consume several GiB of host memory. The DOS-114 reference
run disabled transparent huge pages for the QEMU process
(`PR_SET_THP_DISABLE`), while leaving the guest mappings unchanged.

The serial logs report `boot_memory` counters. Buddy metadata is measured in
allocated bytes, without large holes; `with_holes` says what one table up to
the highest page would take. Direct-map table bytes count the table pages allocated to map the boot
memory map, excluding page tables created later for devices. Kernel boot time
runs from kernel entry to self-test entry using the calibrated TSC and excludes
firmware and bootloader time.

The `timer-*` cases run QEMU with `-icount shift=2,sleep=off` (DOS-057): guest time then comes from the
instruction count, so the host descheduling QEMU cannot make the kernel reject calibration samples and pick
another timer reference than the case expects. The guest TSC reads as 1 GHz there.

## Resource budget

`tests/budget.txt` contains for each metric the previous version's value, a **soft** and a **hard**
limit (decision 2026-12-09). Above the soft: warning (in CI as `::warning`) and requirement for justification of
the growth in CHANGELOG. Above the hard: fail. The hard is raised only with a deliberate
architectural decision. Without limit (`-`) the value is only measured and displayed.

**Principle:** the budget must never justify removing security checks, memory validation, proper
synchronization or necessary error handling, or sacrificing system performance (John,
2026-12-09: maximum speed is just as important as security). It shall counter unnecessary complexity, not
necessary functionality. A small binary is not automatically an efficient kernel (static tables
can be moved to the heap without memory decreasing), therefore RAM is measured just as carefully as the binary.

**Speed and security before size (John, 2026-12-09).** The kernel is never slimmed down at the expense of
speed or security to meet the target: no `opt-level = "z"` and no code that becomes
slower just to become smaller. The budget is a tripwire forcing a justification, not
a goal in itself. Exceeding the soft limit is acceptable when the growth is justified in CHANGELOG.
When the hard limit is reached, a documented revision of the budget is proposed instead of shrinking the
code. First time: 0.4 step 3 reached 256 KiB, and John decided soft 300, hard 384 KiB. Second time: 0.5
(memory objects) reached 304 KiB, and John decided soft 400, hard 512 KiB: the limits are there to keep the
kernel lean, not to stop needed work. For the driver ABI work, John revised the limits to
512 KiB soft and 640 KiB hard on 2026-12-13, and to 768 KiB hard on 2026-12-22, so that virtual machines (the driver VM,
which brings Wi-Fi) fit in the ordinary kernel. On 2026-12-29 John raised the hard limit to 850 KiB for now: the kernel was at 756,
and protection between two threads of a core (DOS-267) and lending a graphics card ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md))
need room. On 2027-01-01 he raised it to 950 KiB: compressed memory and encrypted swap
([ADR-0039](adr/0039-shared-memory-model-and-swap.md)) take the kernel to 864. The soft limit stayed. Review the release kernel's size after the
first successful USB boot on real hardware.

| Metric | What | Current limits |
|---|---|---|
| `kernel_kib` | The release kernel's image in memory (the ELF segments, page-rounded). Not the file size, which contains debug info. 0.2.1: 336 KiB. Before 0.5 the self-tests were included | soft 512, hard 850 (previous: 512/768, 512/640, 0.5: 400/512, 0.4: 300/384, 0.3: 230/256) |
| `text_kib`, `rodata_kib`, `data_kib`, `bss_kib` | Same per section: code, constants, initialized data, zeroed data | measured |
| `ram_used_kib` | Physical memory taken by the kernel from the allocator at rest after boot (heap, page tables, stacks), 512 MiB RAM, one core. 0.2.1: 1,244 KiB | measured (hard 1,370 until #592) |
| `ram_kernel_kib` | `ram_used_kib` without page tables. The same on every run; the page tables are not (random heap and stack placement, boot module layout in the direct map) | hard 1,242 |
| `ram_iommu_kib` | What the tables of an Intel IOMMU take with one disk driver, from `hwinfo` in the case `tfs-disk-iommu-intel` | hard 48 |
| `page_tables_kib` | The page tables in `ram_used_kib`, 4 KiB each | hard 224 (catches a leak) |
| `heap_kib` | The heap's size at rest (included in `ram_used_kib`) | measured |
| `ram_per_cpu_kib` | Extra RAM per core: (4 cores − 1 core) / 3 | measured |
| `ram_per_thread_b` | RAM per kernel thread, with 16 sleeping threads | measured |
| `irq_latency` | Time from when the timer fires until the handler runs (average, maximum), self-test kernel. Some self-tests hold interrupts off for most of a second, which the average shows; `half_below` and `most_below` in the log are powers of two that half of the ticks and 99 in 100 stay under | informational only |
| `ipc_roundtrip` | IPC round trip between two user processes, same core and across cores: fastest batch of 200 and mean of 1000 calls, µs (`TEST: ipc_roundtrip_us`); a failed measurement fails `selftest` cases | informational only |
| `ipc_same_mean_tsc`, `ipc_cross_mean_tsc` | x86 TSC ticks per user IPC round trip averaged over 1,000 calls, recorded in metrics history. TSC reference ticks measure elapsed time and can differ from retired core cycles. TCG results include host scheduling latency. | informational only |
| `kernel_selftest_kib` | The self-test kernel's image (never shipped; see "Three kernels") | informational only |

The value after the self-test is also logged (`when=after_selftest`). There it is visible that the heap grows to just over
3 MiB during the test and does not return the memory: the heap never shrinks today. That is known and
is addressed with the slab caches.

For IPC performance comparisons, run on the same host with the same CPU
model and placement, and repeat the sample. Record same-address-space
context switches separately from IPC between processes. The TSC baseline
includes IPC lookup, delivery, reply, and scheduling. Use bare-metal
measurements before changing the scheduler, CR3 policy or vector-state ABI.

## Metric history

The budget states whether a value is too large today. The history shows how it has grown over time, so that
slow growth is visible before reaching a limit. It resides in `tests/metrics.tsv` plus one file per PR in
`tests/metrics.d/`, one row per PR or version, and is checked in (CI artifacts expire after 30 days).
A file per PR means two open PRs never conflict over the last line of the history (like `changelog.d/`).

- `make test` measures (`tests/measure.sh`, same measurement as the budget) and saves to
  `build/test/metrics.txt`.
- `make metrics-add LABEL="PR #15"` writes the measurement as the PR's row in `tests/metrics.d/pr-15.tsv`
  (running it again replaces the row). This is done in every PR that modifies the kernel, in the same
  commit as the modification. The history is `tests/metrics.tsv` followed by these files, sorted by
  date and PR number. At a release, `python3 -I tests/metrics.py collect` moves them into
  `tests/metrics.tsv`. The column `commit` is the commit measured, with `+`
  if the kernel had changes checked into the same PR.
- `make metrics` displays the progression per metric: value, difference from the previous row, a bar and total
  change. `make metrics KEYS="text_kib bss_kib"` selects metrics.
- CI compares the measurement with the last row (`tests/metrics.py check`). If the size differs, a
  `::notice` is issued as a reminder. It does not fail: a PR changing only docs needs no row.
  RAM is not compared there, since it varies by a few KiB between runs.

The rows before 0.3 step 6 are reconstructed retroactively: each merge commit built and tested with its own
tests and measured with today's `tests/measure.sh`. Before PR #7 there were no tests, so for 0.2.1
only the sizes exist.

## Test areas

| Area | What shall be verified | From version |
|---|---|---|
| Boot | BIOS and UEFI boot to the shell | 0.3 |
| Memory allocation | No overlapping allocations, all freed memory can be recovered, zeroing (K3) | 0.3 |
| Kernel memory protection | W^X audit of all page tables (K1), guard pages, SMEP/SMAP where present | 0.3 |
| Memory isolation | A process cannot read another process's memory (I6) | 0.4 |
| Syscalls | Random and invalid arguments return error code, never kernel crash (I8) | 0.4 |
| Capabilities | Unauthorized operations are denied (I1), no privilege escalation (I2, I3), revocation reaches all descendants (I5) | 0.5 |
| IPC | Malformed messages cannot crash the kernel or service | 0.5 |
| Drivers | A driver crash is isolated and the driver can be restarted. DMA outside assigned region is stopped by IOMMU (I7; `attack-iommu-intel`, `attack-iommu-amd`) | 0.6 |
| Filesystem | Interrupted writes yield latest committed state. Tampered blocks are detected (D1). Nonce rule (D2) | The TFS library |
| Recovery | `tfs-recovery` reads test images from all earlier format versions (D3) | The TFS library |
| Updates | Corrupt, wrongly signed and older versions are denied. A/B rolls back after failed boot | 0.8 |

**The security model is tested, not just features:** every invariant in
[SECURITY_MODEL.md](SECURITY_MODEL.md) shall have at least one test that tries to break it.

## Real hardware (`make iso-hwtest`)

The hardware test ISO runs the self-test case, the stress test and the hardware commands on a real
PC, with every disk read-only, and ends with a PASS/FAIL summary and a machine name: see
[HWTEST.md](HWTEST.md).

The case `hwtest-usb-log` runs the same test in QEMU on every pull request, with a USB stick that has a
`TOREN-LOGS` partition: the test must pass, and its log must be on the stick, whole and in a clean file
system, with nothing outside the partition changed (DOS-235).
`hwtest-skipped-acpi` is the same with 60 extra ACPI tables, more than the kernel keeps: the boot log,
`hwinfo` and the summary's `Warnings` row must all say so, while the plain case must report none (DOS-239).
`tfs-disk-iommu-intel` and `tfs-disk-iommu-amd` give the machine an IOMMU.
`hwinfo` must say that it is on, with what the registers say, and the disk must work as without one. In `tfs-disk-iommu-intel-past` the
virtual disk goes past the IOMMU, which the kernel must notice. `TEST_IOMMU=intel make test` (or `amd`, which takes QEMU 10.2: older ones look for devices behind a PCIe port under the wrong number) runs every x86 case with one, except those that check a computer without one and those on QEMU's older machine type.
`pci-device-legacy-iommu-intel` checks that the memory of a device whose reset fails is free again once the IOMMU has cut the device off,
and that the device stays in quarantine.
`nvme-driver` and `virtio-blk-driver` also leave the device running when its driver is gone: the kernel must reset it, and the next driver work.
There `hwinfo` must also say of two displays and a sound controller which has the screen, how each can be reset and what is in its group.
`tfs-disk-iommu-intel` has devices behind ports that can send everything up, behind ports that cannot and behind a switch. The
log must name just the groups that this gives.
`attack-iommu-intel` and `attack-iommu-amd` let a device copy to and from a page of the kernel. The page must be unchanged, the attempt reported (not required with AMD's: QEMU 8.2's
unit never writes a report; 10.2's does, but not for a detached device), and after
the device is detached it must not reach its old buffer either. `attack-no-iommu` and `attack-iommu-intel-off` (`iommu=off`) run
the same attack and must find the page overwritten, or the first would prove nothing.
The device also sends interrupts: with the IOMMU only its own arrives, not one from an entry that nobody has, that belongs to another
device, or that was taken back. `attack-iommu-intel-dma` and `tfs-disk-iommu-intel-dma` have an IOMMU that cannot check
interrupts: memory must be protected all the same, and `hwinfo` must say what is missing. QEMU lets interrupts of the old format
through also when it is told not to (seen in 8.2), so only the model in `intel.rs` tests that they are refused. A pin that goes by level behind AMD's
is not tested: no device in QEMU has one that Toren uses. The tables are untrusted
input: `tools/kernel-host-tests` runs their parser on damaged ones.

## Crash logs

A crash report gives an address in the program's file. The kernel and the programs on an ISO and on an installed
disk have no symbols (#920), so the build keeps them in `build/symbols/<commit>/`, a file for each program,
and in `selftest/` there the kernel with self-tests. The commit is in the boot banner, `ver` and `hwinfo`:

```
addr2line -f -C -e build/symbols/<commit>/weather.debug 0x12345
```

It names the function. Keep that folder (about 8 MB) together with an ISO that you give to somebody: `make clean`
removes it, and a second build of the same commit writes over it. The files that Cargo built have the symbols too, until the next build.

## Checked arithmetic (`make kernel-lint`)

The kernel modules where system calls arrive (`syscall.rs`, `arch/x86_64/user.rs`, `sysinfo.rs`,
`launcher.rs`, `terminal.rs`, `input.rs`, `ipc.rs`, `spawn.rs`, `elf.rs`, `process.rs`, `cap.rs` and the ring index in `ring.rs`) deny clippy's
`arithmetic_side_effects` (DOS-229). `mm/addrspace.rs` does not: it counts pages in ranges that `page_range` and `user_range_end` checked first. Plain arithmetic that could overflow does not pass CI there: values
from user space use `checked_*` and return an error, intended wrapping is written `wrapping_*`, and an
exception is an `#[expect]` with its reason. `make kernel-lint` runs clippy on all three kernels and the
aarch64 kernel; unused code and values fail too, because in a self-test that can be a check
whose answer nobody looks at. Other clippy warnings are shown but do not fail.

The TFS library denies the lint as a whole, in the clippy step of the CI job `tfs`. `tree.rs` and `cache.rs`
have not been gone through yet and allow it in `tfs/src/lib.rs`. The rest is tracked in
[#640](https://github.com/PsychoTed/Toren-OS/issues/640).

## Fuzzing

- All parsers of external data: ACPI tables, syscall arguments, IPC messages, TFS structures,
  update manifests, (later) network packets and file formats in the search index.
- `cargo-fuzz` for code that can run on Linux (TFS, parsers). Syscall fuzzing inside QEMU from v0.4.

## The TFS library (`tfs/`)

Runs on the host, not in QEMU: `cd tfs && cargo test`. The CI job `tfs` (`.github/workflows/tfs.yml`)
also runs `cargo fmt --check`, `cargo clippy -D warnings`, the randomized tests with 4,096 cases per
property (`PROPTEST_CASES`) and builds `no_std` for `x86_64-unknown-none` and `aarch64-unknown-none`.
The job is independent from the kernel's `qemu` job.
Audit findings for TFS were numbered DFS-001–012 before the rename and continue from TFS-013 (see
CONTRIBUTING.md).

The format (`tfs/tests/format.rs`, see [TFS_FORMAT.md](TFS_FORMAT.md)):

- **Field positions:** encoded bytes are compared with the specification's tables, written as numbers in the test.
  A locked sum over a label with fixed values catches accidental format changes.
- **Corruption:** every single bit flip (32,768 of them) in a label and in a superblock is detected.
- **Reserved fields:** every reserved byte that is not zero is rejected, with the right position.
- **Rules:** metadata pointers without a second copy, unknown algorithms, crypto fields set without encryption,
  wrong sizes, superblocks at the wrong slot in the ring, unknown incompat features, root from a later
  transaction. The encoder refuses to write a superblock that the decoder would reject.
- **Randomized inputs** (proptest): randomized bytes and randomized modifications *behind a valid checksum*
  must never panic, and everything accepted re-encodes to the exact same bytes.

**The image decoder.** In `user/image-decoder/fuzz`, run
`mkdir -p corpus/png && cargo +nightly fuzz run png corpus/png seeds -- -max_total_time=60 -max_len=8192`. The
target compiles the module that the decoder process uses. Most changes to a PNG file break one of its
checksums, so it also tries each file with the checksums put right, and files made around the input. An
accepted picture must be within the limits, touch nothing after its last pixel and not depend on what was in
the memory before. The job `image-fuzz` of the user workflow first runs the saved inputs (`regressions/`).

**The picture viewer.** In `apps/picture-viewer/fuzz`, run
`mkdir -p corpus/picture && cargo +nightly fuzz run picture corpus/picture seeds -- -max_total_time=60 -max_len=8192`.
It gives the app's own decoder PNG and JPEG files as they are, with lower limits so that more are tried in a
second. A file must give the same answer twice, and a picture must be within the limits.

**Sound files.** In `user/toren-audio/fuzz`, run
`mkdir -p corpus/track && cargo +nightly fuzz run -s none track corpus/track seeds -- -max_total_time=60 -max_len=20000`.
Any file must be refused or play to its end, be as long as it says, and play on from any place that is chosen.

**File names.** In `apps/files/fuzz`, run
`mkdir -p corpus/names && cargo +nightly fuzz run -s none names corpus/names seeds -- -max_total_time=60 -max_len=1500 -len_control=0`.
It runs the whole Files app, without a window, on files with names, sizes and times that somebody else chose,
and presses keys and clicks at random while the file service fails now and then. Nothing may stop the app, and
no name in the list may have a character that is not shown. The app has no unsafe code, so the address
sanitizer is off, which makes it many times faster. The job `fuzz` of the apps workflow runs all three.

**Theme snapshots.** In `user/settings-server/fuzz`, run
`cargo +nightly fuzz run theme seeds -- -max_total_time=60 -max_len=65537`.
The user workflow mutates a complete theme and a numeric boundary case.
The isolated reader, private snapshots and fuzz target compile the same parser.
Every accepted input must survive independent binary validation and retain
the same settings after export and reparse.
The extra byte above 64 KiB exercises length rejection.

For the isolated reader, build the ISO with
`USER_FEATURES=shell/test-theme-reader,theme-reader/test-reader` and run
`user/check-gui-control.py` with `--test-settings reader --settings-disk`
and a fresh 64 MiB disk. The shell checks the settings revision across a
panic and a timeout after valid output, a forged height and a successful read.
It checks distinct rejection reasons for syntax, contrast, reserved colours,
oversized files, long strings and overflowing integers. A representable
panel height outside 24–64 still clamps. The same probe saves a validated
candidate and tries to save another under the same ID. It checks that the
original panel field survives and the active theme and revision stay fixed. Fault injection is test-only.

**Fuzzing** (`tfs/fuzz/`, cargo-fuzz and libFuzzer, requires nightly). A separate package with its own
lockfile, so that the library itself only needs stable Rust. Nine targets:

- `format_roundtrip`: label, superblock and block pointer. The checksum is recomputed before decoding.
  Everything accepted must re-encode back to the exact same bytes.
- `node_decode`: the tree node decoder, same requirement (the hook `tree::fuzz_node_roundtrip` exists only
  with `--cfg fuzzing`, which cargo-fuzz sets).
- `tree_ops`: arbitrary operations against a `BTreeMap` on a small device, so that space runs
  out. After an error, remounting gives exact the latest committed transaction.
- `mount_damaged`: a real pool, unencrypted or encrypted, is damaged (bit flips, overwritten and
  copied blocks), mounted (with its keys when encrypted) and used. If mounted, the content must be
  a committed transaction.
- `forged_tree`: a tree of arbitrary nodes where all checksums match, as on a deliberately
  written disk. Keys in wrong order between nodes, shared children, varying depth. Nothing may panic.
- `subtree_ops`: operations on the pool's tree and several subtrees against a model (see
  "Subtrees" below).
- `fs_ops`: file operations against a model (see "Files" below).
- `dir_ops`: directory operations with arbitrary names and paths (see "Directories" below).
- `snapshot_ops`: writes, snapshots, snapshot removal and rollbacks against a model (see
  "Snapshots" below).

Run locally: `cd tfs/fuzz && cargo +nightly fuzz run <target> -- -max_total_time=600`. The CI job
`fuzz` first runs the saved regression inputs (`tfs/fuzz/regressions/<target>/`) and then 60
seconds per target. A finding is saved as an artifact and, once fixed, placed in `regressions/`
together with a regular test. The first run (4 minutes per target, roughly 22 million runs)
found DFS-007. Proptest runs on stable Rust in every CI run.

## TFS: simulation of power losses

The TFS library is tested on Linux against simulated disks (`tfs/src/dev/sim.rs`), which follow the
weak disk contract in `tfs/src/dev/mod.rs`: a write is durable only after a successful
flush, writes between two flushes can reach the disk in any order, and a block can
be half-written sector by sector (512 bytes).

- **`CrashDevice`** has a write cache. `cut_power_after(n)` cuts power at call number
  `n` (that call may still have reached the disk), and `crash_image` returns one of the states the disk may
  leave behind: everything flushed remains, every block written since then has one of its
  versions, and with torn writes roughly every fourth such block is mixed sector by sector.
  The image can become a new `CrashDevice`, so that interruptions *during recovery* can also be tested.
  A discarded block (discard/TRIM) gets zeroes, keeps its old content or gets
  pseudorandom garbage (`DiscardMode` Zeroes/Keep/Random). Default is `Any`, where each block
  gets one of the three independently, so that no test can rely on zeroes after TRIM (DFS-002).
- **`FaultDevice`** produces read errors, write errors and silent corruption (bit flips on read). A write error
  is either indivisible (`fail_writes`: nothing in the call is written) or partial (`fail_writes_partial`:
  the blocks before the failing one are written, then comes `IoError::Medium`, DFS-003).
- **`CountingDevice`** counts reads, writes, flushes and TRIMs. Write amplification is stated in
  thousandths (integer, so that the budget is exact on all machines) and gets a budget when there is
  a filesystem to measure (TFS.md).
- Randomness comes from a seed (`SimRng`, non-cryptographic), so every failure can be reproduced.
  Even the garbage after discard comes from a seed (`set_discard_seed`). Tests that randomize print
  the seed in the error message; proptest prints its inputs (the seed is included) on failure.

The simulator itself is tested against an independent model (`tfs/tests/dev.rs`): randomized workloads with
interruptions at randomized points must yield only allowed blocks (sector by sector with torn writes),
and the tests also require that every allowed version and torn blocks actually *occur*. A too-lenient
simulator would otherwise let the filesystem's tests pass without proving anything.

**The pool** (`tfs/tests/pool.rs`, see TFS_FORMAT.md "Create, mount and commit"):

- `power_cut_at_every_point`: the workload creates the pool and commits 40 transactions (the ring
  wraps around). Power is cut at **every** call (212 points), and for each point five images are
  mounted, three with torn blocks. Requirement: a committed pool can always be mounted, txg is the
  latest committed or the one in progress, the root points to data matching its checksum, and
  the pool can continue to be written to and mounted again.
- `power_cut_during_recovery`: another interruption when the pool is used after an interruption.
- `power_cut_during_create_over_old_pool`: `create` over an old pool with the *same* UUID. An
  interruption must yield only the old pool untouched, no pool or the new one. The test found that a
  partially zeroed ring can otherwise show an older transaction; therefore the labels are zeroed first.
- Fault injection: ring A and label A unreadable, silent corruption in one copy, both labels gone,
  superblock from another pool, write error in the middle of a commit (the pool then refuses to write until
  remounted), unknown ro_compat feature (read-only), wrong device size.
- A commit costs exact two blocks and two flushes (measured with `CountingDevice`).

The tests are verified with intentional bugs: without the first flush in the commit, or without
zeroing the labels, they fail.

**Space allocation** (`tfs/tests/space.rs`): randomized allocations, frees (including of
pointers from disk), commits and TRIMs are compared after each step with a model having a
per-block state: exact same free regions, never overlapping allocations, freed blocks
back exact after 32 committed transactions, blocks in the TRIM queue never allocatable. Also
double free, wrong order, rebuild on mount and that consecutive allocations lie consecutively.
Verified with intentional bugs (too short delay, no coalescing): the tests fail.

**Mounting, rewind and write access** (DFS-004–006, `tfs/tests/pool.rs` and `tree.rs`):
rewind recalculates the mount mode and never grants more write access than the newest superblock;
superblocks with unknown incompat features halt mounting (newest) or grant read-only
(older); two valid, different superblocks for the same txg are never chosen, in any read order, and
the scenario is reproduced without hand-written superblocks (temporary read error + write error between rings);
a read-only pool receives no writes at all (counted with `CountingDevice`), not even from
repair on read; a write error in the tree's nodes renders the pool failed so that the next attempt writes
nothing. Verified with intentional bugs: removing each of the measures fails
at least two tests (the write access check in `Tree::commit` and the one in `Pool::device_mut` cover
each other; both gone fails).

**Rewind and pointers** (DFS-008, DFS-009, `tfs/tests/tree.rs`): three transactions share an inner
node whose child is damaged, and mounting must bypass all three; a root pointer with `psize` larger
than one block is rejected before read (caused panic); a root pointer whose first copy points into
the superblock ring causes zero writes on mount and leaves the ring untouched (repair previously
overwrote it). Scrubbing (DFS-010): only backup copy damaged is found and repaired (John's
variant of the repair test), reported without write on a read-only pool, and a node without an
intact copy does not stop the rest. Verified with intentional bugs: the old "already visited" rule,
a removed pointer check and scrubbing stopping at the first intact copy fail the tests.
Follow-up (DFS-011, DFS-012): the same invalid root pointer in two superblocks must not halt
mounting (the cache hit added the block among the reachable); John's power-loss test for
scrubbing requires that the repair exists in what is guaranteed to survive a cut
(`durable_image`) once reported, and a flush that fails returns an error and zero repaired.

**The B-tree** (`tfs/tests/tree.rs`):

- Randomized insertions, removals, lookups, commits and remounts are compared with a
  `BTreeMap` (remount without commit drops the changes, as in the model). Max 64 cases per
  run, since each case is an entire workload.
- `many_keys_deep_tree`: over 4,000 keys across multiple levels, remount, everything removed and all
  space returned after the delay.
- `power_cut_at_every_point`: 45 transactions with TRIM enabled, power cut at **every**
  call, three images per point (two with torn blocks). Content must be exact the committed
  or in-progress transaction's, and the tree must be able to continue. The workload is long enough that
  TRIM actually occurs (verified).
- `repair_and_rewind`: a damaged copy is repaired on read. Both copies of the newest root
  damaged: mounting rewinds one transaction, and the next gets a higher number.
- `every_ring_txg_survives_trim`: after 45 transactions with TRIM (discard in mode `Any`, three
  seeds), **every** transaction the ring holds can be mounted with exact its model. Catches a too-short
  delay, which the power-cut test does not (it only requires latest or in-progress
  transaction). Verified: `DEFER_TXGS` 29 or lower fails; 30 suffices in practice because the
  TRIM queue delays reuse by one more transaction. We have 32 (the ring's size), thus two
  transactions of margin.
- `write_error_during_commit_keeps_old_or_new`: write error (partial, DFS-003) on each block in turn
  during a commit. After remount, the previous or new transaction exists, intact.
- `write_amplification_budget`: write amplification with 1, 10, 100 and 1,000 changes per
  transaction against a budget (measured value rounded up). The requirement that 1,000 per transaction gives
  at least ten times lower amplification than 1 per transaction shows that batching works.
  The budget must never justify removing copies or checksums. In step 7a, the
  budget for 100 and 1,000 changes was raised (108x and 25x) by decision, since the key grew from 8
  to 17 bytes.

Verified with intentional bugs: old nodes never freed (space does not come back,
budget blown), and TRIM immediately instead of after the delay (the power-cut test shows that an
earlier transaction was destroyed). The tests also found a bug of their own during the work: after a
rewind, the next transaction got the wrong number.

Remaining: millions of randomized operations, full disks and corrupt blocks in trees, once trees and
allocation exist.

**Data values and keys** (step 7a, `tfs/tests/data.rs`):

- `data_values_roundtrip`, `data_value_limits`: sizes around block boundaries up to 128 KiB,
  before and after commit and remount; empty and too large are rejected.
- `leaf_layout_matches_spec`: the leaf's byte positions (key, `vkind`, length, data pointer,
  zero padding) are locked against TFS_FORMAT.md.
- `data_written_once_per_txg`: ten modifications of the same value in one transaction produce one write,
  counted in blocks.
- `replaced_data_blocks_are_freed_and_mount_agrees`: after each transaction, the allocator
  built at mount counts exact the same blocks as used as the live one; all space comes
  back once everything is removed.
- `keys_order_by_object_kind_offset`, `range_matches_model`: key ordering and
  range search (with limit, across multiple levels, whole objects) against a model.
- `corrupt_data_block_is_detected_on_read_and_scrub`: a damaged data block is not noticed at
  mount, but returns an error on read and is counted by scrubbing; other values can be read.
- `data_pointer_outside_data_region_makes_leaf_corrupt`: a leaf with valid checksum but a
  data pointer into the ring counts as damaged; mounting rewinds without writing.
- `data_matches_model` (proptest): mixed values, ranges, commits and remounts.
- `power_cut_at_every_point_with_data`: power cut at every call with data values and TRIM;
  after mount, content is the committed or in-progress transaction, and new writes
  destroy nothing in use.
- `write_amplification_for_data`: values of 128 KiB (like file data) with 1, 8 and 64 per
  transaction: 1.18x, 1.03x and 1.005x (December 2026), with budget.

Verified with intentional bugs: mounting does not count data blocks as used, replaced
data blocks are not freed, no check of data pointers in the leaf, range search skips the
first child and scrubbing skips data. Every bug fails at least one test.
The fuzz targets `tree_ops` (values in leaf and in data blocks, ranges), `forged_tree` (leaves with
arbitrary data pointers) and `mount_damaged` (damaged data blocks: error allowed only for
data values, never wrong content) cover the same.

**Files** (step 7b, `tfs/tests/fs.rs`):

- `files_match_model` (proptest, max 64 cases): create, write, truncate, read, remove,
  commit and remount, with all chunk sizes (4–128 KiB), against a model.
- `create_write_read_reopen`, `reads_past_end_and_partial`, `errors`: basic cases, reading at and
  past the end, the 2^62 limit and invalid chunk sizes.
- `sparse_files_and_zero_chunks`: a write at 1 TiB stores one chunk; holes read as zeroes;
  trailing zeroes are not stored and a chunk with only zeroes is removed.
- `small_chunks_inline_large_in_data_blocks`, `truncate_shrink_then_grow_gives_zeros`,
  `remove_object_frees_everything` (removal does not read the data and all space comes
  back).
- `invalid_inode_and_chunk_are_errors`, `inode_layout_matches_spec`: tampered inodes, too-long
  chunks and a damaged super-record return errors; the inode's byte positions are locked against
  TFS_FORMAT.md.
- `power_cut_at_every_point_with_files`: power cut at every call during writes,
  truncation and removal with TRIM.
- `blocks_written_per_small_change`: blocks written per small overwrite, append and new file in a volume of 3,000
  files, with 1, 8 and 64 changes per transaction, with a budget for each (TFS-013).
- `write_amplification_for_files`: 16 MiB file in a volume, sequential 1.04x; random 4 KiB writes
  31x with 128 KiB chunks and 4.9x with 4 KiB chunks (December 2026), with budget and the requirement that
  small chunks give at least four times lower amplification on random writes.

Verified with intentional bugs: truncation that leaves the end of a chunk behind or removes the
entire chunk, a fast path that drops the end of a chunk, removal that leaves the data,
super-record never written and no check of chunk length. Every bug fails at least one
test. The fuzz target `fs_ops` performs the same operations on a small device so that space runs out.

**Tree nodes in memory** (`tfs/tests/cache.rs`): two small pools get the same 3000 random steps (writes, removals,
commits, discarded transactions, snapshots), one without and one with room for 1, 3 or 40 nodes, plain and
encrypted. Every answer and at last every byte on the disks must be the same. A scrub and a mount find damage that the
memory hides from ordinary reads, and new keys empty it.

**Subtrees** (step 8a, `tfs/tests/subtree.rs`):

- `subtrees_match_model` (proptest): create and remove subtrees, insert (inline and in data
  blocks) and remove in the pool's tree and three subtrees, commit and remount, against a model.
  A refused operation (`NoSubtree`, `KeyExists`) changes nothing. At the end everything is removed,
  and once the TRIM delay has passed the pool has exactly as many free blocks as an empty pool,
  so removing a subtree frees every block it had.
- `subtree_operations_and_errors`, `subtree_layout_matches_spec`: the API and its errors
  (`IsSubtree` for plain-value operations on a subtree key); the leaf entry (`vkind` 2) and
  `type` 3 in the subtree's pointers are locked against TFS_FORMAT.md.
- `root_with_subtree_type_is_rejected`, `nested_subtree_is_rejected`,
  `subtree_child_with_tree_type_is_rejected`: forged trees with matching checksums (a root of
  `type` 3, a subtree pointing at a leaf that holds a subtree, a subtree child of `type` 1) are
  damaged and mounting falls back.
- `subtree_nodes_are_walked_and_scrubbed`: a damaged subtree node makes the tree damaged at
  mount, and scrubbing repairs a damaged copy of a subtree node.
- `power_cut_at_every_point_with_subtrees`: power cut at every call while subtrees are created,
  filled and removed, with TRIM.

Verified with intentional bugs: mounting does not walk subtrees, removing a subtree does not
free its nodes or its data blocks, subtree values allowed inside subtrees, no type check of the
root or of a subtree's child pointers, scrubbing skips subtrees, and plain-value insert or remove
replacing a subtree. Every bug fails at least one test.

**Volumes** (step 8b, `tfs/tests/volumes.rs`; the file and directory tests run in a volume):

- `volumes_match_model` (proptest): create and remove volumes, write files in them, commit and
  remount, against a model; at the end every volume is removed and the pool must have exactly as
  many free blocks as an empty pool.
- `create_list_remove_volumes`, `volumes_are_isolated`: names unique and checked, numbers never
  reused (also after a remount), object numbers and names per volume, removing one volume leaves
  the others intact.
- `salt_is_per_volume`, `volume_layout_matches_spec`: the same name lies under different keys in
  volumes with different salts; the pool super entry and the record are locked against
  TFS_FORMAT.md.
- `forged_volume_metadata_is_refused`: damaged records (version, policy, reserved bytes, length,
  name), a record without its subtree, and a damaged pool super entry give errors, never a panic.
- `removing_a_volume_frees_everything`, `volume_subtree_is_not_a_plain_value`.
- `power_cut_at_every_point_with_volumes`: power cut at every call while volumes are created,
  filled and removed, with TRIM.
- Space accounting (step 8d): after every commit and remount in the volume and snapshot model
  tests, after every power cut, and at the end of the fuzz target `snapshot_ops`, each volume's
  space counter must equal the blocks a walk of its subtrees counts (`count_volume_space`).
  `space_entry_layout_and_counting` locks the entry's bytes and refuses damaged entries and a
  count that would go below zero; `freed_space_is_charged_to_owners` checks the tree level.
  Verified with 12 intentional bugs (one copy per node, data not counted, frees charged to no
  owner in each of the five freeing paths, copies ignored, interior nodes skipped, the counter
  not saved, pending changes ignored, reserved bytes unchecked); every one fails a test.
- Limits (`tfs/tests/limits.rs`): a pool filled to its reserve (partly with data only a snapshot
  holds) removes everything, one file per commit and all at once, and gets every block back;
  one large uncommitted transaction stops at the reserve too; a quota counts the volume and its
  snapshots, stops writes within one change's metadata of the limit, allows removals over it
  and survives a remount with the count exact; a reservation stops other volumes short of it and
  can be written by its volume, and impossible limits are refused. Verified with 10 intentional
  bugs (no reserve, no quota or pool check, other reservations or pending writes ignored, the
  reservation shortcut always taken, no limit validation, data size not counted, the pending
  count stored); every one fails a test.
- Admission counts copy-on-write (`tfs/tests/limits.rs`): appends of 700 B to 64 KiB with
  4 KiB, 64 KiB and 128 KiB chunks, one commit each, on 4 and 8 MiB pools, are refused with
  `PoolFull` before they change anything and never fail a commit; a one-byte append to a 100 KB
  chunk is charged the whole chunk against a quota; the charge is compared between changes
  (inline values take no data block, a changed chunk costs the same wherever the change lies,
  nodes count for the volume and the pool tree's paths only for the pool); on a fragmented pool
  one large uncommitted transaction of 128 KiB values is refused before its commit could run out
  of contiguous room; a commit that still runs out reports `PoolFull` and is discarded. Both new
  admission tests fail on the code before this change. Verified with 17 intentional bugs
  (places not counted by length, contiguity check off, value blocks, sizes or node copies not
  counted, subtrees not walked, height off by one, chunk charged by the bytes written only,
  inline values charged, leaves not counted, nodes left out of the quota or of the pool check,
  pending values or pending blocks ignored, `NoSpace` not mapped, pool-tree paths left out);
  every one fails a test.

Verified with intentional bugs: hash without the salt, removing a volume without its subtree, no
uniqueness check, the next volume number not stored, reserved record bytes not checked, and a
removed volume's state kept in memory. Every bug fails at least one test. The file budget was
raised in this step (John's decision): every commit also rewrites the pool tree's leaf that
points to the volume, 8 KiB per transaction.

**Snapshots** (step 8c, `tfs/tests/snapshots.rs`):

- `snapshots_match_model` (proptest): write and remove files, make, remove and roll back to
  snapshots, commit, remount and *settle* (commit past the free delay, remount, and require the
  free space rebuilt from what is reachable to equal the allocator's: nothing leaked, nothing in
  use freed), against a model; after every operation the volume and every snapshot are compared,
  and a second volume must stay intact. At the end the volume is removed, with or without first
  removing its snapshots one by one (middle first), and the pool must have exactly as many free
  blocks as before the volume existed.
- `snapshot_list_remove_rollback`, `snapshot_handles_are_read_only`: names, numbers, listing,
  rollback (object numbering included), read-only handles that refuse every change and close
  with their snapshot or volume.
- `snapshot_layout_matches_spec`, `forged_snapshot_record_is_refused`: the record is locked
  against TFS_FORMAT.md and the clone shares the volume's root; damaged records give errors.
- `shared_blocks_are_freed_once`: a volume rewritten many times after a snapshot leaves the
  snapshot readable (also after a remount), and removing both gives back every block.
- `clone_and_rollback_rules`: the tree-level rules (no clone without a source or over a used
  key, no rollback to an uncommitted clone or one newer than the volume keeps).
- `power_cut_at_every_point_with_snapshots`: power cut at every call while a volume is written,
  snapshotted, rolled back and its snapshots removed, with TRIM; the volume and every snapshot
  are exactly the committed or in-flight transaction's, and a settle check passes afterwards.

Verified with intentional bugs (17): a change freeing shared nodes or data blocks, freeing walks
that do not stop at the limit (nodes or data), snapshot removal that frees blocks the next tree
holds or fails to free its own, volume removal without de-duplication, rollback that does not
free, keep txg not set at commit, at mount or after a removal, read-only handles that write,
rollback keeping stale volume state, removal of a snapshot with the wrong previous limit,
handles that survive their snapshot or volume, and rollback to a clone newer than the volume
keeps. Every bug fails at least one test.

**Atomic calls** (TFS-014..016, John's external audit 2026-12-11, `tfs/tests/atomic.rs`):

- TFS-014: a failed call never becomes partly durable. A write reads everything first (the
  partial first and last chunks, and `touch` of the path to every key it changes), so an error
  leaves the file as it was; every other change that fails after it has changed part of the
  pending transaction aborts it (`FsError::Aborted`: commits and changes refused until
  `Fs::discard` or a remount), and an object number taken by a failed call is given back. Tested with read errors
  on one block or on every block from one on, and with a disk that fails after `n` reads for
  every `n` until the call succeeds (`FaultDevice::fail_reads_after`): after a failure the
  commit carries nothing of it or is refused, `discard` and a remount both show the state before
  the call, and a write is never aborted. Also for volume, snapshot and limit calls.
- TFS-015: an empty write changes neither size nor times.
- TFS-016: `.` and a trailing `/` after a file give `NotADirectory`, as in Unix.

Verified with 10 intentional bugs (no touch of chunks or of the inode, the abort rule off, a
commit ignoring it, plain-value changes not counted (insert or remove), the object number not
given back, the empty-write case and the directory check removed); every one fails a test. The
pool-level calls read everything before they change anything, so none fails half-way today; the
abort rule there guards later changes and no intentional bug can show it yet.

**Discard after a failed commit** (`tfs/tests/discard.rs`): a failed commit (or `Aborted`) is
dropped in memory by `Fs::discard` / `Tree::discard`, without a mount.

- A commit failing on a write error at every block of the data region (one block, or every block
  from it on, so part of the commit reaches the disk first) is discarded: tree and free/pending
  space equal the last commit, the same change then commits, a remount shows it and a scrub
  finds no bad copy. 200 failed commits in a row keep the free space exact.
- A failed superblock write leaves the durable state unknown: `discard` refuses
  (`PoolError::Failed`) and a mount shows the last commit.
- A volume key staged by a discarded transaction leaves the key table and the ring; if the failed
  commit had started writing the key area the key stays (unused, as after a crash, TFS-024) and
  the next commit writes the area again. A discarded snapshot or clone is never made; a
  discarded snapshot removal restores the snapshot and its keep marks.

Verified with 18 intentional bugs in the new code (allocations not given back or not logged,
uncommitted frees kept, the log not cleared at commit, superblock failure treated as
recoverable, failure not cleared, staged keys or ring kept, the key-area retry lost, root,
pending frees or clones not reset, a failed commit not aborting, handles, keep marks or the
next volume number not reloaded); every one fails a test.

**Encryption** (crypto step 1, format v0.10, `tfs/tests/crypto.rs` and unit tests in
`tfs/src/crypto.rs`):

- Round trip through remounts: inline values, data blocks and a subtree with its owner's key;
  scrubbing reads every sealed copy. A marker written in every kind of value is found on the disk
  of an unencrypted pool and not even in part on an encrypted one.
- Keys at mount: no keys gives `Locked`; a wrong pool or subtree key gives `CryptError::Auth` and
  never falls back to an older (or the empty first) transaction; a missing generation gives
  `MissingKey`; an unencrypted pool is not opened as encrypted. A subtree needs its owner's key
  before it is created; a rotated key applies to new blocks only.
- The nonce rule: one salt per commit, the root carries the salt of its own commit, and after a
  restored disk image every new salt is new. A failing entropy source fails the commit with the
  disk unchanged.
- Damage and forgery: one damaged copy of a sealed root is repaired from the other; a forged
  newer superblock pointing at a plain tree (with or without the feature bit, or with no root) is
  never used; a forged sealed root whose checksum is right stops the mount.
- Unit tests: every field in the associated data, salt, nonce, tag, ciphertext and pool UUID is
  bound (also isolated: two generations with the same key bytes, and the subkey alone); no plain
  text is left in the buffer after a failed open.

Verified with 19 intentional bugs (fixed salt, no nonce counter, a field left out of the
associated data or of the subkey, no wipe on failure, the pointer, superblock, `Locked`,
`NotEncrypted`, owner-key and feature checks off, authentication failure treated as damage, the
pool key used for subtrees, the salt drawn after writing, unknown features at creation, generation
0 when encrypted); 18 fail a test. The 19th, the check that a data pointer in an encrypted tree is
encrypted, cannot be reached from outside: such a pointer can only sit in a leaf that already
authenticated, so only a bug in the writer could put it there.

**Volumes with encryption off** (format v0.12, `tfs/tests/crypto.rs`): a plain owner's subtree is
plain on disk while the rest stays sealed, reads back after a remount without any policy given,
scrubs clean, and a byte changed offline in its data block makes the read fail with `Corrupt`; a
pool without keys never reads a pointer marked as sealed (`tests/tree.rs`). Verified with 7
intentional bugs: the root rule, the plain marking, and skipping decryption of plain blocks are
caught. Four checks cannot be reached from outside: that an interior child, a data block or a
subtree root in a plain leaf follows its parent, and that a reader without keys rejects a sealed
pointer below the root. Every parent is verified by a full checksum or a tag first, so only a bug in
the writer could break them; they stay as guards.

**Key slots** (format v0.13, `tfs/tests/keys.rs`, fuzz target `key_area`):

- Recovery key, password and key file each open a sealed pool; a wrong secret, or a secret of
  another kind with the right bytes, gives `WrongSecret`; without a secret the pool is `Locked`,
  also when every superblock has been rewritten without the encryption bit.
- The recovery slot always stays (the last one cannot be removed); slots run out at 8; Argon2id
  parameters below the floor or above the ceiling are refused; a failing entropy source changes
  nothing. A removed slot stops opening, and an image taken before still opens with it (the
  documented limit).
- Forgery with a fixed checksum: every slot field (kind, parameters, salt, nonce, wrapped key, tag,
  index) and every header field the table binds (sequence, next generation, nonce, table bytes) makes
  the unlock fail; every field checked without a key (version, copy, reserved bytes, counts, slot
  kinds, a pool without a recovery slot) is rejected and the other copy used. A property test changes
  any byte of copy A and fixes its checksum: the pool either opens from copy B with the same keys or
  does not open.
- Copies: one damaged copy, or a torn write (new A with old B, and the other way round), opens with
  the newest keys; both damaged gives `Corrupt`, both gone `NoKeyArea`. Key generations persist, the
  owner writes with its newest one, and a full table (937 generations) round-trips. A golden sum
  locks the layout and the key derivations.

Verified with 17 intentional bugs (slot index, slot head, sequence or next generation left out of
the associated data, the pool UUID left out of the slot key, copy check, newest-copy choice,
last-recovery rule, memory and pass floors, next-generation check, slot-kind filter, owner
assignment at unlock and for a new generation, missing-recovery check, slot reserved bytes, and
the key-area check at mount); all fail a test. The checks on the decrypted table (generations,
flags, a pool key present) cannot be reached from outside: the table authenticates under the master
key first, so only a bug in the writer could break them; they stay as guards. Not tested yet: an
interruption between the two copy writes on the crash simulator (the torn-write cases cover the
states it leaves).

**The file system on key slots** (format v0.14, `tfs/tests/sealed_fs.rs`, unit test
`volume_record_flags`): a system, a normal and an encryption-off volume each read back after a
remount with the recovery key; the two encrypted volumes have generations of their own, different
from the pool key, and keep them; only the encryption-off volume's contents are readable on the
disk, also for writes after a remount; snapshots of both kinds read back and a scrub finds nothing.
The system volume with encryption off is refused before anything is written; encryption off in an
unencrypted pool is refused; the pool is `Locked` without a secret and refuses a wrong password.
Verified with 6 intentional bugs (no generation per volume, the system rule, the flag check at
decode, the system flag not stored, the encryption-off flag ignored at mount, the encrypted-pool
guard at mount); all fail a test.

**Password change and a new master key** (`tfs/tests/keys.rs`, `tfs/tests/sealed_fs.rs`): a
replaced password slot keeps its index, the old password and the old recovery key stop opening and
the new ones open; the last recovery slot refuses a key file, an empty slot and missing parameters
are refused. After `rotate_master` only the new recovery key opens the pool, old and new data read
back, the pool and the volume write with new generations, an old key area put into the new image
cannot open the new blocks (`MissingKey`), an old slot planted in the new area cannot open the new
table (`TableAuth`), and the image taken before still opens with the old secret (the documented
limit). A volume with encryption off stays unencrypted after the change. A failing entropy source,
at the start or half way, changes nothing. Verified with 9 intentional bugs (last-recovery rule on
replace, slots kept, no new generations, the same master key, plain owners lost, the key ring not
updated, no undo on failure, and two in the earlier slot code); all fail a test.

**Re-encryption** (`tfs/tests/keys.rs`, `tfs/tests/sealed_fs.rs`, unit test in `crypto.rs`): with
the smallest budget each step takes one value, resumes at a strictly larger key and writes the same
number of nodes (no node before the cursor is rewritten). After `Fs::reencrypt` only one generation
per encrypted owner and the pool is left, the key ring matches the key table, an old key area in
the new image opens nothing (`MissingKey`), space accounting stays exact, and everything reads back
after a remount and scrubs clean. Exactly the encrypted data is rewritten (a volume with encryption
off is not), and pool-tree leaves holding only plain volumes are resealed by the pool tree's own
step. Retiring keeps generations still used by old data blocks under a rewritten leaf, by nodes of
untouched volumes and by every transaction still in the superblock ring, and each owner's newest
generation even when unused; it refuses an uncommitted tree. A snapshot keeps its generation until
removed. A replaced key ring drops cached ciphers and subkeys of retired keys. Verified with 25
intentional bugs (cursor skip and resume, budget, progress flag, freeing snapshot blocks, data not
rewritten, each source of used generations, the ring on disk not tracked, too few ring commits,
plain volumes or the pool tree skipped, the newest-generation rule, cache and subkeys kept); all
fail a test.

**Recovery words and passphrases** (`tfs/tests/words.rs`): the five 256-bit BIP-39 test vectors
(Trezor's list) both ways; the word list's SHA-256 matches the one published with BIP-39, and it is
sorted and unique in four letters; four letters, any case and any whitespace read back, while three
letters, unknown words, wrong counts and two swapped words are refused; every key round-trips, and
one replaced word never reads as the same key (property tests); passphrase suggestions have the
asked length, refuse lengths outside 4-12 and a failing entropy source, and reach every word of the
list. Verified with 8 intentional bugs (checksum not written or not checked, three letters
accepted, case not folded, biased word choice, count check, bit order, prefix uniqueness); 7 fail a
test. The 8th, the check that a four-letter prefix names only one word, cannot be reached with this
list, which is unique in four letters (tested); it stays for other lists.

**Block checksums** (format v0.11): known BLAKE3 and SHA-384 vectors, both `cksum\_alg` values
encode and decode, an unencrypted BLAKE3 block keeps bits 128-255 in `tag` and both halves count
(`tests/format.rs`, and a pointer with a wrong second half makes the mount rewind in `tests/tree.rs`),
data blocks carry all 256 bits (`tests/data.rs`), a pointer with a
SHA-384 checksum is still verified with SHA-384 (`tests/tree.rs`), and a sealed copy is repaired with
its sealed bytes (`tests/crypto.rs`). Verified with 11 intentional bugs (only the first half checked on read or in the pointer
check, 256 bits written over an encrypted block's tag, the tag rule for plain pointers off, SHA-384 for new blocks, the
pointer's algorithm ignored on read, BLAKE3 not decoded, the wrong 128 bits, authentication failure
treated as damage, repair with the opened bytes, no tag check on read); all fail a test. That a copy
whose checksum is right but whose tag is not leads to the other copy cannot be shown: with a
cryptographic checksum both copies would need the same forged bytes, which then fail alike.

**Directories** (step 7c, `tfs/tests/dirs.rs`):

- `dirs_match_model` (proptest): create files and directories, link, remove, rename (including over
  existing names and between directories), write, commit and remount, against a model of
  the tree. An operation the model says should fail must return an error and change nothing; after
  each operation, the entire tree, each file's `nlink` and each directory's parent are compared.
- `root_exists_and_survives_reopen`, `mkdir_create_lookup_resolve`, `name_rules`,
  `hard_links_and_unlink`, `rmdir_rules`, `rename_rules`: basic and error cases, including that
  a directory cannot be moved into its own subtree and that removing one name for a file with multiple names
  does not remove the file.
- `dirent_layout_matches_spec`, `forged_entries_are_errors`: the bucket's byte positions are locked against
  TFS_FORMAT.md; forged buckets (wrong hash, wrong order, wrong type, object without inode or with
  `nlink` 0) return `InvalidDirent` and no panic, and a parent cycle is stopped.
  `unknown_name_policy_is_refused`: an unknown name policy is not mounted. The unit test `bucket_with_collisions` tests
  buckets with multiple names having a constant hash.
- `power_cut_at_every_point_with_dirs`: power cut at every call while directories are created,
  moved and removed, with TRIM. After mount, the entire tree is exact the committed or
  in-progress transaction's; an interruption while the filesystem is created yields an empty filesystem or none.

Verified with intentional bugs: no check of moving into own subtree, `rmdir` and
`rename` over a non-empty directory, no cross-check of entry type against inode, `nlink`
not decremented or incremented, a replaced file whose `nlink` is not decremented, and parent entry
not updated on move. Every bug fails at least one test. The fuzz target `dir_ops` checks
after each operation that the tree is consistent (each directory reached once, parents and `nlink`
match), that a rejected operation changed nothing and that remounting after running out of space yields
the latest committed transaction.

## The Linux personality library (`linux/`)

Host tests on x86-64 Linux, in their own CI workflow (`linux`). `tests/programs.rs` compiles small programs
twice, against musl (static) and this system's glibc (dynamic), runs each one natively and through the library, and requires the same output and the same
exit status or signal. The library's run is a traced process whose system calls never reach Linux and
whose memory the library builds from nothing (ADR-0042). `edges` prints the answers to about a hundred
odd or invalid calls, so every error number is compared with Linux. Property tests keep the library's map
of the address space equal to what the host really mapped, over random sequences of `mmap`, `munmap`,
`mprotect`, `mremap` and `brk`.

`files` does the same as `edges` for about 200 file calls, and the test also compares the files that both
runs leave (kind, permissions, contents). A row of about 75 BusyBox commands, each starting with what the
one before it left, shows that ordinary tools work; BusyBox (GPL) is only run, from the package
`busybox-static`. `signals` prints what signal handlers see and how waits end, and `pipes` what pipes
answer. `timers` does it for `timerfd`, `watching` for `inotify`, `asking` for calls about users, priorities and locked memory, `stopping` for programs that stop and go on, also at a terminal, `later` for files that are loaded when the program touches them (threads, a signal handler, `fork`, a file that is cut off), `greedy` for a program that takes all the shared memory that it gets while others go on,
`processes` for `fork`, `wait4`, `execve`, groups and the signals between programs, and
`threads` for threads (also 200 at once), `futex` and signals to one thread, `sockets` for pairs of sockets, `eventfd`, `select` and
`epoll`, `names` for sockets that programs find by name, `packets` for sockets that keep messages apart, `memfd` for files in memory and what programs seal them against, `clock` for the clock with and without a system call on several threads, `locks` for file locks, among them four programs that add to one number under a lock. About 40 lines of
BusyBox shell (pipelines, background jobs, traps, scripts) run on top of that. Then come programs as Ubuntu
ships them: Bash scripts with coreutils, `find`, `tar` and Perl, and Python with `subprocess` and with four
processes and with threads that write to one SQLite database, Python's `asyncio` with ten connections at a time and servers
with clients in eight other processes, and `xz` with several threads. `passing` sends open files between programs, `memory` runs code that it makes itself, and
`shared` maps files that several programs share. `windows` is a small Windows program, built with Rust's own linker, that
runs in Wine (LGPL, only run, from the package `wine64`): it prints, writes and reads a file, starts threads and makes code. Only their output is compared; none of their code is in the
repository. At the end of each run
the test host checks that no file, pipe or lock is still held. A property test makes random file, pipe, socket and `epoll` calls with random arguments and checks that the
library keeps its contract with the host and forgets no open file. Another returns from signal handlers
with random stack contents, and a third lets threads wait, wake, move, signal and end each other in random
order and compares who continues with a simple model of the queues.

The QEMU case `linux-programs` runs some of the same programs on Toren: `tests/run.sh` compiles `hello` (static and
position independent) and `edges` with musl and adds them to the image as boot modules, and
`tests/linux_programs.py` types `linux <program>` and requires the same output and exit status as when the
program runs on the host. `hello` also runs from a file that Toren first copies from a FAT
partition, `disk` saves files that a second run and the shell read back, and `threads` does all but its children and
the signal to a thread that computes.
It needs the Rust target `x86_64-unknown-linux-musl`.

The QEMU case `linux-libraries` starts one program. `loading` is linked with the glibc of the computer that runs
the tests, and is copied to Toren with its loader and libraries. It makes code while it runs, and then starts itself again with `execve`.

The QEMU case `linux-typing` starts programs that read the keyboard: `lines` reads lines typed to it, in two threads, and
once more until Ctrl+D. `terminal` asks for the terminal's settings and changes them: a hidden word, and then each
key at once. On the host it runs on a pseudoterminal, with the same keys.

The QEMU case `linux-shell` is about several programs at once. BusyBox (from the package `busybox-static`, only run) runs
`tests/linux_shell.sh` on Toren and on the host, and both must print the same: pipelines, shared open files, how programs end, background
jobs and signals, and then `processes`, `pipes`, `locks`, `sockets`, `timers` and `passing`. `later same` reads a file of 16 MiB through two
mappings and looks at the memory that is left, so a runtime that quietly goes back to copies fails (ADR-0066). An ignored test in `user/tfs-server`
writes the programs to the Toren partition first: typing the commands that copy them took more than half of the case.

The QEMU case `linux-wine` runs a small Windows program (`linux/tests/programs/windows.rs`) through Wine, on Toren and on the
host, and both must print the same. Wine is LGPL software from the package `wine64`, only run here. `tests/wine_files.py` collects
the files it needs. Then `cmd.exe` runs a batch file with all of Wine's background programs, on a second `C:` drive that Wine makes on the host during the
test, and the registry must be in its file afterwards. The case has 768 MiB of memory, since 512 MiB is too little for that. An ignored test in `user/tfs-server` writes them to the Toren partition. The case needs the Rust target
`x86_64-pc-windows-msvc`. SMAP is off: Wine uses `iretq` in its own code, and QEMU before 9.1 reads the program's stack then as if the
kernel did ([fixed in QEMU](https://gitlab.com/qemu-project/qemu/-/commit/0bd385e7e3c33e987d7a8879918be6df7b111ac4)). Real processors do
not. Without `-smap` Wine takes the same page fault over and over.

The QEMU case `linux-windows` starts graphical Linux programs in the terminal window of the desktop and looks at the screen
(`tests/linux_windows.py`): `linux/tests/programs/window.rs`, whose colours are known, and `weston-simple-shm` from the package
`weston` (MIT), which is not in Toren. It checks the pictures, that a part of one can change, a half transparent part with a picture of its own (`wl_subsurface`), five windows at once, the buttons to close and to maximize, that a click and the wheel of a USB mouse reach the program at the right place, that typed keys do, with Shift and without, that a text goes through the clipboard, that a menu opens, stays inside its window and closes, that a program can move, minimize and maximize its own window, and
that the windows go with their program.

The QEMU case `linux-many-windows` opens 24 of the same windows and looks for their buttons in the dock. A second terminal opens 40 more, after which each program must have
one button for all its windows. The secure attention view must open and close over them. Ctrl+C must close the 40, and the others get their own buttons back (ADR-0074).

The QEMU case `linux-gtk` does the same with `linux/tests/programs/gtk.rs`, a small program with GTK 4 (LGPL, only run), which is linked with the
library of the computer that runs the tests (packages `libgtk-4-1`, `foot` and `fonts-dejavu-core`). It has colours that are easy to find. Checked are a text field, a
drop-down list, a button, and the button that closes the window. Then it starts with a title bar of its own:
Toren must draw none, and the bar moves, maximizes and closes the window. After that the Linux terminal `foot` starts `colours.rs` from the same folder in its
window, which reads a line that was corrected with Backspace, hears of Ctrl+C, and ends.

`apps/check-files.py` starts program files from Files, which lie on a FAT disk made for the test: `linux/tests/programs/alone.rs`, both static and
with libraries from a small runtime, prints what it can reach and must find no network and none of the user's files. `window.rs` must show its
window. A text file must be refused, and so must a program without its libraries. The title of the window is not checked. Cancel and Enter in the question must start nothing.

The QEMU case `memory-full` runs `elftest hoard`, which takes all the memory that a program can have, in the terminal window
(`tests/memory_full.py`). Meanwhile the menu and the secure attention view must open and close, and the terminal must take a
command. Another terminal cannot start then, and a notice must say so. When the program has ended, another terminal window must open.

The QEMU case `log-issues` starts the entry "Log issues" of the ISO of `make iso` from a USB stick (`tests/log_issues.py`): a log after
the start and one at `shutdown` must be in `TOREN-LOGS`, with no other byte of the stick changed, and without that partition it must
say so.

The QEMU case `usb-log-save` types `log save` on a USB keyboard, the only keyboard there is (`tests/log_save.py`): with no
stick, with the right one beside another, with two partitions named `TOREN-LOGS` on two sticks and on one, and with a slow
stick that is pulled out during the write. After each the keyboard must work again. A SATA and an NVMe disk are there the
whole time with a partition of the same name. At the end they and the sticks that were not written to must be unchanged to
the last byte, and the right stick must hold one whole file and no change outside that partition.
`apps/check-settings.py` saves from the Settings app, with a USB keyboard, mouse and stick, and checks that the choice about
the hardware log is there after a restart.

`apps/check-install-toren.py` installs Toren with mouse and keyboard in the window of the boot entry "Install Toren OS",
beside partitions like those of Windows, compares the disk before and after, and starts it on its own.

The QEMU case `usb-net` boots Toren with a USB network adapter on a network inside QEMU. `tests/usb_net.py` waits for the
address, pings the router, fetches a short page and one of 200 KB with `fetch`, over HTTP and HTTPS, finds, installs, lists and removes an app with `apps` (from the small repository in `user/toren-flatpak/tests`, with a `packages` and a `shell` built for it by `make test-packages`), does the same and more with a Linux program
(`linux/tests/programs/network.rs`), which must be refused without `--home`, connects three times to the same program as a server (`--listen`), unplugs the adapter, plugs it in again and
pings once more. The web server is `tests/http_answer.py`, which QEMU starts for each connection, with OpenSSL for HTTPS.
Its certificates come from `user/toren-tls/tests/certificates`, so this case has a `fetch` that trusts one of the two authorities there
(`make test-fetch`, built apart from all images); a server of the other must be refused, and a page that is cut off must be reported. In `driver-vm-usb` the
`fetch` of the ordinary image must refuse the first one too. The host tests of
`net-service` try what the case cannot: lost frames, silence, connections that are refused or broken off, and the limits.

In the QEMU case `network-time` the script itself is the network (`tests/net_time.py`): it hands out an address, names
itself as time server and answers with a time in 2031, each time after a stranger's answer with another one. The kernel's
line in the log and the shell's `time` must show 2031, after one question. Then the shell's `udp` sends it a datagram, and must
show its two answers but not what comes from another port. A Linux program looks up a name, which leads to an address outside,
and talks UDP with it.

The cases `driver-vm-pci-iommu-intel` and `-amd` run it with a network card on PCI that Toren lends to Linux (ADR-0067). With `-link` in the name the card
cannot reset itself, and its port does it. With `-reset` no port can either, and it is only stopped. `driver-vm-lend-iommu-intel` kills
`vm-host` four times while Linux uses the card: all memory must come back, and the next guest gets the card. With `-link` it does so twice more with a port that resets nothing, as on some real computers. `driver-vm-refused-*` checks
that with `cards=shielded` no guest gets it without an IOMMU, with one that does not check interrupts, or beside a USB controller that it can reach, and
that `hwinfo` would give the right reason. Without that setting each of them is lent, and the log must say what is missing: the cases with `-no-iommu`, `-dma` and `-beside`.
`install-plain` answers no when the installer asks about such a card, and the installed system must then start with `cards=shielded`; the other installs answer yes. `driver-vm-cards-*` changes the choice seven times while Linux runs: without an IOMMU each change must
take the card or give it back, and with one that shields it the same guest must go on. In `driver-vm-restart-pci-iommu-intel` each new Linux
gets the card of the one before. `make test-driver-vm-attack` has a guest that tells the card to write and read outside its memory and
writes all over its configuration (`tools/driver-vm/try-lend`); the same orders must work inside its memory. Without an IOMMU (`driver-vm-attack-no-iommu`) the attack must succeed, so that what the user is told stays true. It needs a guest that is built first, so
only the workflow `driver-vm` runs it on GitHub. QEMU does not show real resets or how long anything takes.

`make test-driver-vm-sound` does the same for a sound controller and its guest (ADR-0071), one case at a time, since they play in real time (DOS-373): `driver-vm-sound-*` listens to QEMU's recording of a tone and waits
until Toren has the controller back, `driver-vm-sound-play-*` types `sound` into the shell, which plays through the sound service, `driver-vm-lend-sound-*` kills `vm-host` four times while it plays, and `driver-vm-refused-sound-no-iommu` checks that nobody gets
the controller without an IOMMU. `driver-vm-package-sound-iommu-intel` starts the same guest as a driver package (ADR-0071): changed, too long and foreign files, too little
memory, two starts at once, a caller that writes to the files meanwhile and one that is ended in the middle must be refused without losing a page, and the guest must come back three times and then count as failed.
In `driver-vm-attack-sound-iommu-intel` the attacking guest has it instead.
`make test-sound-panel` sets the volume on the desktop with the same guest (`tests/sound_panel.py`): slider, switch and keys, and what a terminal sets.
`make test-driver-package` goes all the way with the same guest as a package that a server has (`tests/driver_package.py`): the desktop says that it fetches a driver, and it runs; the next start takes
it from the disk; turned off in Settings nothing is fetched; a wrong file, on the disk or from the server, is not used; what stopped the computer is not started by itself; and who unticks the
installer's box gets nothing. QEMU has no NVIDIA card, so only the kernel with `test-cases` takes a package for sound.

The case `driver-vm-usb` runs the same script: there the adapter must reach Toren through Linux in the driver VM, on AMD
virtualization that QEMU emulates. In `driver-vm-restart`, and in `driver-vm-restart-hub` with the adapter behind a hub, the kernel kills `vm-host` four times (`tests/driver_vm_restart.py`): three times Toren
must say that there is no network, start Linux again and be online through it, and the fourth time wait ten seconds first (DOS-344). `driver-vm` waits for Linux to start, and `install-virtio` ends by starting it from the installed
disk. The other cases have no guest on their medium. `make test-driver-vm-emulated` and `make test-driver-vm` (with KVM) run
the first two with a guest of your own. `make test-driver-vm-wifi` types `wifi` into the shell (`tests/driver_vm_wifi.py`): a password that is
too short, a network that is not there, the list of those in reach, one that hides its name, a wrong password and the right one, against an access point imitated in the guest.
Its second case, `driver-vm-wifi-known`, has an encrypted disk: the network is remembered, joined again after a restart without a
question, and forgotten. The password may not be readable on the disk, nor the file through `cat`.
`driver-vm-wifi-plain` does the same on a disk that is not encrypted, where Toren must say so before it asks (ADR-0048).
The last, `driver-vm-wifi-lent-iommu-intel`, has a network card that Linux gets from the start, and must search and join all the same.
In the first, Linux's own test driver also asks Toren for firmware (`DRIVER_VM_FIRMWARE`, made by `build-test-guest.sh`), which must arrive whole.
`make test-driver-vm-wifi-panel` does it on the desktop, with the pointer and the panel under the tray's network icon
(`tests/driver_vm_wifi_panel.py`): the list, a wrong password and the right one, the box that remembers the network, a panel that is closed while it connects, leaving, and joining again with
one click, on an encrypted disk and on one that is not. `SCREENSHOTS=<directory>` keeps pictures of it.
None of the passwords may be in the log. It needs a guest that is built first ([tools/driver-vm](../tools/driver-vm/README.md)), so
CI runs it only when that directory changes.

### Windows of Linux programs (`linux/wayland`)

`cd linux/wayland && cargo test`, in the same CI workflow. `tests/programs.rs` runs `weston-simple-shm` and `weston-flower` (MIT,
only run, from the package `weston`), other programs of Weston and the terminal `foot` (MIT) against the library over a real socket, and checks their windows, pictures and how they end
when the user closes them. `PICTURES=<folder> cargo test` saves what they drew. The unit tests cover the protocol's errors and
limits, and a property test sends random requests in random pieces: nothing may panic, every picture must be inside the program's
memory, and no window may be left when the connection ends.

### The session bus of Linux apps (`linux/bus`)

`cd linux/bus && cargo test`, in the same CI workflow. A property test lets three programs do the same random things on this bus and on
`dbus-daemon` (only run, from the package of that name): ask for names and give them up, listen, call, answer and leave. After each step
all three have to have heard the same on both. `gdbus` and `dbus-send` use the bus over a real socket. Random bytes and rules may not make it panic, and a
program that never reads may not fill the memory. That an installed app finds it on Toren is part of the QEMU case `usb-net`.

## Unsafe audit (K5)

Target state; not built yet. `docs/UNSAFE.md` does not exist, and in the kernel only a few modules carry
`#![forbid(unsafe_code)]` (K5 in SECURITY\_MODEL.md is "plan"). The user-mode libraries and the GUI
toolkit already forbid `unsafe` where they can.

- Every module containing `unsafe` is listed in `docs/UNSAFE.md` with justification.
- All other modules have `#![forbid(unsafe_code)]`.
- Every `unsafe` block has a `// SAFETY:` comment stating which precondition holds.
- Miri for the parts that can run on the host.

## Supply chain

- Few dependencies. Every new dependency is justified.
- `cargo audit` (known vulnerabilities) and `cargo vet` (audited dependencies).
- **Reproducible builds:** the same source code shall produce a bit-identical kernel image, so that anyone can
  verify that a signed version comes from the published code.
- Limine is fetched from a pinned version with a verified hash.

## Open questions

- Formal verification (TLA+ or Lean) of the capability tree before v0.5?
