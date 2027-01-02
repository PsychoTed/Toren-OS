# ABI: the interface between kernel and user mode

Status: draft. The first version (ABI v0) is built in v0.4. There is no stability promise before 1.0,
but every change is intentional, versioned and documented in CHANGELOG.md.

## Principles

1. **Language-neutral.** A program in C, Zig, Go or assembly must be able to call the kernel without knowing
   Rust. **Rust's internal ABI and types (`&str`, `Option`, enums with data, `Vec`) are never used in
   the interface.** Everything is fixed-size integers, pointer + length, and structs with explicit
   layout (little-endian, explicit padding, like `#[repr(C)]` with fixed fields).
2. **Handles, not paths.** Syscalls take capability handles (`u32`, index into the process's table).
3. **Versioned.** `abi_version()` returns (major, minor). A syscall's number may never change
   meaning. Changed behavior = new number, the old one remains or is removed in a new major.
   The minor version goes up with every change of the ABI. It is counted from the files in
   [kernel/abi.d](../kernel/abi.d/README.md), one for each change.
4. **Error codes, not text.** The kernel returns numeric error codes and structured events.
   Translation into language happens in user mode (DESIGN.md, i18n).
5. **Few syscalls.** Most things go via IPC to services. The kernel has only what concerns memory,
   threads, capabilities, IPC, interrupts and time.

## Calling convention

| | x86_64 | aarch64 |
|---|---|---|
| Instruction | `syscall` | `svc #0` |
| Call number | `rax` | `x8` |
| Arguments 1–6 | `rdi, rsi, rdx, r10, r8, r9` | `x0`–`x5` |
| Status (0 = ok, otherwise error code) | `rax` | `x0` |
| Return value | `rdx` | `x1` |

Status and value are returned separately, so that a valid value can never be confused with an error.
Strings are UTF-8 as (pointer, length), never null-terminated.

An unknown call number returns `NOT_SUPPORTED`. On x86_64 the processor overwrites `rcx` and `r11`
(`syscall`); all registers other than `rax` and `rdx` are unchanged after the call, the x87 and SSE registers included. The flags IOPL, NT,
RF and VM can never be set by a program.

On aarch64 every register other than `x0` and `x1` is unchanged after the call, the SIMD registers and flags included.

### Startup and faults (x86_64, since 0.4)

- The program starts in 64-bit mode at its entry point with `rsp` = top of the stack (16 KiB, at a
  random address for every process since ABI 0.43, see "Process startup"), all other registers 0 and interrupts enabled. The startup block (below) comes later.
- **x87, MMX and SSE** work in every program (since ABI 0.45), up to the SSE version `cpuid` reports; SSE2
  always exists. Each thread has registers of its own, which survive system calls, interrupts and moves between CPUs.
  A new thread, also one from `thread_create`, starts with the x87 control word 0x037F, MXCSR 0x1F80 (all exceptions
  masked, round to nearest) and everything else empty or zero; it inherits nothing from the thread that made it.
  An exception that the program unmasks itself (#MF, #XM) terminates the process like any other.
  The last x87 instruction, data and opcode pointers may read as zero after a thread switch.
- **AVX** (and AVX2, FMA and F16C) works where the processor has it, with the same rules: each thread has its own registers, and a
  new one starts with zeros. Check `OSXSAVE` and `AVX` in `cpuid` (leaf 1, ECX bits 27 and 28) and bits 1 and 2 of `xgetbv`
  first, as on any system. It is off, and raises #UD as `xgetbv` does, without XSAVE and on a processor that leaks these
  registers between programs because its microcode is too old (ARCHITECTURE.md). AVX-512 and AMX are always off.
- An exception in the program terminates the process and emits the event `USER_FAULT`, unless it is a Linux program whose runtime
  receives it (`thread_upcall`). A syscall whose
  return address does not lie in the user half also terminates the process.

### Startup and faults (aarch64)

- The program starts in EL0 (AArch64) at its entry point with `sp` = top of the stack (16-aligned, always), the
  address of the startup block in `x0`, all other registers 0 and interrupts enabled.
- **Floating point and SIMD** (`v0`–`v31`, `fpcr`, `fpsr`) and `tpidr_el0` work in every program and belong to the
  thread. They start at 0. The program sets `tpidr_el0` itself.
- The counter (`cntvct_el0`), `dc zva` and `ctr_el0` can be used. Cache maintenance by address and the interrupt
  masks cannot.
- Pages that become executable have their instruction cache cleaned by the kernel.
- An exception in the program terminates the process and emits the event `USER_FAULT`.

## Error codes (stable numbers)

| Code | Name | Meaning |
|---|---|---|
| 0 | `OK` | |
| 1 | `INVALID_HANDLE` | The handle does not exist in the process's table |
| 2 | `CAP_DENIED` | The handle lacks the permission |
| 3 | `CAP_REVOKED` | The capability has been revoked |
| 4 | `NO_MEMORY` | The memory budget is insufficient |
| 5 | `INVALID_ARGUMENT` | Invalid argument (address, length, flag) |
| 6 | `WOULD_BLOCK` | Would block and the call was non-blocking |
| 7 | `TIMED_OUT` | The timeout expired |
| 8 | `PEER_DEAD` | The other side in IPC no longer exists |
| 9 | `NOT_SUPPORTED` | Does not exist in this ABI version or on this hardware |
| 10 | `WX_VIOLATION` | Requested mapping would violate W^X |

New codes are added at the end. Numbers are never reused.

## Structured events from the kernel

The kernel writes events, not sentences. Format:

```
u32 event_id     e.g. MEMORY_ALLOCATION_FAILED
u16 severity     debug, info, warning, error, fatal
u16 field_count
u64 timestamp_ns since boot
u32 pid          0 = the kernel itself
fields: (u16 key-id, u8 type, value) × field_count
```

Example: `MEMORY_ALLOCATION_FAILED requested=4096 available=1024 pid=1042`. The shell or a logging service
translates to "Memory allocation failed." in the user's language. Event IDs are stable and
never translated. The panic screen and early boot are exceptions: there the kernel itself writes minimal text,
since no services exist. That text is English only, with stable codes (fault causes such as `stack_guard`,
`exec_nx`), and does not go through the translation table (since 0.5).

### Event IDs (stable numbers, since 0.3)

Defined in `kernel/src/event.rs`. Same rules as the error codes: new ones are added at the end, numbers and
names are never changed and never reused.

| ID | Name | Severity | Fields |
|---|---|---|---|
| 1 | `BOOT_COMPLETE` | info | `version`, `mem_free_kib` |
| 2 | `CPU_EXCEPTION` | fatal | `vector`, `rip`, on page fault also `address`, `reason` |
| 3 | `KERNEL_PANIC` | fatal | `file`, `line` |
| 4 | `MEMORY_ALLOCATION_FAILED` | error | `requested`, `available` (bytes) |
| 5 | `SELFTEST_FINISHED` | info/error | `passed`, `total` |
| 6 | `WX_AUDIT_FAILED` | error | `violations` |
| 7 | `SETTING_CHANGED` | info | `setting`, `value` |
| 8 | `MEMORY_RECLAIMED` | info, warning (with 0) if a core did not leave bootloader memory in time or was parked | `reclaimed_kib` |
| 9 | `SMP_STARTED` | info, warning if fewer cores started than existed | `cpus`, `expected` |
| 10 | `USER_FAULT` | warning | `pid`, `program` (since ABI 0.54), `vector`, `rip` (in a randomly placed image the offset from its start, which is the address in the ELF file, since ABI 0.43), on page fault also `address`, `reason` (since 0.4). Only `pid`, `program` and `reason` = `bad_return_address` when a system call would have returned outside the user half (since ABI 0.54) |
| 11 | `MEMORY_REVOKED` | info | `pid`, `object`, `pages`, `reason` |
| 12 | `WALLPAPER_UNAVAILABLE` | warning | `reason` (`no_decoder`, `base_rejected`, `overlay_rejected`, `no_memory`, `start_failed`, `timeout` with the deadline in ms as `value`, `decoder_exit` with the exit code as `value`, `decoder_fault`). Not logged when the image has no `wallpaper.png` module at all |
| 13 | `PROGRAM_PANICKED` | warning | `pid`, `program`, and if the program told, `file`, `line` (ABI 0.54). The message is not logged: it can quote the user's data (ADR-0046) |

Field keys (`u16`): 1 `version`, 2 `mem_free_kib`, 3 `boot_ms` (reserved), 4 `vector`, 5 `rip`,
6 `address`, 7 `reason`, 8 `requested`, 9 `available`, 10 `passed`, 11 `total`, 12 `violations`,
13 `setting`, 14 `value`, 15 `file`, 16 `line`, 17 `reclaimed_kib`, 18 `cpus`, 19 `expected`,
20 `pid`, 21 `object`, 22 `pages`, 23 `program` (the boot module's name; a program that another
program started is `spawned`).

`reason` for page faults: `stack_guard`, `heap_guard`, `null`, `not_mapped`, `exec_nx`, `write_readonly`,
`user_access` (kernel read or wrote user memory, SMAP), `user_exec` (kernel executed
user memory, SMEP), `other`.

The kernel keeps events in two ring buffers, with the latest 24 from
warning up and the latest 16 below it, which the shell displays as one with
`log` (translated description + untranslated fields) and `log --json`. The shell reads them with `sys_info`
kind 6. JSON form:

```json
{"id":2,"event":"CPU_EXCEPTION","severity":"fatal","time_ms":20,"pid":0,
 "fields":{"vector":14,"rip":"0xffffffff8000a1b2","address":"0x10","reason":"null"}}
```

Addresses are strings in hex, since JSON numbers above 2^53 lose precision in many languages.

## Syscalls in ABI v0 (v0.4, v0.5)

Status: 0–8 exist since 0.4 step 3 (ABI 0.1), 9 since 0.4 step 4 (ABI 0.2), 10–14 since 0.5 step 1 (ABI 0.3), 15–17 since 0.5 step 2 (ABI 0.4), 18–20 since 0.5 step 3 (ABI 0.5). ABI 0.6 (0.5, program loader) adds the startup block, no new syscalls. 21–22 since ABI 0.7 (memory objects); ABI 0.8 adds revocation of mappings (arguments 4 and 5 of 22); 23 since ABI 0.9 (the screen); 24–25 since ABI 0.10 (input); 26 since ABI 0.11 (endpoint binding). ABI 0.12 defines single-use capability admission. 27 since ABI 0.13 (PCI configuration reads), 28 since ABI 0.14 (PCI MMIO). ABI 0.15 distinguishes PCI MMIO probe contention. ABI 0.16 adds assignment-scoped direct DMA allocation (29). ABI 0.17 adds explicit xHCI bus mastering (30). ABI 0.18 adds xHCI MSI binding (31). ABI 0.19 adds keyboard key injection from an `input-source` capability (32); ABI 0.20 adds pointer injection (33) and the wheel axis. ABI 0.21 adds the read-only wall clock (34). ABI 0.22 lets `pci_irq_bind` (31) bind one MSI-X vector on functions without MSI (virtio-blk, DOS-168). ABI 0.23 adds the optional session-launcher startup service without new syscalls. ABI 0.24 adds power-off and restart from a `power` capability (35). ABI 0.25 adds the kernel random generator (36, TFS-026). ABI 0.26 adds user-space process creation (37, 38; ADR-0030). ABI 0.27 adds the `console` capability (39–41) for the shell in user mode. ABI 0.28 adds read-only system information (42) from a `system-info` capability. ABI 0.29 adds the launcher (43) from a `launcher` capability and `process_ctl` op 4 (process id). ABI 0.30 adds the spawn flag `CAPTURE_OUTPUT` with `process_ctl` op 5 (read a child's output), `sys_info` kind 12 (clocks and the RTC date) with console columns and rows in kind 10, and launcher op 8 (the installer). ABI 0.31 lets the caller lend its `console` to the installer (launcher op 8's argument). ABI 0.32 lets launcher op 8 carry the caller's language for the installed disk's `toren/boot.conf` (ADR-0028). ABI 0.33 adds pseudo-consoles for terminal windows: `console_host` (44) on a `console-host` capability (kind 13). ABI 0.34 fills bytes 19 and 20 of `display_info` (23) with the panel's width and height in centimetres from its EDID (0 = unknown). ABI 0.35 adds launcher op 9 (`keytest`). ABI 0.36 adds `irq_line` (45): a firmware-described interrupt line of a device behind an assigned controller (the I2C touchpad's GSI). ABI 0.37 adds kind 1 to `wall_clock_get` (34): nanoseconds since 1970, for file times (DOS-214). ABI 0.38 changes the session launcher request from an app index to a boot-module name with grant bits from the app's manifest (ADR-0036). ABI 0.39 adds endpoint badges (ADR-0037): `cap_badge` (46) mints a badged send capability, `ipc_badge` (47) reads the badge of a received call. ABI 0.40 adds the session-launcher grant bits 2 (`files`) and 3 (`files-rw`) for file picks (ADR-0037). ABI 0.41 adds a second capability to the session launcher's reply: a READ-only `process` handle for the started app, so the desktop can tell a crash from a normal end (DOS-202). ABI 0.42 lets a memory object (21) be 48 MiB, a window buffer of a whole 4K screen, and adds one screen frame to every process's page quota (three to the program given the screen; GUI-123). ABI 0.43 loads static PIE programs and places every image, first stack and startup page at random addresses (DOS-228); no syscall changed. ABI 0.44 adds `mem_read_only` (48), which programs use on their relocated pointer tables (DOS-234). ABI 0.45 lets programs use x87 and SSE (DOS-233); no syscall changed. ABI 0.46 adds `syscall_redirect` (49) and personality 1 in `process_spawn` (ADR-0042). ABI 0.47 adds the session-launcher grant bit 4 (`theme-import`, ADR-0043); no syscall changed. ABI 0.48 adds `mem_protect` (50). ABI 0.49 adds the console key code for Ctrl+D (39); no syscall changed. ABI 0.50 adds `sys_info` kind 13 (skipped hardware data); no new syscall. ABI 0.51 adds virtual machines (51–53, ADR-0044). ABI 0.52 adds `console_size` (54), more console key codes (39) and the size of a terminal window (44). ABI 0.53 adds the flag on demand to `mem_map` (4) and the promised memory to `sys_info` kind 1; no new syscall. ABI 0.54 adds `sys_info` kind 14 (the system log), more arguments to `exit` (1) for a panic, the event `PROGRAM_PANICKED` and the field `program`; no new syscall. ABI 0.55 adds the hardware log: `hw_log` (55) and `sys_info` kind 15. ABI 0.56 lets `mem_protect` (50) make code in a Linux program (ADR-0047) and adds the `new-code` capability (kind 16); no new syscall. ABI 0.57 adds `thread_upcall` (56). ABI 0.58 adds `process_clone` (57, ADR-0050), and the right `EXECUTE` on a `spawner` for it. ABI 0.59 adds launcher op 10 (`log save`); no new syscall. ABI 0.60 adds value 2 of `thread_set_base` (9); no new syscall. ABI 0.61 adds `part` (argument 6) to `mem_map_object` (22), and lets a process map 128 objects instead of 16; no new syscall. ABI 0.62 adds the reason's number to launcher op 10's answer and the session-launcher grant bit 5 (`logs`, ADR-0046); no new syscall. ABI 0.63 adds `wall_clock_set` (58) and the `clock` capability (kind 17, ADR-0056). ABI 0.64 lets a program start with 24 capabilities instead of 16 (the startup block, 37 and 57) and gives the shell of a terminal window `windows` (ADR-0055); no new syscall. ABI 0.69 lets a process have 128 threads instead of 16; no new syscall. ABI 0.70 adds kinds 2 and 3 to `wall_clock_get` (34): the processor's counter; no new syscall. ABI 0.71 lets a process map 1024 objects instead of 128, and its mappings no longer count among its 255 capabilities; no new syscall. ABI 0.72: `mem_protect` (50) can answer `NO_MEMORY` in a Linux program that has made a copy of itself (ADR-0050); no new syscall. ABI 0.73 adds the session-launcher grant bit 7 (`usage`), which gives a `system-info` capability that answers four kinds; no new syscall. ABI 0.74 adds op 6 (label) to `process_ctl` (38), and the label to the process records of `sys_info`; no new syscall. ABI 0.75: `mem_map` (4) can fill the pages that it makes, also with code (ADR-0061); no new syscall. ABI 0.76 adds `sys_info` kind 16 (totals) for the bar of the desktop; no new syscall. ABI 0.77 lets a process have 1023 capabilities instead of 255 (ADR-0023); no new syscall. ABI 0.79 adds `sys_info` kind 17 (the IOMMUs); no new syscall. ABI 0.80 adds to kind 17 what the units do, and an Intel IOMMU is used: the address that `pci_dma_alloc_map` (29) returns is then not the physical one; no new syscall. ABI 0.81 adds to kind 17 whether each unit checks interrupts; no new syscall. ABI 0.82 adds `give_up_syscalls` (59, ADR-0063 step 6): a Linux program that has locked itself in gives up the kernel calls it no longer needs, for good and for every copy it makes. ABI 0.83: a program can lend its pages (21) and others can have them as their own (4) (ADR-0066); no new syscall. ABI 0.86: `notify_signal` (19) without bits answers whether anybody can still get the signal; no new syscall.
Changes after ABI 0.86 have a name instead of a number here, and are listed in [kernel/abi.d](../kernel/abi.d/README.md).
Invalid pointers and arguments always return an error code,
never a fault in the kernel.

| No. | Name | Arguments → value |
|---|---|---|
| 0 | `abi_version` | → `(major << 32) \| minor`, currently 0.53 |
| 1 | `exit` | `code` (32 bits). Terminates the process and all its threads. Never returns. With code 101, a panic, it can also say where (ABI 0.54): `path`, `path_len` (at most 256; 0 = not told) and `line` of the source. The logs take the file's name from it if it is printable ASCII; anything else there is ignored. For every other code the other arguments are ignored |
| 2 | `yield` | Yield the CPU |
| 3 | `debug_write` | `ptr`, `len` (at most 4096, UTF-8) → byte count. `NO_MEMORY` if the kernel cannot allocate the buffer. Temporary: removed when the console becomes a service |
| 4 | `mem_map` | `addr`, `len` (page-aligned), `flags` (bit 0 writable, bit 1 executable, bit 2 on demand, ABI 0.53, bit 3 filled, ABI 0.75, bit 4 to lend and bit 5 lent, ABI 0.83, bit 6 for the windows of ordinary programs, ABI `memory-for-windows`), `source`, `code`, `first` (the last three only with bit 3 or 5; without them they are ignored, and `first` only with bit 5) → page count. Zeroed memory. **Filled:** at most 1 MiB. The pages hold a copy of the `len` bytes at `source` before any thread sees them, and the bytes are read once. If they cannot be read, `INVALID_ARGUMENT`, and nothing is mapped. With bit 1 the pages are code, which needs a `new-code` capability in `code`, as in `mem_protect` with access 5, and the Linux personality; without bit 1 `code` must be 0. Not together with bit 2. **To lend** (ADR-0066): only bits 3 and 4 together. The pages are of the memory for ordinary programs, also in a program that Toren itself needs, so that `mem_create` can lend them. Such a program has them beside its budget: at most half of the machine's memory, and `NO_MEMORY` while ordinary programs have less than a quarter of the machine's memory left, or a sixteenth for the first eighth and at most 256 MiB (ABI `lend-more`; before, that was all). `code` can then be a notification with `SEND`, and `first` bits: the kernel raises them from now on when an ordinary program waits for memory. Its `mem_map`, `mem_create`, `mem_protect` or `process_clone` then takes until enough pages to lend have been given back, at most five seconds, and meanwhile there is nothing more to lend. Only for a program that Toren itself needs, else `INVALID_ARGUMENT`. **Lent** (ADR-0066): bit 5, alone or with bit 1. `source` is a handle to an object from `mem_create` with a `source`, with `READ` and `MAP`, and `first` the page in it to begin with. At most 1 MiB. The caller gets the same physical pages as its own, without write access: they count in its quota, `mem_protect` and `process_clone` work as with any other, whoever writes later gets a copy, and they stay when the object goes. With bit 1 as for filled code. A program that Toren itself needs gets `INVALID_ARGUMENT`. **For the windows of ordinary programs** (bit 6, only with bit 0, ADR-0074): zeroed pages of the memory for ordinary programs, beside the caller's budget, at most 16 MiB in one call. `CAP_DENIED` unless the caller is a program that Toren itself needs and has the screen (`display_info`). `NO_MEMORY` while ordinary programs have less than a sixteenth of the machine's memory left. **On demand:** the kernel zeroes and maps each page when the program, or the kernel for it, first touches it. Nothing else differs: the call fails when it would without the bit, the pages count in the quota at once, and a touch never fails for lack of memory. A program that may not wait at a first touch leaves the bit out. Writable + executable returns `WX_VIOLATION`; executable-only without bit 3 returns `NOT_SUPPORTED`. All or nothing. Since ABI 0.66 a program can have all the memory that the system's reserve and the other programs leave, then `NO_MEMORY` (ADR-0039; 64 MiB and one frame of the screen before, and 16 MiB in one call). A long call works in steps, so other threads run meanwhile, and stops when the process is ended. The programs that Toren itself needs (`programs::TRUSTED`) have a budget instead: 64 MiB and one 4-byte-per-pixel frame of the real screen, for the compositor three frames (GUI-097, GUI-123), and for `tfs-server` what Argon2id needs (user/README.md). The quota is such a budget or, for other programs, all of the machine's memory. It counts mapped pages plus the page-table pages the process's half owns (DOS-038), and a call that would create tables is checked with exactly those. Tables are not given back by `mem_unmap`, only when the process ends. `NO_MEMORY` also on memory exhaustion, including when a page table cannot be created (DOS-034). Quota, mapping and any rollback happen as one unit per address space: concurrent calls never exceed the limit together, and a failed call removes only its own pages (DOS-031) |
| 5 | `mem_unmap` | `addr`, `len` (page-aligned) → removed page count. One TLB shootdown per 64 pages (DOS-037) |
| 6 | `thread_create` | `entry`, `stack` (16-aligned), `arg` (becomes `rdi`, `x0` on aarch64) → thread id. At most 1,024 threads per process since ABI `threads-by-memory` (128 before). `NO_MEMORY` when the process has them, when the system has no place left (one for each MiB of memory, 512 to 8,192, of which 64 are kept for Toren's own services), when the process and its copies (57) have three quarters of those for programs, or when there is no memory for one more. The other threads go on |
| 7 | `clock_get` | → monotonic time in nanoseconds since boot (TSC) |
| 8 | `thread_exit` | Terminates the calling thread; if it was the last one, the process exits with code 0 |
| 9 | `thread_set_base` | `which` (0 = FS, 1 = GS, 2 = the GS of the runtime), `value` (in the user half, 0 is fine) → 0. The calling thread's base for `fs:`/`gs:` addressing (TLS). Another `which` or a value in the kernel half returns `INVALID_ARGUMENT` and changes nothing. A new thread starts at 0. 2 (ABI 0.60, only for a process created with personality 1) changes no base now: from then on the kernel sets the thread's GS base to `value` each time it sends the thread from the program to the runtime (`syscall_redirect`, `thread_upcall`), and 0 stops that. The runtime sets the program's own again with 1 before it goes back. 3 (ABI `code-32-bit`, only for a process created with personality 1 that has given up no system calls, otherwise `INVALID_ARGUMENT`): from now on this thread can run 32-bit code. `value`, below 4 GiB, is the base of its data segment. The selectors are Linux's: 0x23 for the code and 0x63 for the segment, and for all other threads both raise #GP. DS, ES and FS are then kept for the thread, and 0 or 1 set the bases as before. 32-bit code cannot call the kernel: `int 0x80` and `sysenter` raise #GP, and `syscall` raises #UD on Intel's processors and answers -38 in `eax` on AMD's. A new thread starts without it, and `give_up_syscalls` ends it. The FSGSBASE instructions are off (DOS-029), so this is the only way (ADR-0017 requirement 6). On aarch64, 0 sets `tpidr_el0` and 1 is refused with `INVALID_ARGUMENT` |

| 10 | `cap_derive` | `handle`, `rights`, `flags` → new handle. `rights` must be a subset of the handle's (`CAP_DENIED` otherwise); `TRANSFERABLE` may be dropped but not added, `ONCE` may be added. Derivation from an `ONCE` handle returns `CAP_DENIED`. Unknown bits, also above bit 31: `INVALID_ARGUMENT`. Full table, empty budget, depth 64 reached or no kernel memory: `NO_MEMORY`. The new capability is charged to the caller (creator pays) |
| 11 | `cap_revoke` | `handle` (needs `REVOKE`) → number of capabilities freed. Frees every capability derived from it, in any process, but not the handle itself. When the call returns, none of them works (`CAP_REVOKED`) and nothing can be derived below the handle while it runs |
| 12 | `cap_close` | `handle` → 0. Releases the handle (also a revoked one). The capabilities derived from it stay and move up to its parent, so a revocation further up still reaches them |
| 13 | `cap_info` | `handle` → `rights \| flags << 32 \| kind << 40`. Kind 1 = endpoint, 2 = notification, 3 = memory object, 4 = input, 5 = PCI device, 6 = key source, 7 = power, 8 = spawner, 9 = process, 10 = console, 11 = system-info |
| 14 | `endpoint_create` | → handle to a new endpoint with `SEND`, `RECEIVE`, `GRANT` and `REVOKE`, `TRANSFERABLE` |
| 15 | `ipc_call` | `handle` (needs `SEND`, and `GRANT` to carry capabilities), `msg` (descriptor, see below), `deadline` → 0. Sends `len` bytes and up to 4 capabilities and waits for the reply, which replaces the message: `len`, `caps` and `cap_count` are written back, at most `capacity` bytes. The capabilities sent must be `TRANSFERABLE` and are moved (gone from the caller even if the call later fails; derive first to keep one). `PEER_DEAD` if no capability that can receive exists, or the receiving process ended before replying. `INVALID_ARGUMENT` if the receiver accepts fewer bytes than `len` |
| 16 | `ipc_recv` | `handle` (needs `RECEIVE`), `msg` (`len` and `cap_count` must be 0), `deadline` → token for `ipc_reply`. Takes the oldest waiting message; `reply_capacity` is set to the longest reply the caller accepts. Needs 4 free table entries (`NO_MEMORY`) and at most 16 unanswered calls per process. `PEER_DEAD` when the queue is empty and no capability that can send exists |
| 17 | `ipc_reply` | `token`, `msg` → 0. Answers a received call with data and up to 4 `TRANSFERABLE` capabilities (moved). Longer than the caller accepts: `INVALID_ARGUMENT`, the call stays open. Unknown token: `INVALID_ARGUMENT`. `PEER_DEAD` if the caller gave up (deadline) or ended; then nothing moved |

Handles are 32 bits: bits 0–15 index the process's table (at most 4095 entries for an ordinary program and 65535 for one of Toren's own, ABI `memory-for-windows`; 0 is never valid), bits
16–31 are the entry's generation, so a closed handle never reaches a later capability. A handle
argument with any of the upper 32 bits set gives `INVALID_HANDLE`. Rights: read 0, write 1,
execute 2, map 3, grant 4, revoke 5, send 6, receive 7. Flags: transferable 0, once 1. Each process
may have as many capabilities it created alive at the same time as its table has entries. Its mappings of memory objects
do not count among them (they did before ABI 0.71). There are 65536 places for the capabilities and mappings
of all processes, and the last 16384 are only for Toren's own services. All of a process's handles are
closed when its last thread ends ([ADR-0023](adr/0023-capabilities-and-ipc-implementation.md)).

**IPC message descriptor** (40 bytes in user memory, little-endian): `data` u64 (buffer),
`len` u32 (bytes to send; bytes received), `capacity` u32 (buffer size for what arrives, at most
4096), `caps` [u32; 4] (handles to send; handles received), `cap_count` u32, `reply_capacity` u32
(written by `ipc_recv`, must be 0 when calling). **Deadlines** are absolute `clock_get` times in
nanoseconds: 0 = do not wait (`WOULD_BLOCK`; for `ipc_call`: only if a receiver is waiting right now,
and then the reply is awaited without limit), `u64::MAX` = no limit, otherwise `TIMED_OUT` when it
passes (never early, and usually less than 0.1 ms late since DOS-326; a CPU has at most one such interrupt each 50 µs, and a thread
that used much time lately may have to wait for its turn). A thread blocked in IPC leaves when another thread
ends its process. Messages are copied through the kernel (no kernel queue beyond the blocked caller:
[ADR-0023](adr/0023-capabilities-and-ipc-implementation.md)).

For IPC, the declared data range must fit in user space before the operation starts.
Its length is `max(len, capacity)` for `ipc_call`, `capacity` for `ipc_recv`,
and `len` for `ipc_reply`. A zero-length range needs no data pointer.

| No. | Name | Arguments → value |
|---|---|---|
| 18 | `notify_create` | → handle to a new notification with `SEND`, `RECEIVE` and `REVOKE`, `TRANSFERABLE` |
| 19 | `notify_signal` | `handle` (needs `SEND`), `bits` → 0. ORs `bits` into the notification's 64-bit word and wakes the thread that has waited the longest (whoever comes first takes all bits, so the others would find nothing), also when nobody can wait on it any more. `bits` 0 (ABI 0.86, `INVALID_ARGUMENT` before) changes and wakes nothing and only asks if there is still somebody: `PEER_DEAD` when no capability with `RECEIVE` exists, so the program on the other side has ended |
| 20 | `notify_wait` | `handle` (needs `RECEIVE`), `deadline` → the bits that were set, now cleared. Waits while the word is 0 (deadline as for IPC). `PEER_DEAD` when the word is 0 and no capability that can signal exists |

A notification carries no data and has no queue: signals before a wait are merged, never lost. IPC
on a notification, or a notification call on an endpoint, gives `CAP_DENIED`.

**Memory objects** (since ABI 0.7; ADR-0019 G1, requirement 5 below). Shared memory between
processes, as a capability:

| No. | Name | Arguments → value |
|---|---|---|
| 21 | `mem_create` | `pages`, `source` (ABI 0.83; 0 for new pages) → **With `source`** (ADR-0066): the object shares the caller's own `pages` pages from that address, at most 1 MiB. The caller must be able to read them, and neither write nor run them, and they must be of the memory for ordinary programs, else `INVALID_ARGUMENT`. The handle has `READ`, `MAP` and `REVOKE`, `TRANSFERABLE`. Nobody can change what the object holds: an owner that writes to such a page gets one of its own. **With 1 as `source`** (ABI `objects-for-programs`): new zeroed pages of the memory for ordinary programs, beside the caller's quota, for what it keeps for them. Only for a program that Toren itself needs, else `INVALID_ARGUMENT`. At most a quarter of the machine's memory in all such objects of the caller, and `NO_MEMORY` while ordinary programs have less than a sixteenth of it left. The handle is as without `source`. **Without:** `pages` (at least 1, else `INVALID_ARGUMENT`; since ABI 0.66 as many as there are for the program, 12288 before) → handle with `READ`, `WRITE`, `MAP` and `REVOKE`, `TRANSFERABLE`. Zeroed pages, allocated now and never resized. They count against the creator's quota (`mem_map`, with its own pages and page tables, `NO_MEMORY`) for as long as the object exists, also after the capability has been passed on (creator pays) |
| 22 | `mem_map_object` | `handle` (needs `MAP` and `READ`, and `WRITE` for a writable mapping), `addr` (page-aligned), `flags` (bit 0 writable; bit 1 executable gives `NOT_SUPPORTED`, both bits `WX_VIOLATION`), `notify` (a notification handle with `SEND`, or 0), `bits` (raised in `notify` when the mapping is revoked; must be 0 exactly when `notify` is 0, else `INVALID_ARGUMENT`), `part` (ABI 0.61; 0 = the whole object, otherwise the first page in bits 0–31 and the number of pages in bits 32–63, `INVALID_ARGUMENT` if the object does not have them) → page count. Maps all the pages or none. Whoever gets an object from a program that it does not trust says in `part` how much it has room for: the object can be as large as the machine's memory. A page already mapped in the range: `INVALID_ARGUMENT`. The object's pages do not count in the mapper's quota; the page tables the call creates do. At most 1024 different objects mapped in one process (128 before ABI 0.71) and at most 1024 mappings, and 4096 of each in a program that Toren itself needs (ABI `lend-more`) (`NO_MEMORY`). Another kind of object: `CAP_DENIED`. Revoked while the call runs: `CAP_REVOKED`, nothing mapped. At most 64 mappings of one object at a time (`NO_MEMORY`) |

`mem_unmap` (5) removes mapped object pages like any others, also part of a mapping. The pages
belong to the object: they are freed when the last capability is closed **and** the last mapping is
gone, never while a process can still reach them. Rights are per mapping: derive a capability with
`READ` and `MAP` only, and the receiver can map the object read-only and never writable. Closing a
capability does not remove mappings made with it.

**Revocation** (ABI 0.8). A mapping counts as a capability derived *beside* the handle it was made
with (from the same parent). So `cap_revoke` on a capability **above** that handle cuts the mapping
before the call returns; revoking or closing the handle itself, or anything below it, does not. A
mapping made with a root capability (one that `mem_create` returned, also after it was passed on)
cannot be revoked. A cut mapping:

- **read-only:** every page now shows a shared page of zeros, read-only. Reading never faults, the
  data is simply gone; `mem_unmap` removes the pages as usual.
- **writable:** the pages are unmapped; touching them is a page fault like any unmapped address.
- the mapping's notification (if `notify` was given) gets `bits`, and the kernel logs a
  `MEMORY_REVOKED` event (fields `pid`, `object`, `pages`, `reason` `read_zeroed` or
  `write_unmapped`), so both the process and the system know what happened.

Pages the process already unmapped or replaced are left alone; if nothing was left to cut, there is no
notification and no event. Each mapping is tracked page by page: a revocation cuts only the pages
that mapping still maps, also after part of it was unmapped and the same object was mapped there
again through another capability (DOS-056). A mapping whose pages were all unmapped is gone, and
counts no longer towards the 64 mappings per object.

**The screen** (ABI 0.9; ADR-0019: the compositor is a user program). The framebuffer the console
draws on is a memory object over device memory, mapped write-combining. The kernel keeps its root
capability. The shell command `display <program> [args]` starts a program from a boot module with a
capability named `display` in its startup block: `READ`, `WRITE` and `MAP`, not transferable, derived
from the kernel's root. One program owns the screen at a time (a second `display` is refused). While
it does, the console draws nothing (its text still goes to the serial port and is drawn again
later); the shell keeps the keyboard. When the program ends, the kernel revokes everything below its
root: the program's mappings are cut like any revoked writable mapping, and the console redraws the
screen. A kernel panic draws over the program regardless.

| No. | Name | Arguments → value |
|---|---|---|
| 23 | `display_info` | `handle` (the screen, needs `READ`), `buf`, `len` (at least 24, else `INVALID_ARGUMENT`) → 24, the bytes written: `width` u32, `height` u32, `pitch` u32 (bytes per row), `bpp` u8 (24 or 32), then shift and size in bits of red, green and blue (u8 each), the panel's width and height in centimetres from EDID (u8 each, 0 = unknown, ABI 0.34), 3 bytes 0. Any other object, a memory object included: `CAP_DENIED` |

The full declared `display_info` buffer range must fit in user space. The call writes 24 bytes.

The program maps the screen with `mem_map_object(display, addr, MAP_WRITE, 0, 0)`; the page count
covers `pitch × height` bytes. Pixel `(x, y)` is at `addr + y × pitch + x × bpp / 8`.

**The boot picture** (ABI `boot-picture`). With `gui-desktop` on the boot line, and without `boot-text`, `boottrace`, `hwlog` or
`test=`, the boot module `unlock` owns the screen until the desktop does, and the console draws nothing. Its startup block has:

| Name | Object | What |
|---|---|---|
| `display` | the screen, as above | No `input` comes with it: keys go to the console, which decodes them and can be typed in from the serial port too |
| `boot-steps` | notification, `RECEIVE` and `SEND` | Bit 0: keys wait at the console (the program binds `console` to it). Bit 1: the kernel has shown its text, or hidden it. Bit 2: end now. Bit 8 and up: step 0 and up has begun (kernel, devices, disk, network, services, desktop) |
| `boot-asks` | notification, `SEND` | Bit 0: the disk's question is answered, the start goes on. Bit 1: show the text. Bit 2: hide it |
| `console` | as for `unlock` in the other boot entries | Every question and answer is written there too, so the text is complete |
| `tfs-unlock` | only in the second of its two starts | The first start is before the file service |

The pixels stay on the screen between the two starts and until the desktop draws. Exit code 3 means that the text was shown when it
ended; the next start then gets the argument `text=1`. The kernel shows the text by itself when the program ends unasked, when no step
has begun for 60 seconds outside the question, when no desktop starts, and at a panic.

**Input** (ABI 0.10). With the screen, `display` also gives the program a capability named `input`
(kind 4, `RECEIVE`, not transferable). While the program owns the screen, the PS/2 keyboard and mouse
go to its input queue instead of to the console; the serial console stays with the shell. Events are
raw: keyboard layouts are the program's business. The queue holds 256 events; when it is full, new
events are counted as lost and reported as one overflow event before the next ones. When the program
ends, the kernel revokes the capability and the console gets the keyboard back.

| No. | Name | Arguments → value |
|---|---|---|
| 24 | `input_read` | `handle` (input, needs `RECEIVE`), `buf`, `max` (1 to 32) → events written, 16 bytes each; 0 if none are waiting. Never blocks |
| 25 | `input_bind` | `handle`, `notify` (notification with `SEND`), `bits` → 0. Raises `bits` in `notify` whenever events arrive, at once if some are waiting; replaces an earlier binding. `notify` and `bits` both 0 remove it; only one of them 0: `INVALID_ARGUMENT` |

An event: `kind` u8, 0 u8, `code` u16, `value` i32, `time_ms` u64 (since boot), little-endian.

| `kind` | `code` | `value` |
|---|---|---|
| 1 key | scancode set 1 (`0x01`–`0x7F`), plus `0x100` for keys sent with the `0xE0` prefix | 1 pressed, 0 released |
| 2 move | 0 x, 1 y, 2 wheel (ABI 0.20) | change in mouse units; x grows to the right, y grows downwards; wheel positive = up (away from the user), in detents |
| 3 button | 0 left, 1 right, 2 middle | 1 pressed, 0 released |
| 4 overflow | 0 | events lost |

A program waits with `notify_wait` on its bound notification, then calls `input_read` until it returns
0. The kernel's shell supervisor (`user_shell::pump`) moves bytes from the devices to the queue;
it keeps running while a shell command blocks.

**Single-use capabilities** (ABI 0.12). `ipc_call` and `ipc_recv` check the handle, object kind,
and endpoint rights and retire an `ONCE` handle atomically at admission. Errors before admission
leave the handle available. Once admitted, the handle stays retired even if the operation returns
`WOULD_BLOCK`, `TIMED_OUT`, or another error. The admitted operation holds the endpoint
capability node until it returns, subject to normal revocation.

Other object operations reject `ONCE` with `CAP_DENIED` and leave the handle available. This
includes notification operations, memory mapping, display and input operations, and endpoint
binding. Capability inspection, close, and revoke remain available subject to their usual rules.
An IPC transfer moves an `ONCE` capability with the flag intact if it is also `TRANSFERABLE`.

**One wait for many endpoints** (ABI 0.11, GUI-017). A server with an endpoint per client (a
compositor) binds them all to one notification, one bit per endpoint, and sleeps in `notify_wait`
until any of them needs it: no polling.

| No. | Name | Arguments → value |
|---|---|---|
| 26 | `endpoint_bind` | `handle` (endpoint, needs `RECEIVE`), `notify` (notification with `SEND`), `bits` → 0. Raises `bits` in `notify` whenever a call is queued on the endpoint or its last sender goes (the client disconnected), at once if calls are waiting or no sender is left; replaces an earlier binding. `notify` and `bits` both 0 remove it; only one of them 0: `INVALID_ARGUMENT` |

After a wake, the server calls `ipc_recv` with deadline 0 on each endpoint whose bit is set until it
returns `WOULD_BLOCK` (or `PEER_DEAD`: that client is gone). Input can be bound to the same
notification with another bit (`input_bind`).

**Sessions.** `session <compositor> <client>...` (1 to 8 clients, all boot modules) starts the compositor
with `display` and `input`, plus one new endpoint per client named `client1`, `client2`, ... with
`RECEIVE`. Then it starts each client with its endpoint, named `gui`, with `SEND` and `GRANT`. Because
each client has its own endpoint, the compositor knows who called without trusting the message.

**PCI device (ABI 0.13, x86-64).** The supervisor can assign an enumerated
function to one driver at a time. The bootstrap shell exposes that action
as `driver <segment:bus:device.function> <module>`, using the hex address
listed by `acpi`. The module gets a non-transferable `pci-device` handle
with READ (kind 5). The kernel supervisor holds a revocation root above
the driver's grant. `driver revoke <segment:bus:device.function>` revokes
it while the driver is still running. Reads through the retired grant
return `CAP_REVOKED`. Driver exit retires the root automatically. A new
assignment is rejected until any in-flight references to the old one are gone.

| # | Name | Arguments → result |
|---|---|---|
| 27 | `pci_config_read` | `handle`, aligned byte `offset` in 0–4092 → one little-endian configuration dword. Out-of-range or misaligned offsets give `INVALID_ARGUMENT`. The handle must name a PCI device with READ. |

The kernel mediates reads from its read-only ECAM mapping. The capability
grants neither an ECAM mapping nor a configuration write operation.

| # | Name | Arguments → result |
|---|---|---|
| 28 | `pci_map_mmio` (ABI 0.14, x86-64) | `handle`, `bar`, `offset`, `addr`, `len`, `flags` → number of mapped pages. Requires a PCI device handle with READ, and also WRITE for flag 1 (DOS-199; the kernel gives driver classes READ, WRITE and MAP, other assignments READ only). Use BAR index 0–5, a page-aligned byte offset and user address, and a nonzero page-multiple byte length. Flag 0 maps read-only and flag 1 maps read/write. All mappings are uncached and non-executable. Other flags or invalid ranges return `INVALID_ARGUMENT`. Unverified ownership, aliases, BARs overlapping any MCFG ECAM aperture, and protected MSI-X pages return `CAP_DENIED`. A busy PCI probe returns `WOULD_BLOCK` (ABI 0.15). A BAR smaller than a page is mapped only as `offset` 0 and `len` one page: the whole page that holds it, and only if nothing else is in that page (no other BAR or ROM, firmware memory or MSI-X structure, and inside the bridge windows); the BAR starts at its base modulo the page size (DOS-176). |
| 29 | `pci_dma_alloc_map` (ABI 0.16, x86-64) | `handle`, `addr`, `len`, 0, 0, 0 → device address. Requires MAP on the caller's live xHCI device grant and bus mastering off. Maps zeroed contiguous RAM writable, write-back and non-executable at a page-aligned user address. Length is a power of two in pages, from one to 256 pages. The returned range is naturally aligned and below 4 GiB. Malformed or overlapping ranges return `INVALID_ARGUMENT`. Exhausted quota or backing returns `NO_MEMORY`. |
| 30 | `pci_enable_bus_master` (ABI 0.17, x86-64) | `handle`, 0, 0, 0, 0, 0 → 0. Requires MAP on the caller's live PCIe xHCI assignment, memory decoding enabled, committed DMA backing and verified No Snoop disabled. Enables only Command.BusMaster. A busy temporary alias returns `WOULD_BLOCK`. The same request may be repeated while these conditions hold. |
| 31 | `pci_irq_bind` (ABI 0.18, x86-64) | `device`, `notification`, `bits`, 0, 0, 0 → 0. Requires MAP on a live PCI assignment of a driver class (xHCI, virtio-blk, AHCI, NVMe, Intel LPSS I2C) and SEND on a notification. Binds a single vector: MSI where the function has it, otherwise MSI-X table entry 0 (ABI 0.22). Bits must be nonzero. The kernel programs the MSI address and data (or the MSI-X entry) and raises the supplied bits upon interrupt. |
| 32 | `input_push` (ABI 0.19) | `handle`, `keys`, `count` (1 to 32), 0, 0, 0 → 0. Requires SEND on an `input-source` capability (kind 6), which the kernel gives only to input drivers it starts itself (the USB host driver at boot); no syscall creates one. `keys` holds `count` little-endian u16 key entries: bits 0–6 the set-1 scancode (nonzero), bit 7 released, bit 8 the `0xE0` prefix, other bits 0 (`INVALID_ARGUMENT` otherwise). The keys enter the same path as PS/2 keys: the console, or the `input` queue of the program that owns the screen (secure attention key included). All or none: `WOULD_BLOCK` when the kernel's 256-entry queue lacks room. The driver does key repeat itself (USB keyboards have no typematic). |
| 33 | `pointer_push` (ABI 0.20) | `handle`, `dx`, `dy`, `wheel`, `buttons`, 0 → 0. Requires SEND on an `input-source` capability. `dx`/`dy` (x right, y down) and `wheel` (positive = up, away from the user) are sign-extended i32 values; `buttons` bits 0–2 say which of left, right and middle changed and bits 8–10 give their new state (1 = down); other bits 0 (`INVALID_ARGUMENT` otherwise). The events go to the `input` queue of the program that owns the screen as `move` (axis 0 x, 1 y, 2 wheel) and `button` events, merged with PS/2 mouse input; with no screen owner they are dropped. |
| 34 | `wall_clock_get` (ABI 0.21; `kind` since 0.37, 2 and 3 since 0.70) | `kind`: 0 → whole seconds since midnight (0–86399), for a clock on the screen: what the RTC shows, without converting its time zone, or once the network has set the clock (ABI 0.63) what the RTC would show if it went right. 1 (ABI 0.37, DOS-214) → nanoseconds since 1970-01-01 00:00 UTC, for file times: from the network once it has set the clock (`wall_clock_set`), before that from the RTC, whose date and time are taken as UTC. The kernel reads the RTC once for kind 1 (at the first call that finds a valid snapshot) and counts on with the monotonic clock. The value can go backwards when the clock is set. 2 and 3 (ABI 0.70, x86-64) → how much the processor's counter (`rdtsc`) counts in a second, and its value when `clock_get` was 0. `(counter - value) * 1000000000 / rate` is `clock_get`, on every core, without a system call. Both stay the same until the computer restarts. `NOT_SUPPORTED` where that would not give the same time: the processor does not promise a steady rate (and is not a virtual one), a core was seen to have another count than the first when it started, or the kernel has no rate. Any other `kind`: `INVALID_ARGUMENT`. Returns `WOULD_BLOCK` when a valid RTC snapshot is unavailable, and `NOT_SUPPORTED` on platforms without an RTC until the network has set the clock. Use `clock_get` for monotonic deadlines. |
| 35 | `power` (ABI 0.24) | `handle`, `action` (1 power off, 2 restart), 0, 0, 0, 0 → 0. Requires SEND on a `power` capability (kind 7), which the kernel gives only to the desktop compositor it starts (`session --desktop`, name `power`), without GRANT and not transferable; no syscall creates one. A kernel thread then stops the file service (the last answered write is on the disk), stops every user-space driver's device, and powers off through ACPI S5 or restarts (kernel/src/power.rs). The call returns at once; the caller runs until the end. A second request while one runs changes nothing. `INVALID_ARGUMENT` for another action or nonzero arguments 3–6. |
| 36 | `random_fill` (ABI 0.25) | `buf`, `len` (1 to 256), 0, 0, 0, 0 → 1 if a hardware seed source seeded the generator, 0 if only timing jitter did. Fills `buf` with `len` random bytes from the kernel's generator (kernel/src/entropy.rs): BLAKE2s-256 over RDSEED (else RDRAND) output and cycle-counter jitter, then a fast-key-erasure ChaCha20 generator, reseeded with a fresh hardware value and the cycle counter on every call. No capability needed. A value of 0 means the output must not become key material (old CPUs without RDRAND, aarch64 for now). `INVALID_ARGUMENT` for another length, a bad buffer or nonzero arguments 3–6. |
| 37 | `process_spawn` (ABI 0.26) | `spawner`, `request`, `request_len` (must be 48), 0, 0, 0 → handle to a `process` capability (kind 9) with `READ`, `WRITE` and `GRANT`, `TRANSFERABLE`. Requires `SEND` on a `spawner` capability (kind 8), which only the kernel creates. One with `SEND` is not transferable; one with only `EXECUTE` (ABI 0.58) is for `process_clone`, and may be; each spawner object admits a fixed number of live children (`WOULD_BLOCK` when used up; a unit returns when a child has fully ended). The request (little-endian): image handle u32 (a `Memory` capability with `READ`, RAM only), flags u32 (bit 0 `KILL_ON_CLOSE`; bit 1 `CAPTURE_OUTPUT`, ABI 0.30: the child's `debug_write` text is kept for the parent, at most 4096 unread bytes, instead of going to the console; more is dropped and reported by op 5; any other bit `INVALID_ARGUMENT`), image length u64 (1 to the object's size), personality u32 (0 = native; 1 = Linux since ABI 0.46: the child may call `syscall_redirect`, and is a native process until it does; else `NOT_SUPPORTED`), grant count u32 (at most 24; 16 before ABI 0.64), grant table pointer u64, arguments pointer u64, arguments length u64 (UTF-8). A grant is 40 bytes: name `[u8; 24]` (UTF-8, padded with 0, not empty, unique), handle u32, rights u32, flags u32, reserved u32 = 0. Each granted capability must be `TRANSFERABLE` and not `ONCE`, and the rights a subset of its own (`CAP_DENIED`); the child gets a capability derived under it, so the caller can revoke it. The kernel copies the ELF header and program header table out of the object and checks them on that copy (rules and codes as in "Process startup"), then copies the segments into the child's own pages; the child never maps the object. Every spawned process is named `spawned`; `process_ctl` op 6 gives it a label beside that. Nothing is created when any check fails. |
| 38 | `process_ctl` (ABI 0.26) | `handle` (a `process` capability), `op`, `a`, `b` → see op. 1 status (`READ`, `a` = `b` = 0): 0 while the child runs, else kind in bits 32–39 and value in bits 0–31: 1 exited (code), 2 fault (vector), 3 bad return address, 4 killed. 2 kill (`WRITE`, `a` = `b` = 0): the child ends through normal teardown with status killed; an ended child keeps its status. 3 bind (`READ`): raise bits `b` in notification `a` (`SEND`) once the child has fully ended (threads gone, capabilities closed), at once if it already has; `a` = `b` = 0 removes the binding. 4 id (`READ`, `a` = `b` = 0, ABI 0.29): the child's process id, as `ps` and `cap list` show it. 5 output (`READ`, ABI 0.30): copy at most `b` bytes of the captured output to buffer `a` and remove them from the kernel's copy; `b` = 0 only asks how many wait. Value: bytes copied (or waiting), with bit 63 set if output was ever dropped; `NOT_SUPPORTED` for a child spawned without `CAPTURE_OUTPUT`. The text may end inside a UTF-8 character when the buffer is full. 6 label (`WRITE`, ABI 0.74): the `b` bytes at `a`, at most 32 of printable ASCII without a space first or last (`INVALID_ARGUMENT` otherwise), are what `sys_info` calls the child from now on; `b` = 0 removes it. `handle` 0 is the caller itself, which only a process with personality 1 may label (`CAP_DENIED`), since it can become another program. Whoever starts a program, or the program itself, chooses the label, so it must never decide anything and is always shown with a sign that the process is a spawned one. Another op: `INVALID_ARGUMENT`. With `KILL_ON_CLOSE`, closing the last capability to the handle kills the child. |
| 39 | `console_read` (ABI 0.27) | `handle` (a `console` capability, kind 10, with `READ`), `buf`, `max` (1–32) → keys written, u32 little-endian each (see "Console keys"); never blocks, 0 = none waiting. The buffer is checked before any key is taken. The queue holds 512 keys; more are dropped |
| 40 | `console_bind` (ABI 0.27) | `handle` (`READ`), `notify`, `bits` → 0. Raise `bits` in notification `notify` (`SEND`) when keys arrive, at once if some wait; replaces an earlier binding; `notify` = `bits` = 0 removes it |
| 41 | `console_write` (ABI 0.27) | `handle` (`WRITE`), `ptr`, `len` (at most 4096, UTF-8) → bytes written. Writes on the text console. Honoured escapes: SGR `ESC [ <n;…> m` (0/39 normal, 1/37/97 bright, 2/90 dim, 32/92 green, 36/96 cyan, 33/93 yellow, 31/91 red; the last colour code wins), `ESC [ 2 J` (clear the screen, cursor to the top left) and, since ABI 0.49, the sequences that move the cursor or erase (see "Moving the cursor"). Every other escape sequence and control character except `\n`, `\r`, `\t` and backspace is dropped |
| 42 | `sys_info` (ABI 0.28) | `handle` (a `system-info` capability, kind 11, with `READ`), `kind`, `buf`, `len`, `arg`, 0 → bytes the full answer needs. Writes the answer's records (see "System information") into `buf`, whole records only, at most `len` and at most 64 KiB; a value above `len` means the answer was cut. `arg` is a pid for kind 5 (0 = every process), the first line's number for kinds 14 and 15 (0 = from the oldest) and must be 0 for the others. `INVALID_ARGUMENT` for an unknown kind, a bad buffer or a nonzero unused argument; `NO_MEMORY` if the kernel cannot build the answer. Only the kernel creates `system-info` capabilities (for the user shell, the log worker and, limited to four kinds, the Performance app: "Session launcher", bit 7, and to the three logs, the Event Viewer: bit 8, ABI 0.78; since ABI 0.76 also for the managed desktop, limited to kind 16); they are not transferable. `CAP_DENIED` for a kind that a limited one does not answer |
| 43 | `launch` (ABI 0.29) | `handle` (a `launcher` capability, kind 12, with `SEND`), `op`, `in`, `in_len`, `out`, `out_len` → see op. `in` is 8 to 4096 bytes: a `u64` argument, then zero or more UTF-8 strings separated by one zero byte (see "Launcher"); the kernel copies it once and checks it before use. `out` gets at most `out_len` bytes. `INVALID_ARGUMENT` for an unknown op, a bad buffer, a malformed request or a name that is not a boot program; `NO_MEMORY`; a failed start as below. Only the kernel creates `launcher` capabilities (today for the user shell); they are not transferable |
| 44 | `console_host` (ABI 0.33) | `handle` (a `console-host` capability, kind 13), `op`, `a`, `b` → see op. 1 input (`WRITE`): type `b` (1–32) key records from buffer `a`, u32 little-endian each, in the format of "Console keys" (a control character, a surrogate or an unknown editing key is `INVALID_ARGUMENT`); value = keys taken, the rest did not fit (`WOULD_BLOCK` if none did). 2 output (`READ`): move at most `b` (1–4096) bytes of the shell's output to buffer `a`, never half a UTF-8 character; value = bytes, 0 if none wait; the whole buffer is checked first. 3 bind (`READ`): raise bits `b` in notification `a` (`SEND`) when output arrives or the shell has ended, at once if either is so; both 0 remove it. 4 size (`WRITE`, ABI 0.52): the window has `a` columns and `b` rows (1–65535 each); a change raises the notification that the shell gave for keys. Input answers `PEER_DEAD` once the shell has ended, output once it has also been drained. Another op: `INVALID_ARGUMENT`. See "Pseudo-consoles" |
| 45 | `irq_line` (ABI 0.36, x86-64) | `device`, `op`, `notification`, `bits`, `gsi`, `mode` → 0. Requires MAP on a live PCI assignment of a class whose devices interrupt through lines that firmware describes (today Intel LPSS I2C). Op 1 bind: raise `bits` (nonzero) in `notification` (`SEND`) when I/O APIC pin `gsi` fires; `mode` bit 0 level-triggered, bit 1 active-low, as the device's ACPI `Interrupt` descriptor says. Ops 2 (ack) and 3 (unbind) take zeros for the other arguments. See "Interrupt lines" |
| 46 | `cap_badge` (ABI 0.39) | `handle`, `rights`, `flags`, `badge`, 0, 0 → new handle. Mints a **badged** child of an endpoint capability (ADR-0037): `handle` must be an endpoint capability with `RECEIVE` that has no badge itself (`CAP_DENIED` otherwise, also for any other kind and for an `ONCE` handle); `badge` is any value but 0, and `rights` a subset of the handle's without `RECEIVE` (`INVALID_ARGUMENT` for 0, for `RECEIVE` and for unknown bits). Flags as for `cap_derive`. The child sits below `handle` in the derivation tree, so revoking `handle` or anything above it reaches it. Everything derived from a badged capability keeps its badge, transfers keep it too, and its holder cannot read it (`cap_info` does not report it). Full table, budget or depth: `NO_MEMORY` |
| 47 | `ipc_badge` (ABI 0.39) | `token`, 0, 0, 0, 0, 0 → the badge of the capability through which the open call `token` (from `ipc_recv`, not yet answered) was made; 0 if it had none. A token this process does not hold open, or nonzero arguments 2–6: `INVALID_ARGUMENT`. A server mints one badge per client object (a granted file, a session), and looks up its own state by the badge instead of trusting anything in the message |
| 48 | `mem_read_only` (ABI 0.44) | `addr`, `len` (page-aligned), 0, 0, 0, 0 → page count. Takes write access away from the process's own pages in the range; no call gives it back (`mem_unmap` still removes them). All or nothing: `INVALID_ARGUMENT`, and nothing changed, if a page is not mapped or belongs to a memory object, a device or a DMA buffer. When it returns no core can write to them |
| 49 | `syscall_redirect` (ABI 0.46, x86-64) | `entry`, `code`, `len`, 0, 0, 0 → 0. From now on a `syscall` instruction of this process outside `code..code + len` (any bytes, not only whole pages) does not call the kernel: the program continues at `entry` in user mode. There `rcx` is the address after the instruction and `r11` the flags, as the processor put them, DF, TF and AC are clear, and every other register (also `rsp`, FS, GS, x87 and SSE) is unchanged (but see `thread_set_base` for GS). Calls from the range are native, as all are before this. Only for a process created with personality 1 (`NOT_SUPPORTED` otherwise), once, and while it has one thread; threads made later follow it too. The range must lie in the user half, not be empty, and contain `entry` (`INVALID_ARGUMENT`; also for a second time, for more than one thread and for nonzero arguments 4–6). Nothing takes it back. The process has the same capabilities as before: it decides only where its own code continues |
| 50 | `mem_protect` (ABI 0.48) | `addr`, `len` (page-aligned), `access` (0 none, 1 read, 3 read and write, 5 read and execute), `code` (only for access 5, otherwise 0), 0, 0 → page count. Changes what the program may do with its own pages from `mem_map`. What they hold stays, also without access, and they count against the quota as before. An access that the pages do not allow is a page fault, which ends the process; a system call with a buffer there gets `INVALID_ARGUMENT`. All or nothing: `INVALID_ARGUMENT`, and nothing changed, if a page is not mapped, did not come from `mem_map` (the image, the first stack, the startup page, memory objects, devices, DMA buffers) or was locked by `mem_read_only`. Write or execute without read, and unknown bits: `INVALID_ARGUMENT`. `NO_MEMORY` (ABI 0.72), and nothing changed: the program asks to write to pages that it shares with another process since `process_clone`, that none of them could write to, and there is no memory for the copies that a write would need. Only a process with personality Linux can have such pages, so native programs never get it. **Execute** (ABI 0.56, ADR-0047) takes a `new-code` capability (kind 16, with `EXECUTE`) in `code`, and works only in a process with the Linux personality: `NOT_SUPPORTED` in others. Together with write it is always `WX_VIOLATION`. If another thread takes some of the pages away during a call that makes or ends code, the answer is `INVALID_ARGUMENT` with some pages changed. When it returns every core uses the new access |
| 51 | `vm_create` (ABI 0.51, x86-64, feature `hypervisor`) | `creator` (a `vm-creator` capability, kind 14, with `SEND`), `description` (address of 12 u64, see "Virtual machines"), 0, 0, 0, 0 → handle to a virtual machine (kind 15) with `EXECUTE` and `SEND`. `INVALID_ARGUMENT` for a description that breaks a rule, `CAP_DENIED` for memory without `READ`, `WRITE` and `MAP`, `NO_MEMORY` over the page quota, `NOT_SUPPORTED` without virtualization or with it turned off in the firmware |
| 52 | `vm_run` (ABI 0.51) | `vm` (`EXECUTE`), `exit` (address of 24 bytes), 0, 0, 0, 0 → 0. The calling thread is the guest's CPU until something needs the program, which `exit` then describes. `WOULD_BLOCK` if another thread is in `vm_run` with this guest, `CAP_REVOKED` for good once some of the guest's memory has been revoked |
| 53 | `vm_interrupt` (ABI 0.51) | `vm` (`SEND`), `vector`, 0, 0, 0, 0 → 0. From any thread. Vectors 16–255: the guest gets this edge-triggered interrupt, and wakes if it is idle. Vector 0: `vm_run` returns with exit 5, now or when it is next called |
| 54 | `console_size` (ABI 0.52) | `handle` (a `console` capability with `WRITE`) → how many characters fit, columns in the upper 32 bits and rows in the lower; 0 if a terminal window has not told yet |
| 55 | `hw_log` (ABI 0.55, ADR-0046) | `op`, `a`, `b`, 0, 0, 0. Op 0, one step of a driver: `a` = `buf`, `b` = `len` (at most 200, UTF-8 without control characters) → 1 if the hardware log is on and the caller is one of the kernel's own drivers or services, else 0, and then nothing is read or kept. With `len` 0 it only asks. Op 1, on and off: `a` = a `system-info` capability with `READ`, `b` = 1 on, 0 off → 0; `NO_MEMORY` if there is no room for the log. What it holds stays after off |
| 56 | `thread_upcall` (ABI 0.57, x86-64, ADR-0049) | `op`, `a`, `b`, 0, 0, 0. Only in a process created with personality 1 (`NOT_SUPPORTED` otherwise). **0, receive:** `handler`, `area` → the calling thread's number. From now on the program's exceptions and interruptions in this thread do not end the process: the kernel writes 22 u64 to `area` (rax, rbx, rcx, rdx, rsi, rdi, rbp, rsp, r8–r15, rip, rflags; then 0, or for 32-bit code its CS and, 16 bits up, its SS (ABI `code-32-bit`; 21 words without this one before); then the exception's number, or 0x100 for an interruption; its error code; and the address of a page fault, otherwise 0) and the thread goes on at `handler` in user mode. There the CPU runs 64-bit code, `rdi` is `area`, DF, TF and AC are clear, and every other register, also `rsp`, is the program's (but see `thread_set_base` for GS). The handler loads the registers itself; there is no call to go back. `handler` must be in the range from `syscall_redirect`, and `area` 8-aligned in the user half (`INVALID_ARGUMENT`). Both 0: faults end the process again. An exception in that range always ends the process, and so does one when `area` cannot be written, with the fault that the program had (for an interruption: a page fault at `area`, reason `upcall_area`). For an address in the kernel's half the error code always says that the page is there. A new thread starts without a handler. **1, interrupt:** `thread` (a number from `thread_create` or op 0, in this process), `time` → 0. Interrupts the program in that thread once when `clock_get` shows `time`: 0 for now, `u64::MAX` for never; replaces the time from before. It comes with an interrupt that the CPU takes while the program runs, at the first tick (every 10 ms) after that time, and waits while the thread is in the range from `syscall_redirect`. Without a handler nothing happens. **2, end:** 0, 0. The process ends with the last exception that this thread's handler got, reported as if it had none. Returns only if there was none (`INVALID_ARGUMENT`) |
| 57 | `process_clone` (ABI 0.58, x86-64, ADR-0050) | `spawner`, `request`, `request_len` (must be 48), 0, 0, 0 → handle to a `process` capability, as from `process_spawn`. Requires `EXECUTE` on a `spawner` capability, and a caller with personality 1 (`NOT_SUPPORTED` otherwise). Starts a copy of the calling process. Request, little-endian: `entry` u64, `stack` u64 (16-byte aligned), `arg` u64 (for `rdi`), `flags` u32 (as `process_spawn`), `grants` u32 (at most 24; 16 before ABI 0.64), `grants_ptr` u64 (entries as for `process_spawn`; the names are not used), `handles_ptr` u64. The copy has the caller's own pages at the same addresses, with the same access and contents, one thread that starts at `entry` with no other registers set, and personality 1. It has no mappings of memory objects, no capabilities but those listed, and no redirection of system calls or handler for faults. Its handles for the listed capabilities, u32 each, are written to `handles_ptr` in the copy's memory. The pages are shared until one of the two writes to them, which neither notices; both count them in full. `NO_MEMORY` if the memory for copying all of them later cannot be promised, and `WOULD_BLOCK` if the spawner's budget is used up. Then nothing was made |
| 58 | `wall_clock_set` (ABI 0.63, ADR-0056) | `clock` (a `clock` capability, kind 17, with `SEND`), `unix_ns`, `at`, 0, 0, 0 → 0. At the monotonic time `at` (`clock_get`) it was `unix_ns` nanoseconds since 1970-01-01 00:00 UTC. `INVALID_ARGUMENT`, and nothing changed, for a time before this version of Toren or after 2099, an `at` that has not been yet, or nonzero other arguments. The RTC is not written. A step of a second or more is logged. Only the kernel creates the capability, for `net-service`; `time=off` leaves it out |
| 59 | `give_up_syscalls` (ABI 0.82, ADR-0063) | `mask`, 0, 0, 0, 0, 0 → 0. The calling process gives up every system call whose number has its bit set in `mask` (bit N for call N): from now on that call returns `NOT_SUPPORTED` without doing anything, for this process and for every copy it makes with `process_clone` (57). The mask only grows; nothing takes a call back. There is no bit for call 64 and above, which stay: `vm_unmap` (64) and `protection_set` (65) need capabilities that such a process does not have. Only for a process created with personality 1 (`NOT_SUPPORTED` otherwise), and only while it has a single thread (`NOT_SUPPORTED` otherwise), as `syscall_redirect` (49) also requires: each CPU keeps its own copy of the mask that the scheduler refreshes only at a switch, so a thread on another CPU could keep a stale copy and still make a given-up call after this returned; with one thread only the calling CPU runs the process. Later threads and copies inherit the mask and so get it when the scheduler first runs them. `INVALID_ARGUMENT` for nonzero arguments 2–6. A Linux program calls this after it has locked itself in (chroot to an empty folder, no network), while it is alone, to drop the kernel calls it no longer needs, so that even its own runtime cannot make them: a seccomp equivalent that the confined code cannot undo |
| 60 | `vm_lend` (ABI `vm-lend`, ADR-0067) | `vm` (`EXECUTE`), `device` (`pci-device` of a network card or, for ADR-0071, of a sound controller, all of READ, WRITE and MAP), `base` (guest address, whole pages), `bars` (96 bytes), 0, 0 → 0. Before the guest first runs, and for at most four cards, each with a `base` past the BARs of those before. The card reaches all of the guest's memory at the guest's addresses, and nothing else, unless nothing shields it (below). Its BARs in memory are put one after another from `base`, each aligned to its size, and `bars` gets six pairs of u64: address and size, 0 for those that are not there. A page that is not only the card's, or has its MSI-X table, is left out, and the guest leaves `vm_run` when it touches it |
| 62 | `pci_config_write` (ABI `pci-config-write`, ADR-0067) | `device` (WRITE), `offset`, `value` (32 bits), 0, 0, 0 → 0. For the program that lends a card to its guest. A Broadcom Wi-Fi card: `0x80` gets a multiple of 4096, `0x98` gets 1. An NVIDIA graphics card (ABI `lend-graphics`): `0x704` gets 0. Every other device, offset and value gives `CAP_DENIED`. `WOULD_BLOCK`: the kernel's window to the configuration is in use, try again |
| 63 | `vm_map` (ABI `vm-map`, ADR-0071) | `vm` (`EXECUTE`), `memory` (a memory object with READ, WRITE and MAP, no device memory), `start` (guest address, whole pages, from 4 GiB up to 256 GiB), `pages` (as many as the object has, so that one from another program takes no more room than expected), `use` (0: a program's memory, 1: the guest's own, which may hold code), 0 → 0. The guest, which may be running, and every card it has been lent reach the object there; see "Memory that comes and goes". `INVALID_ARGUMENT` over another area, outside the range, with another number of pages or another `use`, `NO_MEMORY` over the page quota or with 16384 areas, `CAP_DENIED` for a guest with a card that nothing shields |
| 64 | `vm_unmap` (ABI `vm-map`) | `vm` (`EXECUTE`), `start`, 0, 0, 0, 0 → 0. Takes back all that `vm_map` gave at `start`. When it returns, neither the guest nor its cards reach it. `INVALID_ARGUMENT` if no area starts there, `CAP_REVOKED` if the guest has been stopped for good, also because a card did not let go |
| 65 | `protection_set` (ABI `protection-set`, ADR-0075) | `protection` (a `protection` capability, kind 18, with `SEND`), `which`, `value`, 0, 0, 0 → 0. Changes what programs are protected from, while they run. `which` 1, how the threads of a core share it: 1 only one of them works, 2 two programs are never on the same core, 3 only programs that have given up system calls (59) and virtual machines are kept off others' cores (since ABI `security-few-cores` only virtual machines where there are at most two cores), 4 anything may share a core. `which` 2, the barrier between programs (IBPB): 1 on, 2 off. `which` 3 (since ABI `security-cards`), which network cards the driver VM gets: 1 only those that an IOMMU shields fully, 2 all. If that means other cards than it has, it ends and starts again with those; the call does not wait for it, and `sys_info` tells when it has happened. `NOT_SUPPORTED` then means that the choice stands, but that nothing starts the driver VM again. `which` 4 (since ABI `security-branches`), from whom the kernel is protected against Spectre v2 where the processor needs IBRS at each entry: 1 all programs, 2 Linux and Windows programs and virtual machines, and all programs while the barrier is off, 3 nobody; where the processor does it always, nothing changes. When it returns 0, the new way holds on every core (not said for `which` 3). `NOT_SUPPORTED`, and nothing changed, if the processor does not say which threads share a core, or has no barrier to turn on. `TIMED_OUT` if a core has not got there after a second: the choice stands, and holds when it does. `INVALID_ARGUMENT` for other values. `sys_info` kind 7 tells what holds. It is not remembered: the next start reads `toren/boot.conf`. Only the kernel creates the capability, for `settings-server`, which cannot pass it on |
| 66 | `swap` (ABI `swap`, ADR-0039) | `swap` (a `swap` capability, kind 19, with `SEND`), `op`, `value`, 0, 0, 0 → see `op`. For `swap-service` alone: the kernel gives it encrypted pages to keep on the disk, and gets them back ([MEMORY.md](MEMORY.md), "Stowed pages"). `op` 1, once: the disk has room for `value` pages; `NOT_SUPPORTED` a second time, or when the processor has no random generator to make a key with. 2: what this answered last is on the disk. Waits until there is more, copies it to `value` (room for 112 pages) and answers the first page on the disk and, above 32 bits, how many. 3: the pages that this answered last are in memory at `value` (room for 16 pages). Waits until a program needs some, and answers where they are in the same way. One thread for each of the two. 4: the disk does not work. 2 and 3 answer `PEER_DEAD` when that is so, also when a page came back changed |
| 67 | `driver_package` (ABI `driver-packages`, ADR-0071) | `packages` (a `driver-packages` capability, kind 20, with `SEND`), `op`, `index`, `pointer`, `length`, 0 → see `op`. For the service that fetches driver packages. It can start a package that the system lists, and chooses nothing else: not the card, the kind of guest or what the files have to be. The list is the boot module `driver-packages`, signed with the system. The capability cannot be passed on. Without `SEND`: `CAP_DENIED`. `op` 1, query: copies what the list says about package `index` (from 0) to `pointer`, as text that `user/toren-drivers` reads: its name and kind of guest, each file with its length, SHA-384 and name, and its drivers and their devices. The service can check a file with that before it starts anything. The value is the package's state, 1 no device here needs it, 2 it can be started, 3 it is being started, 4 its guest runs, 5 its guest has ended too often, and above 32 bits the length of the text. When `length` is too small it answers `INVALID_ARGUMENT` with the same value. `op` 2, start: `pointer` has `length` handles (`u32`, `READ`), one memory object for each file in the list's order, whole pages. They stay the caller's, which may write to them meanwhile: the kernel copies each page, hashes only its copy, and starts the guest from that if length and SHA-384 are right. The guest's host gets the copy with `READ` and `MAP`. It is charged to nobody, but taken like a program's memory, so the system's reserve is never used for it, and it is kept until the package has failed, because the guest is started again from it when it ends, at most three times in a row. The call returns when the guest's host runs. Every other answer leaves nothing behind, and no start under way, also when the caller is ended. `INVALID_ARGUMENT` with a value that is not 0: file `value >> 8` has the wrong length (`value & 0xff` is 1), the wrong content (2) or is no ordinary memory but a device's, set aside or shared with a program (3); with 0 there is no such package, or the call is wrong. `NOT_SUPPORTED`: 1 the list is missing or damaged, 2 no device here needs the package, 3 the card cannot be lent now (`hwinfo` says why). `WOULD_BLOCK`: 1 another start is under way, 2 a guest of this kind runs already. That is how it is for now and no promise: later a computer with cards of two makers may have two. `NO_MEMORY`. After state 5 a service must not start the package again by itself, or it goes on for ever: only when the user asks for it, or after the computer has started again |

The binding lasts until assignment retirement. The kernel masks INTx before enabling MSI
and leaves it masked at retirement. Physical APIC destinations 0–254 are supported.
The kernel detaches notification delivery and verifies that MSI is disabled on retirement.
An uncertain configuration write quarantines the function. At most eight PCI functions
can reserve MSI vectors per boot.
Vectors remain reserved for their original function, including after process exit.
Functions without conventional MSI get MSI-X (ABI 0.22): the kernel sets the Function Mask,
programs and unmasks table entry 0, masks every other entry, then enables MSI-X and clears
the Function Mask, checking each write by reading it back. Drivers cannot map the table or
PBA pages, so only entry 0 can carry messages; a virtio driver selects it as queue vector 0.
Retirement sets the Function Mask, clears MSI-X Enable and masks entry 0 again. Assignment
of a virtio function leaves MSI-X disabled and masked until a driver binds. Multiple
vectors, legacy INTx and interrupt remapping are separate work.

Each route delivers at most 2,048 notifications in a 10 ms kernel tick, and at most 256 that come before
the driver has picked up the one before (ABI `heard-interrupts`; before that, 256 in all, which a fast disk with short
requests can reach). Exceeding either
limit suppresses further notifications and queues kernel retirement and quarantine
for the assignment. The hardware source is disabled by the retirement worker, so
interrupts may still reach the APIC before the worker runs. Behind an IOMMU that
checks interrupts, a device can send only the one bound here (ADR-0062). Without that,
it can forge MSI messages, including kernel interrupt vectors. This limit applies only to Toren's PCI MSI notification routes.

The supervisor grants MAP for DMA only to xHCI drivers. The DMA mapping derives from the
same revocable assignment as the PCI grant and cannot be transferred. `mem_unmap` removes
CPU access without releasing the device address or refunding the allocation. Staged and
published backing counts toward both the process quota and the device-class assignment
quota (2 MiB for xHCI). Exhausting either quota returns `NO_MEMORY`. Assignment retirement revokes CPU access and releases committed buffers only after verified PCIe drain
and controller reset, or keeps them pinned if retirement fails. This version provisions
bidirectional direct DMA backing. Allocate buffers and map the controller BAR before
enabling bus mastering. Handoff resets PCIe xHCI before providing the grant and clears
and verifies the Device Control Enable No Snoop bit. Allocation and syscall 30 recheck
No Snoop. Activation is serialized with supervisor revocation, and an unverified write
quarantines the function and retires the assignment. Behind an IOMMU that is on, the device reaches only the buffers of
this assignment, by the returned addresses, and allocation after bus mastering is refused as without one. Otherwise DMA is direct (ADR-0062). Drivers receive no raw
configuration write access. Treat the returned device address as opaque.

The first implementation grants direct mappings only after verified xHCI
handoff. Bus mastering starts disabled. Closing the driver handle
does not unmap its existing BAR mappings. Supervisor revocation and
driver exit remove both read-only and read/write BAR PTEs and complete
TLB shootdown. A mapping or in-flight removal holds the assignment
until that retirement is safe. After cutting driver register access, the
kernel stops xHCI and verifies HCHalted, then disables and verifies bus
mastering. Retirement gives a busy temporary PCI alias up to 100 ms
to become available. For PCIe functions, if Device Status reports pending
transactions the retirement worker rechecks after waits of 100, 200 and
400 ms. After an unverified halt,
bus-master disable, or PCIe drain the function is reset if it has Function Level Reset, and quarantined if not or if
that fails (DOS-080).
An xHCI function without a PCIe capability can still retire its MMIO grant
with bus mastering disabled. That path does not establish DMA completion.

Before reusing exposed DMA pages or reassigning the function, the kernel
must verify completion of the outstanding transactions and reset. Where an
IOMMU is active, it must also remove DMA mappings and complete IOTLB invalidation.

Before direct BAR mapping is enabled, resolve both MSI-X BIRs against
the function's verified BAR resources. Each BIR must select an implemented
memory BAR, and each byte interval must fit within that BAR's verified
size. Reject an I/O BAR, an unimplemented slot, or the upper dword of a
64-bit BAR. In Basic, round each validated physical interval outward to
whole 4 KiB pages and deny mappings that overlap those pages. Deny direct
mapping if any required BAR information or interval cannot be validated
(DOS-082).

During PCI discovery the kernel measures memory BARs and enabled expansion
ROMs through a temporary, uncached, kernel-only alias of one configuration
page. It disables I/O and memory decoding during sizing and restores the
original address and Command registers. PCI bus mastering is left as
firmware configured it during the short measurement. Host bridges are read-only and are never sized. The console is locked
while sizing a display function or a PCI-to-PCI bridge that could forward
framebuffer traffic. The read-only ECAM mapping remains in
place. Assignments and MMIO mapping requests can be retried if another
operation owns the temporary slot.

The boot inventory records exact resource intervals for overlap checks.
An enabled function with unknown resources prevents granting an ambiguous
BAR. Each upstream PCI bridge must forward the full BAR through a valid
memory window before xHCI handoff or a driver mapping. Assignment does not
resize BARs. For xHCI, the kernel checks the measured BAR0 and accesses the
handoff registers through a temporary
kernel alias, removed with TLB invalidation after each access. If BIOS
ownership does not clear within one second, the kernel logs the PCI
function and force-clears the BIOS ownership bit. It then disables
legacy SMI sources while preserving reserved fields and acknowledging
pending SMI status bits. Before writing USBCMD the kernel waits for
USBSTS.CNR to clear. It verifies both HCHalted and bus mastering
disabled before granting the device.
Failed readiness, halt, and bus-master checks deny assignment.
The driver is responsible for controller reset.

### Virtual machines (ABI 0.51, ADR-0044)

Only on x86-64, in a kernel with the feature `hypervisor`, which is on by default. A virtual
machine has one CPU. The kernel enters and leaves the guest, has its page tables, its CPUID, its local APIC
(x2APIC only, with the TSC deadline timer only) and the short list of MSRs it may reach. Everything else ends
`vm_run`. Only `vm-host` is given a `vm-creator` capability.

`vm_create`'s description, 12 u64:

| Word | Meaning |
|---|---|
| 0 | How many memory objects, 1–4. **Written on success:** the speed of the guest's clock (TSC), in kHz |
| 1 | Where the guest starts, below 4 GiB. 64-bit mode with paging on, interrupts off |
| 2 | The guest address of its first page table (CR3), page-aligned, below 4 GiB |
| 3 | The guest's RSI at the start. The other registers are 0 |
| 4–11 | For each object a handle and the page-aligned guest address it starts at; unused pairs are 0 |

The objects may not overlap and must end at or below 4 GiB. They stay shared with everyone who has mapped them, so
what the guest writes is hostile input and can change at any time: read each value once. Device memory is
refused. The guest's page tables, one page for every 2 MiB and a few more, count against the caller's quota. That is the
most they can take: where 2 MiB of an object lie in one piece and both addresses are aligned, a single entry maps them, if the CPU allows it.

`vm_run`'s `exit`, 24 bytes: u32 `kind`, u32 `width` (bytes: 1, 2, 4 or 8), u64 `address`, u64 `value`.

| Kind | What happened | `address`, `value` |
|---|---|---|
| 1 | The guest reads a port | Port; 0. **The next `vm_run` takes the answer from `value`** |
| 2 | It writes a port | Port; what it wrote |
| 3 | It reads where it has no memory | Guest address; 0. Answer as for kind 1 |
| 4 | It writes where it has no memory | Guest address; what it wrote |
| 5 | `vm_interrupt` with vector 0 | 0 |
| 6 | It shut down (a triple fault). Every later `vm_run` says the same | 0 |
| 7 | It did something it cannot go on from, such as an access that is not a plain `MOV`. Every later `vm_run` says the same | The guest address if it was an access, else 0 |

Bits of an answer above `width` are ignored. New kinds may be added. Several requests for the same vector, or with vector 0, before
the guest gets to it count as one. A hypercall is answered with -1000 in the guest's RAX. The guest's timer comes at
its time, or up to 50 µs later.

**Memory that comes and goes (ABI `vm-map`).** An area holds one memory object, and the guest can read and write there, and run code only if the memory is its own (`use`, below). For an access from
4 GiB on where there is no memory, never was or no longer is, or for code in memory that is not its own, the guest gets a general protection fault. `vm_run` does not return for it: a program
that takes its memory back too early ends whoever used it in the guest, and not the guest. If the guest cannot be told, because it was on its way to a handler, `vm_run` answers kind 7. The tables count against the caller's quota, about one page for every 2 MiB. A
card must be lent before the first area: with areas, `vm_lend` answers `CAP_DENIED`.

An area with `use` 0 holds no code for the guest: what programs share with it cannot be run there. With 1 it is the guest's own memory, and Linux puts its programs, its page tables
and its buffers in it like in any other; the kernel follows them there when it decodes an instruction. On Intel CPUs that CVE-2018-12207 concerns, such an area has pages of 4 KiB only.

Revoking the object takes back the area, and only that: the guest goes on. (Revoking memory from `vm_create`, or a lent card, still stops the guest for good.) Both ways the kernel
first removes the entries, then waits until the CPU has left the guest, which makes it forget them, and until the IOMMU of every lent card has confirmed that it has forgotten them
too. Only then can the memory be anybody else's. If a card's IOMMU does not answer, the guest is stopped and the memory stays held until the card has been detached.

### Interrupt lines (ABI 0.36)

A touchpad on an I2C controller interrupts through its own line, which only ACPI (`_CRS`)
names; the controller's MSI is something else. The kernel does not interpret AML, so the
driver passes on what `acpi-server` found, and the kernel checks what it can:

- the caller holds MAP on a live assignment of an Intel LPSS I2C controller, with at most one
  line per controller and one binding per pin (`CAP_DENIED`, `CAP_REVOKED`, or `WOULD_BLOCK`
  for a pin or controller already bound);
- an I/O APIC has the pin (every I/O APIC in the MADT counts), and it is not an ISA line
  (GSI 0–15 or the target of a MADT override), which the kernel routes itself;
- `mode` has no other bits and the current core's APIC ID fits physical destination mode.

A level-triggered line is masked when it fires and unmasked by op 2 (ack) once the driver has
read the device; the device holds the line asserted until then. Edge lines are not masked on
delivery, and ack does nothing for them. More than 64 interrupts in one 10 ms timer tick mask
the pin for good: ack then answers `CAP_DENIED`, and the driver should poll. Op 3 masks the pin
and ends the binding; retirement of the assignment does the same.

A driver can name a free pin that belongs to another device; it then sees that device's
interrupts and, for a level line, keeps the pin masked. No other driver loses an interrupt by
this, because PCI functions use MSI and the kernel's own lines are refused. `GpioInt` lines
(a GPIO controller pin) are not bound this way.

### Console keys (ABI 0.27)

A key from `console_read` is a Unicode scalar value for a character, already decoded with
the keyboard layout, or an editing key above U+10FFFF: `0x110001` Enter, `0x110002`
Backspace, `0x110003` Tab, `0x110004` Ctrl+C, `0x110005` Ctrl+L, `0x110006` Up, `0x110007`
Down, `0x110008` Left, `0x110009` Right, `0x11000A` Ctrl+D (ABI 0.49);
since ABI 0.52 also `0x11000B` Escape, `0x11000C` Home, `0x11000D` End, `0x11000E` Insert, `0x11000F` Delete, and
`0x110100` plus 1 to 26 for Ctrl with A to Z, except C, D and L. On the serial console Escape is two ESC bytes. Page Up/Down, Scroll Lock and Pause never arrive:
the console's scrollback consumes them. Only the kernel creates `console` capabilities, for
the shell (`kernel/src/user_shell.rs`); while a program owns the screen, keyboard keys go to
that program's `input` queue instead, and the serial console's keys always come here.

### Moving the cursor (ABI 0.49)

`console_write` honours these, with the numbers of ECMA-48. A number that is left out or 0 counts as 1, except in
`J` and `K`. The cursor stays on the screen.

| Sequence | Effect |
|---|---|
| `ESC [ n A`, `B`, `C`, `D` | `n` up, down, right, left |
| `ESC [ n G`, `ESC [ n d` | to column `n`, to row `n` |
| `ESC [ row ; column H` or `f` | to that place |
| `ESC [ n K` | erase the row: 0 from the cursor, 1 up to and with it, 2 all of it |
| `ESC [ n J` | erase the screen: 0 from the cursor, 1 up to and with it |

A sequence has at most 16 bytes of numbers and must be whole in one call. On the screen `debug_write` does not
honour them, so that only a holder of the `console` capability can write over what is there. A line that the
cursor moved only within comes back under a log line as any unfinished line does; after other
moves it does not. Backspace erases, unlike on Linux; `ESC [ D` moves only.

### Pseudo-consoles (ABI 0.33)

A terminal window runs the same shell as the screen. The session launcher starts the `terminal`
module (when the ISO has it) together with a shell on a new pseudo-console: the shell gets an
ordinary `console` and the same capabilities as the screen's shell, and the window gets a
`console-host` capability (kind 13, `READ` and `WRITE`, not transferable). The window types keys
(`console_host` op 1) and reads the shell's output (op 2), which it draws itself: the text is
what `console_write` was given, escapes included, so the window honours the same sequences and
drops the rest. The output queue holds 16 KiB; a writer waits while it is full,
so nothing is lost, and stops waiting when the window is gone or the writer is killed. Every
program the kernel starts with that console, and every program those spawn, writes its
`debug_write` text there instead of on the screen (unless its parent captures it,
`CAPTURE_OUTPUT`). When the window's last `console-host` capability closes, the shell is killed.
When the shell has ended, the window reads `PEER_DEAD` after the last output.

### System information (ABI 0.28)

`sys_info` answers with fixed little-endian binary records, never text: the program that
shows them (the shell) makes the words, in the user's language, and `--json`. A record is
`u16 tag`, `u16 size` (the whole record, header included, a multiple of 8), `u32 0`, then
`size - 8` bytes of payload. Readers skip unknown tags and read only the fields they know:
later ABI versions may add tags or make a record longer, never move a field. Strings are
fixed-width UTF-8 padded with zero bytes; `u32::MAX` in a topology field means unknown. Every
code below is stable (`user/libtoren/src/sysinfo.rs` reads them). Offsets are into the payload.

| Kind | Tag | Payload |
|-|-|-|
| 1 memory | 1 | 0 RAM managed, 8 free (without what is promised), 16 reclaimed from the bootloader, 24 heap size, 32 heap used (bytes), 40 page tables, 48 2 MiB pages, 56 always 0 (was the HHDM offset; the kernel gives no randomized address to user space, DOS-198), 64 1 if bootloader memory was reclaimed, 72 promised to programs that have not touched it yet (`mem_map` on demand, ABI 0.53), and since ABI 0.65 in bytes, with what is promised: 80 the kernel's own, 88 what the system's programs have, 96 the most they have had, 104 what the other programs have, 112 the reserve for the kernel and the system's programs (all u64) |
| | 2 | slab class: 0 object size, 8 slabs, 16 objects in use, 24 capacity |
| | 3 | free buddy blocks: 0 order u32 (block = 4 KiB << order), 8 count u64 |
| | 4 | memory-map region: 0 base, 8 length, 16 Limine type (0 usable, 1 reserved, 2 ACPI reclaimable, 3 ACPI NVS, 4 bad, 5 bootloader reclaimable, 6 kernel and modules, 7 framebuffer) |
| | 5 (ABI `swap`), only with a disk to swap to | 0 room on the disk, 8 what programs have that is stowed, 16 the memory that it takes, 24 the room on the disk that it takes, 32 written to the disk and 40 read from it since the start (bytes) |
| 2 cpu | 1 | 0 CPUs (ACPI) u32, 4 online u32, 8 family, 12 model, 16 stepping (u32), 24 vendor [12], 40 model name [48] |
| | 2 | per CPU: 0 index u32, 4 1 if known u32, 8 hardware id u64, 16 capacity, 20 package, 24 core, 28 SMT thread, 32 L2 domain, 36 LLC domain, 40 NUMA node (u32), 48 running thread [32] ("" = none), and the speed in MHz, 0 where not known (u32, ABI `cpu-speed`): 80 in its last working time, 84 at the start, before Toren asked for the highest, 88 what was asked for |
| 3 irq | 1 | counter name: 0 index u32, 8 name [16] |
| | 2 | per CPU: 0 index u32, 4 count n u32, 8 n × u64 counters in index order |
| 4 processes | 1 | 0 thread switches, 8 orphaned DMA pages |
| | 2 | process: 0 pid, 8 memory KiB (u64; since ABI 0.65 with its memory objects, all that counts against its quota), 16 threads u32, 20 personality u32 (0 native, 1 Linux), 24 name [32], 56 label [32] (ABI 0.74: what a process named `spawned` is called by its parent or itself, empty if by nobody; not to be trusted, `process_ctl` op 6) |
| | 3 | thread: 0 id, 8 pid (0 = kernel), 16 CPU time ms, 24 stack KiB (u64), 32 CPU u32, 40 name [32], 72 state [16] (`running`, `ready`, `sleeping`, `blocked`, `dead`) |
| 5 caps | 1 | process: 0 pid u64, 8 budget used u32, 12 budget u32, 16 1 if its list could not be made (no memory) u32, 24 name [32]; its capabilities follow |
| | 2 | capability: 0 handle u32, 4 kind u32 (0 = revoked), 8 rights, 12 flags, 16 depth (u32), 24 object id, 32 origin pid (u64, 0 = kernel) |
| 6 events | 2 | event: 0 id u32, 4 severity u16, 6 field count u16, 8 time ms u64, 16 pid u32, 20 whom it is about u32 (ABI 0.78: 0 the kernel, 1 a driver or a system service, 2 another program; from `program`), 24 fields (at most six) of 32 bytes: key u16, type u16 (1 number, 2 address, 3 text), length u32 (text), value u64 or text [24] |
| | 1 | last: 0 events since start, 8 dropped (u64) |
| 7 security | 1 | 0 bits u32 (0 NX, 1 kernel WP, 2 SMEP, 3 SMAP, 4 UMIP, 5 hardware random, 6 kernel address known, 7 KASLR, 8 DMAR table, 9 IVRS table, 10 CPU open to Meltdown, 11 page table isolation on; 10 and 11 are 0 in kernels before DOS-247; since ABI `security-threads`: 12 two threads of a core work, 13 only one of each core's threads does, 14 the CPU says which threads share a core, 15 the CPU leaks between them; since ABI `security-threads-apart`: 16 two programs are never on the same core, 20 only programs that have given up system calls (59) and virtual machines are kept off others' cores; 12, 13, 16 and 20 tell what is in force now; 19 this kernel has all of these ways; since ABI `security-barrier`: 17 the CPU has the barrier between programs (IBPB), 18 it is used; since ABI `security-branches`: 21–22 how the kernel is protected against Spectre v2 from a program, 0 not said, 1 the CPU has nothing for it, 2 IBRS at each entry, 3 the CPU does it always, and 23–24, when 21–22 are 2, for whom, as `which` 4 of `protection_set`; with 2 there and 18 off it is all programs; 25–26 whether programs can find what others left in the processor's buffers, 0 not said, 1 no, 2 yes and the kernel clears them (`VERW`), 3 yes and nothing clears them; since ABI `security-divider`: 30–31 whether programs can find what is left of others' divisions (CVE-2025-54505), 0 not said, 1 no, 2 yes and the kernel has told the processor to leave nothing, 3 yes and the kernel cannot prevent it; since ABI `security-cards`: 27–28 which network cards the driver VM has, 0 no driver VM here, 1 all, 2 only those that are fully shielded, none of the others being in use or waiting for its reset, 3 it is just starting, and 29 the other choice would start it again), 4 more bits u32 (since ABI `security-few-cores`: 0 two threads of a core work here but there are at most two cores, so with bit 20 of the first only virtual machines are kept off others' cores; the rest 0), 8 mappings checked, 16 executable pages, 24 virtual W^X violations, 32 physical W^X violations, 40 always 0 (was the kernel base, DOS-198), 48 orphaned DMA pages (u64), 56 memory-encryption name [16] ("" = none) |
| | 2 | orphaned DMA: 0 segment u16, 2 bus, 3 device, 4 function, 5 reason (1 drain failed, 2 quiescence not verified, 3 reset not verified) (u8), 8 pages u64 |
| 8 acpi | 1 | 0 CPUs u32, 4 tables u32, 8 I/O APIC address u64 (0 = none) |
| | 2 | table signature [8] |
| 9 pci | 2 | function: 0 segment u16, 2 bus, 3 device, 4 function, 5 MSI-X (0 none, 1 BAR ranges verified, 2 unavailable, 3 invalid capability list), 6 quarantine (0 none, 1 BAR restore failed, 2 xHCI retirement failed, 3 MSI storm, 4 PCIe drain failed, 5 DMA reset not verified), 7 driver (below) (u8), 8 vendor u16, 10 device u16, 12 class u32, 16 driver pid, 24 detail, 32 fault RIP, 40 fault address (u64), 48 1 if the address is known u32 |
| | 3 | after the functions, for each display and sound controller (class 3 and 4; ABI `pci-outlook`): 0 segment u16, 2 bus, 3 device, 4 function, 5 bits (0 has MSI, 1 can reset itself, 2 the port above resets its card and nothing else, 3 the firmware's picture is in its memory, 4 its group is known, 5 the sizes are known, 6 it answers), 6 how many other devices reach it without passing the IOMMU, bridges aside (u8), 8 the first four of them: bus, device, function, 0 (u8), 24 bytes of each of the six memory BARs, 0 for none (u64) |
| | 1 | last: 0 functions u32, 4 1 if the scan completed and no bridge was left out u32 |
| 10 platform | 1 | 0 firmware u32 (0 unknown, 1 BIOS, 2 UEFI 32-bit, 3 UEFI 64-bit), 4 screen width, 8 height (u32, 0 = none), 16 bootloader [32], 48 its version [32], 80 console columns, 84 rows (u32, ABI 0.30) |
| 11 pools | 1 | 0 kind u32 (0 system, 1 framebuffer), 4 flags u32 (0 CPU-visible, 1 device-local, 2 contiguous, 3 coherent, 4 cacheable, 5 write-combining), 8 base, 16 size (u64) |
| 12 clock (ABI 0.30) | 1 | 0 uptime ms, 8 TSC Hz, 16 local APIC timer Hz divided by 16 (u64, 0 = not calibrated), 24 timer calibration source [16] ("" = none), 40 RTC year u16, 42 month, 43 day, 44 hour, 45 minute, 46 second (u8, UTC), 47 1 if the date is from the RTC, 2 if from the network (ABI 0.63; u8, 0 = the clock is not set and the date fields are 0) |
| 13 skipped (ABI 0.50) | 1 | 0 number of entries that did not fit (u64) |
| | 2 | 0 seen, 8 used (u64), 16 what [32], 48 why [48]: hardware or firmware data the kernel left out |
| 14 system log (ABI 0.54) | 2 | a line, oldest first: 0 its number (from 1), 8 time ms (u64), 16 pid (0 = kernel), 20 text length (u32), 24 source [24], 48 the text, UTF-8, at most 200 bytes, padded with zeros to a multiple of 8. A longer line is several records. The first lines stay for good, so the numbers can have one gap where lines are gone |
| 15 hardware log (ABI 0.55) | 2 | a line, as in kind 14. Record 1 has one more field: 16 whether the log is on (u64; always 1 in kind 14) |
| | 1 | last: 0 lines since start, 8 writes lost because the log was busy (u64) |
| 16 totals (ABI 0.76) | 1 | 0 uptime ms, 8 the time that the cores had nothing to do, added up over all of them, in ms, 16 RAM managed, 24 free (both as in kind 1; u64), 32 cores that run threads u32. The processor use between two answers is what the idle time did not grow by, of the uptime times the cores. It says nothing about which programs run |
| 17 IOMMU (ABI 0.79) | 1 | 0 vendor (1 Intel, 2 AMD), 4 bits (0 the table offers interrupt remapping, for AMD: it names the I/O APICs; 1 the firmware asks to leave the IOMMU off) (u32), 8 how many accesses and interrupts were stopped (a device that goes on counts once each half second), 16 pages that the units' tables take (u64; both ABI 0.80). No records at all if there is no IOMMU or its table cannot be read; then kind 13 says why |
| | 2 | a unit: 0 segment u16, 2 which devices it stands in front of (0 all that no other unit lists, 1 the one that follows, 2 a list in the table), 3 bus, 4 device, 5 function, 6 1 if its registers were read, 7 1 if it is on (ABI 0.80; u8), 8 address of the registers, 16 their size, 24 Intel `CAP_REG` or AMD's extended feature register, 32 Intel `ECAP_REG` (u64), 40 Intel `VER_REG` (u32), 44 1 if it checks interrupts too (u32, ABI 0.81), 48 why it is off, or why it is on but does not check interrupts (48 bytes, ABI 0.80 and 0.81) |
| | 3 | memory that the firmware wants devices to keep reaching: 0 first address, 8 the one after the last (u64) |

PCI driver states: 0 no driver, 1 driver not started, 2 firmware framebuffer, 3 running (detail, ABI `lend-exposed`:
0, or for a network card that the driver VM has, in bits 0–31, what is missing in its protection: 1 no IOMMU is on and 2 it goes past the IOMMU, so it
reaches all memory; 3 the IOMMU does not check its interrupts; 4 it can reach a device in use, which is in bits 32–63:
function in the lowest 3 bits, then device 5, bus 8, segment 16), 4
serves its disk, 5 denied (detail: 0 not found, 1 busy, 2 unusable, 3 probe mapping, 4
handoff, 5 no memory), 6 failed to start, 7 ended, 8 no disk, 9 not ready, 10 exited (detail:
code), 11 faulted (detail: vector), 12 bad return address, 13 listed its disks and ended (the
hardware test), 14 (ABI `vm-lend`) a network card that the driver VM cannot have (detail, bits 0–31: 1–4 as for state 3, if the user wants
only shielded cards, 5 it has no MSI, 6 it is not a PCI Express card, 7 something failed that the log names, 8 no memory in one piece for
an unshielded card (ABI `lend-exposed`); bits 32–63 are for 4 as for state 3, and for 7 (ABI `vm-lend-steps`) what
failed: 1 stopping the card, 2 it waits for answers before the reset, 3 it does not answer, 4 its registers cannot be
written, 5 nothing would show the reset, 6 the port is damaged, 7 the port's registers cannot be written, and after the
reset: 8 no link, 9 no answer, 10 it waits for answers, 11 it may reach memory, 12 its command register or 13 its
addresses were not cleared, 14 it is damaged, 15 it does not take its addresses back, 16 MSI-X stays on, 17 No Snoop
stays on, 18 its registers do not turn on, 19 a Realtek card obeys neither its port nor its own command),
15 (ABI `driver-service`) a driver package has its driver (ADR-0071), which is not here or not started yet. Event ids, severities and field
keys are those of "Structured events from the kernel".

### Launcher (ABI 0.29; op 8 since 0.30, its console since 0.31, its language since 0.32; op 9 since 0.35; op 10 since 0.59)

The starts that hold hardware or trusted authority stay in the kernel (ADR-0030 section 6); a
program with a `launcher` capability asks for them with `launch`. The kernel parses no command
line: the request is a little-endian `u64` argument followed by strings (UTF-8, separated by
one zero byte, none after the last). A program name is the exact name of a boot module that is
an ELF file. Processes started by ops 3, 5 and 6 are not the caller's children: they do not
count against its spawner and it gets their ids, not `process` capabilities.

| Op | Argument | Strings | Answer |
|-|-|-|-|
| 1 programs | 0 | none | `out`: program names separated by one zero byte, whole names only; value = bytes the full list needs |
| 2 image | 0 | name | value = handle of a new memory object (`READ`, `MAP`, not transferable) holding a private copy of the program, charged to the caller; `out` (at least 8 bytes): its exact length `u64`. For `process_spawn`: `run` and `pair` are user space on top of it |
| 3 driver | PCI address | module | give the function to the driver module; `out`: its pid `u64`, value 1 |
| 4 revoke | PCI address | none | take the function back from its driver; value 1 if one had it, else 0 |
| 5 display | 0 | name, optional arguments | start the program with the screen and input; `out`: pid, value 1 |
| 6 session | bit 0: managed desktop | compositor, then at most 8 clients | the compositor gets the screen and one endpoint per client; `out`: the pids (compositor first), value = how many |
| 7 keymap | 0 | none, or a layout code (`se`, `us`) | sets the console keyboard layout if given; `out`: the current code; value = its length |
| 8 install | 0, or a `console` handle (`READ` and `WRITE`; ABI 0.31) | none, or the text the user typed, optionally followed (ABI 0.32) by `lang=<code>` (1–8 lowercase ASCII letters) | runs the installer with this boot's confirmation code, its Argon2id budget, the language (the given one, which the kernel also keeps for the shell's next start, or the boot's) and the current keyboard layout for the installed disk's `toren/boot.conf` (ADR-0028), and the text, and waits for it to end (docs/INSTALLER.md). In the "Update Toren OS" boot it updates the installed disk instead, with the same arguments; value = its status, encoded as `process_ctl` 1. The code never reaches the caller: the installer shows it on the screen. `NOT_SUPPORTED` without an installer; `WOULD_BLOCK` if the file service is busy, stopped, or the installer did not end in time. The console is lent to the installer for its questions (recovery key, password): it reads the keys until it ends, and the caller's `console_bind` binding is put back then. Without a console the installer erases nothing. `CAP_DENIED` if the handle is not a console with both rights |
| 9 keytest (ABI 0.35) | seconds (1–120), or 0 to stop | none | for that long the text console logs every keyboard key it routes (source `ps2`/`usb`, set-1 code with `E0` for extended keys, press or release, Num Lock state, the console key it became) and Page Up/Down and Scroll Lock do not scroll; value 0. Keys a program with the screen reads are not logged. `INVALID_ARGUMENT` above 120 or with strings |
| 10 save log (ABI 0.59, x86-64) | bits 0–31: a memory object with `READ`; bits 32–63: how many bytes of it, at most 1 MiB | none | writes a copy of the bytes as a new file, `<machine>-<date>-<time>.txt`, to the one partition named `TOREN-LOGS` on a USB stick (ADR-0046 section 4) and waits for it. The drivers of USB keyboards and mice are ended before and started again after, whatever happens. `out`: the file's name; value = its length. Or, with bit 32 of the value set, why there is no file: no such partition, more than one, or the stick failed. Then bits 40–47 (ABI 0.62) say the same as a number: 1 no such partition, 2 more than one, 3 the stick could not be used, 4 it did not answer in time, 5 a log is being saved already, 6 USB is off in this boot entry, 0 anything else. The log worker's `launcher` capability ("Session launcher") allows this operation and no other. `CAP_DENIED` for another kind of capability |
| 11 update (ABI 0.68, x86-64) | bits 0–31: a `console` handle (`READ` and `WRITE`); bits 32–63 (ABI `update-from-memory`): a memory object with `READ` that holds the update file, or 0 | none | copies the file in the memory object, at most 512 MiB, or without one the one file `toren.update` on a USB stick into memory that no program can write, for the stick with USB keyboards and mice stopped as for op 10, then runs `updater` with it and waits. `updater` checks it, asks on the console, and writes the system slot that is not running ([INSTALLER.md](INSTALLER.md), "Update files"). Value = its status, encoded as `process_ctl` 1: exit 0 installed, 1 failed, 2 refused or not wanted, and nothing was written. Or, with 5 in bits 32–39 of the value, why there is no file, as for op 10: `out` has the text, and bits 40–47 the number, with 5 also for an update that is being installed, 7 no stick has the file and 8 more than one. `NOT_SUPPORTED` without `updater`; `CAP_DENIED` if the handle is not a console with both rights |

A PCI address is segment in bits 24–39, bus 16–23, device 8–15 (at most 31) and function 0–7
(at most 7). Failed starts: `WOULD_BLOCK` when the screen or the PCI function is taken,
`NOT_SUPPORTED` with no screen (or for ops 3–4 on an architecture without PCI support),
`CAP_DENIED` for a PCI function that cannot be given to a driver, `INVALID_ARGUMENT` for an
unknown PCI function, an image the loader refuses or arguments that do not fit. A start is not
undone when `out` cannot be written afterwards (`INVALID_ARGUMENT`); an op 2 handle is closed again.

## Process startup

*Since 0.5 (ABI 0.6).* Programs are static ELF files that Limine loads as boot modules (`module_path`
in limine.conf, files in `/boot/user/`); there is no filesystem in the kernel yet. `run <name>
[arguments]` starts one by its file name, and `pair <service> <server> <client>` starts two that
share a new endpoint (until there is an init process, this is how programs get connected).

**The file** (`kernel/src/elf.rs`): ELF64, little-endian, System V ABI, for the machine the kernel runs on, one of two types:

- `ET_DYN`, a static PIE (since ABI 0.43): the kernel loads it at a random page-aligned address (or
  at the segments' alignment, up to 2 MiB) between `0x4000_0000_0000` and `0x7000_0000_0000`, a new
  one for every start. **The program applies its own relocations** before it uses any pointer in its
  image; the kernel ignores `PT_DYNAMIC` and never reads the relocation table. All of Toren's own
  programs are built this way, and `libtoren::entry!` (or `libtoren::relocate` as the first call in
  a program's own `_start`) does the relocation, then makes the relocated tables (`PT_GNU_RELRO`)
  read-only with `mem_read_only` (since ABI 0.44).
- `ET_EXEC`: loaded at its link address, for programs that cannot be built position-independent.
  `PT_DYNAMIC` is refused.

At most 16 `PT_LOAD` segments, none both writable and executable, each with file offset and address
in the same position within a page, no two in the same page. No `PT_INTERP` or `PT_TLS`. An
`ET_EXEC` image must stay out of the stack region (`0x7000_0000_0000` up to 2 MiB below the end of
user space), and any image below 128 MiB in total with the stack. Bytes past a segment's file size
are zero (`.bss`). With Rust, `-C relocation-model=pic` for `x86_64-unknown-none` gives a static PIE
(`make` passes it for the `user/` and `apps/` workspaces; `user/check-elf.py` checks the result).
A file that breaks a rule is refused with a stable code (`truncated`, `bad_magic`, `wrong_kind`,
`not_executable`, `bad_header`, `bad_segment`, `dynamic`, `tls`, `write_execute`, `segments`,
`reserved`) and no process is created.

**Addresses a program chooses itself** (`mem_map`, `mem_map_object`, `pci_map_mmio`,
`pci_dma_alloc_map`): anything free below `0x4000_0000_0000` is never taken by a random placement.
Programs on `libtoren` pass `libtoren::window(offset)`, not a constant: the window starts at a random
page for every process (docs/MEMORY.md, "Address randomization for programs").

**The startup block**: the first thread starts with `rdi` = the address of a read-only page that
holds the block (`x0` on aarch64; at a random address for every process, and this register is the only way to find it). Little-endian:

| Offset | Size | Field |
|---|---|---|
| 0 | u32 | magic `0x31425354` ("TSB1") |
| 4 | u32 | total size in bytes (at most 4096) |
| 8 | u64 | ABI version, `(major << 32) \| minor` as `abi_version` gives it |
| 16 | u32 | number of capabilities (at most 24; 16 before ABI 0.64) |
| 20 | u32 | length of the arguments in bytes (UTF-8) |
| 24 | u32 | offset of the arguments from the start of the block |
| 28 | u32 | reserved, 0 |
| 32 | 32 each | capabilities: name `[u8; 24]` (UTF-8, padded with 0, not empty), handle `u32`, reserved `u32` = 0 |

The arguments follow the table directly, so `offset = 32 + 32 × count` and `offset + length =
size`. The block is the only thing a program gets from its parent: no global environment, no
inherited permissions beyond the capabilities named in it. `pair` names the endpoint `<service>`
in both blocks; the server gets `RECEIVE`, the client `SEND` and `GRANT` (so its calls may carry
capabilities). The kernel holds a send capability while it creates the two, so the server never
sees `PEER_DEAD` before the client exists.

Every program is an ELF boot module and gets a startup block; the demo programs `hello` and
`ticker` were assembly in the kernel (with `rdi` = 0) until ABI 0.30 and are boot modules now
(user/demos).

**How a program ends** (DOS-202): `exit(code)` ends it with that code. A CPU
exception in user mode ends it as faulted; the kernel records a `UserFault`
event with the addresses (`log`) and prints one console line without them:
`Process <id> (<name>) faulted: <exception> (<reason>)`. A Rust program built
with libtoren's `entry!` that panics writes `panicked at <file>:<line>:<column>:
<message>` (at most 512 bytes) with `debug_write` and exits with code **101**,
the code Rust's own runtime uses for a panic. Other programs should not use 101
for a normal error.

### Session launcher (ABI 0.23)

An empty managed session (`session --desktop <launcher-aware compositor>`)
grants its compositor a private, non-transferable, SEND-only endpoint named
`session-launcher`. The shipped compositor will use this interface when its
launcher UI is implemented. Existing sessions with prestarted clients keep
their existing startup and reconnect contract.

Call the endpoint with no capabilities and a request of 5–28 bytes (ABI 0.38;
before, a `u32` index into a kernel list): a little-endian `u32` of grant bits,
then the app's boot-module name (1–24 of `a-z`, `0-9`, `-`). The compositor
takes both from the app's manifest at build time (ADR-0036); the kernel never
reads a manifest. On success the reply has no bytes, or 16 (below), and one non-transferable
RECEIVE capability for a fresh GUI endpoint, then (ABI 0.41) a non-transferable
`process` capability for the started app with `READ` only: `process_ctl`
status (1), bind (3) and id (4) work, kill (2) gives `CAP_DENIED`, and op 5
gives `NOT_SUPPORTED` (no captured output). Closing it never ends the app. The
second capability is missing if the kernel had no memory for it; the app runs
anyway. The desktop binds it to a notification and, when the app has ended
with a fault, a bad return address or the panic exit code 101 (see "Process
startup"), shows that the app stopped unexpectedly (DOS-202).

Since ABI `app-switches`, the reply to a start of an app that got `net` or `sound` has two `u64`, the badges by which
the network service and the sound service know it, 0 for the one that it has not got. They are numbers and give no
access: who may tell a service what an app with a badge may do from now on (`CHANGE` in `user/net-protocol.rs`,
`SILENCE` in `user/sound-protocol.rs`) has a capability for that service without a badge. The desktop hands them to the
worker for installed apps, which has those (ADR-0065, "What an app may do").

| Bit | Grant (manifest name) | The app gets |
|---|---|---|
| — | `window` | the SEND and GRANT side of the GUI endpoint as `gui` (always) |
| — | — | `font-regular` (ABI `shared-font`): the system's font, a TrueType file with zeros after it up to a whole page, as a memory object with READ and MAP, not transferable. Always, when the image has the boot module `font-regular.ttf` (at most 4 MiB). All programs get the same object (ADR-0033 section 5) |
| — | — | `font-bold` (ABI `bold-font`): the same family in bold, from the boot module `font-bold.ttf`, in the same way. An app works without it |
| 0 | `settings-read` | `settings-read`: get and watch only (GUI-082), when the settings service runs |
| 1 | `keymap` | the session keyboard layout (`us`, `se`) as its argument; otherwise no argument |
| 2 | `files` (ABI 0.40) | nothing from the kernel: the compositor lets the app ask for a file pick (open read-only, save; ADR-0037) |
| 3 | `files-rw` (ABI 0.40) | nothing from the kernel: the compositor also allows read-write opens and folder picks. Needs bit 2 |
| 4 | `theme-import` (ABI 0.47) | `theme-import`: SEND and GRANT to the theme import worker, not transferable, when it runs (ADR-0043). The desktop's build allows it for the Settings app only |
| 5 | `logs` (ABI 0.62) | `logs`: SEND to a log worker of its own, not transferable, when the settings service runs (ADR-0046 section 5). The desktop's build allows it for the Settings app, and for the app that installs Toren, only |
| 6 | `network` (ABI 0.67) | `net`: SEND to the network service, not transferable, when it runs. Its badge has a number of the app's own and the one right `connect` (ADR-0053): the internet and name lookup, not the home network, and nothing that listens |
| 7 | `usage` (ABI 0.73) | `system-info` with `READ`, not transferable, that answers only the kinds 1 (memory), 2 (cpu), 4 (processes) and 12 (clock). Any other kind, also one added later, and `hw_log` give `CAP_DENIED`. The list of programs is sensitive (ADR-0027 item 6), so the desktop's build allows it for the Performance app only |
| 8 | `log-read` (ABI 0.78) | `system-info` with `READ`, not transferable, that answers only the kinds 6 (events), 14 (system log) and 15 (hardware log). Any other kind, also one added later, and `hw_log` give `CAP_DENIED`: it cannot turn the hardware log on or off. The desktop's build allows it for the Event Viewer only (ADR-0046 section 6) |
| 9 | `packages` (ABI `app-packages`) | `packages`: SEND to the package service, not transferable, when it runs ("Package service"). It installs and removes programs, so the desktop's build allows it for the app library only (ADR-0065) |
| 10 | `sound` (ABI `app-sound`) | `sound`: SEND and GRANT to the sound service, not transferable, when it runs. Its badge has a number of the app's own and the one right `PLAY` (docs/SOUND.md): it can play, and not set the volume |
| 11 | — (ABI `app-switches`) | no grant: with it the badge of `net` has no right, so the app begins without the internet, as the user chose, until the service is told otherwise. Needs bit 6 |
| 12 | `setup` (ABI `app-setup`) | `setup`: SEND to an installer of its own, not transferable, in the boot that installs and while no other installer runs (docs/INSTALLER.md, "The window"). It can erase disks, once the person has typed the code, so the desktop's build allows it for the app that installs only, and never with `network` |
| 13 | `drivers` (ABI `driver-service`) | `drivers`: SEND to the service that fetches driver packages, not transferable, when it runs ("Driver service"). It says whether drivers may be fetched, so the desktop's build allows it for the Settings app only, and never with `network` |

Any other bit, bit 3 without bit 2, or bit 11 without bit 6, gives `INVALID_ARGUMENT`: the set is closed, and a new grant kind
is a kernel change. The name `terminal` takes no bits and gets its own grants: the
terminal receives `gui`, the `console-host` of a new shell on its own
pseudo-console, its settings grant when available, and the session keyboard
layout. It gets no file-service grant: its shell has one, as the screen's has. The
shell also gets `windows` (below).
The caller cannot supply a path, arguments, environment or other grants.

A malformed request (bad length, name or bits) gives `INVALID_ARGUMENT`; a name
that is no boot module gives `NOT_SUPPORTED` before it counts against the
interval below. The supervisor
serializes requests and admits at most one start attempt per 250 ms; a request
before that gives `WOULD_BLOCK`. The interval also applies to failed start attempts. An unsupported
module gives `NOT_SUPPORTED`; an invalid image gives `INVALID_ARGUMENT`, a W^X
violation gives `WX_VIOLATION`, and memory exhaustion gives `NO_MEMORY`. A full
thread or stack table gives `WOULD_BLOCK`. A missing supervisor closes the receive side
(`PEER_DEAD`). If the caller disappears before receiving the new GUI capability,
the supervisor drops its receive side and the terminal observes `PEER_DEAD`.
Window focus remains under the compositor's existing user-action rule.

**The file dialog (ADR-0037).** When the image has the boot module `powerbox`, every start of
an empty managed session's compositor (and every restart) also starts a `powerbox` process and links
the two by a new private endpoint: the compositor gets its RECEIVE side as `powerbox`, the
powerbox its SEND and GRANT side as `compositor` (GUI repository `gui/proto`, protocol 7). The
powerbox also gets the unbadged, non-transferable `tfs-powerbox` sender (when the file service
starts), `settings-read` and, as every app, `font-regular` and `font-bold`. No app gets the link or `tfs-powerbox`.
A powerbox from an earlier compositor sees its link die and exits; without the file service it is
not started and picks answer `Unavailable`.

**Theme import (ADR-0043).** When the image has the boot modules `theme-importer` and `theme-reader`
and the settings service runs, every start of an empty managed session's compositor also starts a
`theme-importer` process. It gets exactly `theme-import` (RECEIVE), `settings-import` (SEND), a
`spawner` for one child (SEND) and `image-theme-reader` (READ and MAP), with the reader's exact length as
the argument `theme-reader=<bytes>`. The session holds the sender, so the worker outlives the app that
asks it and exits with the session. After a crash it is started again on the same endpoint, at most
three times; a call in progress then fails with `PEER_DEAD`.

**The log worker (ADR-0046 section 5).** An app with the grant `logs` gets a worker of its own: a process
of the boot module `shell` without a console. It gets exactly `logs` (RECEIVE), `settings` (SEND),
`system-info` (READ) and a `launcher` that allows operation 10 only. It answers whether the hardware log is
on, turns it on or off and saves that choice, does what `log save` does, and saves the time zone and whether the
computer's own clock has local time (ADR-0057; `toren_settings::logs`, protocol 12), the language and the keyboard layout, and whether Toren looks for updates (ADR-0058). It passes on
wishes for other protections, of which less protection waits for the user (ADR-0028 section 8), and gives the first word of `SECURITY`. It never sends a line of a log. It ends with the app, after a save that is going on. A
crashed worker is started again as the import worker is. The first desktop of a boot also starts one that
nobody can ask, to apply the saved choice.

**News of updates (ABI `desktop-updates`).** The managed compositor gets `updates`: SEND to the program `update-check` beside it, not transferable. An empty call is
answered with 20 bytes, five little-endian `u32`: 0 nothing, 1 a newer version or 2 no check for so many days; the days; and the version's three numbers
(`toren_update::watch::Status`). The program may be waiting for the network, so the compositor asks from a thread of its own. Without a key for notices it has ended, and the call fails.

**Wi-Fi from the desktop (ABI `desktop-wifi`).** When the boot medium has a driver VM, the compositor gets `wifi`: SEND to
`vm-host`, not transferable, the same as the shell's (docs/DRIVER_VM.md "Wi-Fi"). No app gets it. Without it the panel under the
tray's network icon says that there is no Wi-Fi.

**Sound (ABI `sound-grant`).** With a sound service, the shell and the compositor get `sound`: SEND and GRANT to `sound-service`, not transferable
([SOUND.md](SOUND.md), protocol 16). GRANT, because a stream begins with a shared object of the program's own. No app gets it. The worker for
installed apps gets it too (ABI `installed-apps-sound`), and gives those that ask for sound one that can only play.

**Installed apps (ADR-0065).** Unless the image installs Toren, every start of an empty managed session's compositor
also starts a worker that starts installed Linux programs: a process of the boot module `shell` without a console, which
does what `apps run` does and is called `installed-apps` among the programs that run. It gets `installed-apps` (RECEIVE), a `spawner`, `new-code`, `copier` and `net` as a shell does, a
`launcher` that allows operation 2 (`image`) only, a `system-info` (READ) that answers only the kinds 1 (memory) and 2 (cpu), which the apps are told about, and `tfs`, which is not the shells' endpoint but one of its own (`tfs-apps` in the file
service). Through that it reads `/apps`, writes in `/apps/draw` which apps are to have a driver for the graphics card, makes and opens the apps' folders in `/user/apps/linux` and `/user/apps/windows`, makes and opens the apps' folders in `/user/Downloads`, reads and writes the files `rights` and `group` of each app and `/user/apps/.dock`, gets the user's home for an app (without the settings, the apps' data and the trash, which it does not look into itself), and nothing else.
The compositor gets the other end, SEND and GRANT, not transferable, and nobody else does (GUI repository `gui/proto`,
protocol 14). It asks which apps there are, has one started with an endpoint for its windows, says what the user lets an app do and in which group of the menu it is and whether it is pinned to the dock, and gets an app's icon as pixels. The worker has the icon decoded by the boot module
`image-decoder`, which it starts itself with the file (READ) and a memory object for the pixels, and nothing else. The worker and the
apps end with the compositor. After a crash the worker is started again as the import worker is.

**Package service (ABI `app-packages`, ADR-0065).** The boot module `packages` is started when an app with the grant `packages` is first launched. It gets `packages`
(RECEIVE), `net` as an app with `network` does, and `tfs`, which is a sender of its own, with badge 1, on the endpoint `tfs-apps` in the file service: through that it makes and
opens the folder `/apps`, and nothing else. It fetches the list of apps, installs and removes, one thing at a time (GUI repository `gui/proto`, protocol 15). It goes on when the window closes and ends with the compositor. After a crash it is started again as
the import worker is.

**Driver service (ABI `driver-service`, ADR-0071).** The boot module `driver-service` is started before the compositor, if a device here needs a package that the system lists, and
not in the boots that install. It gets `drivers` (RECEIVE), `driver-packages` (SEND, system call 67), `net` as an app with `network` does, and `tfs`, which is a sender of its own, with badge 3, on the endpoint
`tfs-apps` in the file service: through that it makes and opens the folder `/system/drivers`, and nothing else. The compositor gets `drivers` (SEND) too, to hear when it has to tell the
user something (GUI repository `gui/proto`, protocol 21). It ends with the compositor, and after a crash it is started again as the import worker is. A guest that it has started goes on.

**Windows for Linux programs (ABI 0.64, ADR-0055).** Every start of an empty managed session's compositor makes an
endpoint `windows`. The compositor gets its RECEIVE side. The shell of each terminal window that is started from then
on gets its SEND side, transferable. The screen's shell and apps never get it. For each `linux` command the shell asks
the compositor for an endpoint for that command alone, which the compositor makes itself and gives a badge, and hands that to the
command's service, not to the programs. Through either a caller asks for the size of the screen or for a window (GUI repository `gui/proto`,
protocol 13), and a window is a GUI endpoint like an app's. When the compositor ends, the calls fail with
`PEER_DEAD`; a terminal window that is opened after that has the new endpoint.

This is a temporary kernel session service pending the user-space supervisor
(ADR-0030); the request format is meant to outlive it (ADR-0036). An empty managed session gets one compositor
restart on exit status 2. After 60 seconds of uninterrupted compositor uptime,
the restart allowance is restored. A second exit status 2 before that interval,
a failed replacement start, or any other exit returns the display to the
console. Each replacement gets a fresh launcher endpoint. The previous terminal
exits when it loses its GUI endpoint and can be launched again once it has stopped.

## Prepared for personalities (ADR-0017)

Requirements that the ABI shall satisfy from the start, so that the Linux personality and native programs can be built without
redesigning the kernel. Behavior and security contract are locked, not the implementation. Details and
timelines in [ADR-0017](adr/0017-personalities-and-abi-preparations.md):

1. **Per-process personality**, determined when the process is created (0 = native ABI, 1 = Linux: the process may redirect its program's system calls, `syscall_redirect`).
   It never alters the process's capabilities. *Exists since 0.4:* anything but 0 gets `NOT_SUPPORTED`
   on every call (there is no Linux table yet), and an unknown number creates no process.
2. **Upcalls** to a handler in the process on faults and reflected calls, with security contract:
   validated context on return (never higher privileges), dedicated upcall stack, nesting ceiling,
   interrupted calls with explicit status, bounded per-thread queue. Without a handler, the process terminates as
   today. *Exists since ABI 0.57 for the Linux personality (`thread_upcall`), without a return through the kernel (ADR-0049).*
3. **Wait primitive on user address** with wait-on-multiple, keys in shared memory and absolute deadline.
4. **Time page** (read-only, TSC parameters under sequence counter, address in startup block).
   `clock_get` remains as fallback. *Since ABI 0.70 a program asks once for the numbers (`wall_clock_get`, kinds 2 and 3)
   and computes the time itself.* There is no page and no sequence counter, because the numbers never change while the
   system runs: Toren measures the rate once, at start, and has no sleep mode. Either of a sleep mode and a rate that is
   corrected later changes them, and then the page is needed. Programs must therefore look at `clock_get`'s rules, not
   assume that these kinds always answer.
5. **Memory objects** that can be shared and cloned with copy-on-write. *Shared since ABI 0.7*
   (`mem_create`, `mem_map_object`); copy-on-write clones not yet.
6. **Thread state:** per-thread FS/GS base via syscalls (FSGSBASE disabled until DOS-029 is resolved),
   XSAVE area of the right size, GDT slot for 32-bit user code. *Exists since 0.4:*
   `thread_set_base` (no. 9); 32-bit code since ABI `code-32-bit`; x87 and SSE registers since ABI 0.45, those of AVX since ABI `avx` (XSAVE).
7. **One wait call** for notifications, queues and wait words.

Fast paths in the kernel for Linux calls are added only after measurements with the performance suite (ADR-0017,
requirement 9).

## Open questions

- Should programs call the kernel directly or always via a small library (`libtoren`)? Proposal:
  the ABI is the contract, the library is convenience. *Decided in
  [ADR-0029](adr/0029-app-facing-rust-api.md): apps always go through the library; see [API.md](API.md).*
- The field keys registry currently resides in `event.rs`. When translation moves to user mode
  (0.5), a file is needed that both kernel and translation read.
- How is the ABI version shown for the Linux layer, which has its own ABI (see COMPATIBILITY.md)? The personality
  (ADR-0017) has its own table, so `abi_version` applies only to the native ABI.
