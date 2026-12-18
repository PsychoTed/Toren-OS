# Kernel size review, December 2026

Measured 2026-12-17 on `main` at `ddd3828` (after #368/#370). Report only: nothing in this
document changes code. Every number below comes from a local release build
(`cargo build --release` in `kernel/`, Rust 1.100.1, `opt-level = "s"`, `overflow-checks = true`,
`panic = "abort"`, 16 codegen units, no LTO) unless marked as an experiment.

**Rule for every candidate (John, 2026-12-09, `tests/budget.txt`):** the budget never justifies
removing security checks, memory validation, correct synchronization or needed error handling,
and never trades speed or safety. No `opt-level = "z"`. Candidates that would break that rule
are listed at the end as *rejected*, with their size, so the trade-off is visible.

## Current size

| Metric (as `tests/measure.sh` counts it) | Value |
|---|---|
| `kernel_kib` (LOAD segments, page-rounded) | **568 KiB** (CI on `ddd3828` says the same) |
| Budget | soft 512 / hard 640 KiB: **56 KiB over soft**, 72 KiB under hard |

| Section | Bytes | KiB | Notes |
|---|---:|---:|---|
| `.text` | 383,094 | 374 | code |
| `.rodata` | 96,699 | 94 | strings, font, tables |
| `.rela.dyn` | 35,376 | **35** | 1,474 `R_X86_64_RELATIVE` relocations for KASLR, 24 bytes each |
| `.data` | 33,392 | 33 | ~12 KiB named statics, ~21 KiB `.data.rel.ro` (vtables, panic `Location`s, pointer tables) |
| `.bss` | 19,297 | 19 | `event::LOG` 4.8, `idt::IDT` 4, `shell::HIST` 3.3, `cap::ARENA` 1.5 KiB |
| other (`.got`, `.dynamic`, requests, hash) | ~2,000 | 2 | |

Self-tests are not in this kernel (`selftest` feature off). The boot-line test mode
(`kernel::test`, ~14 KiB code) is in it on purpose: 31 QEMU cases boot the release kernel.

## Where the bytes are

Attribution is by symbol (`nm -S`, demangled) plus `cargo bloat --crates`; inlined code counts
for its caller, so module numbers are approximate.

| Crate / module | .text KiB | other KiB | Comment |
|---|---:|---:|---|
| `arch::x86_64` | 112 | 8 | of which **PCI/driver ABI ~93 KiB** (`pci.rs` 4,387 lines; `Device::bind_irq` alone 11.5 KiB) |
| `shell` + `i18n` + `json` | 50 | ~25 rodata, 3.3 bss | `i18n::t` is one 8.3 KiB `match`; ~17.5 KiB of message strings |
| `core` + `alloc` (std) | 37 | 6 | sort 6.6, Unicode tables 7.1, fmt 4.2, `Debug` impls 6.4 KiB (69 of them) |
| `noto_sans_mono_bitmap` | 0 | **33** | size 20, Basic Latin + Latin-1, 1 byte per pixel |
| `mm` | 24 | 1 | |
| `programs` + `session_launcher` | 22 | ~3 | boot/session orchestration (an init role) |
| `sched` | 15 | | of which **`spawn` monomorphized 16x = 8.5 KiB** |
| `kernel::test` | 14 | ~6 | boot-line test mode, used by release cases |
| `syscall` 12.6, `cap` 11.6, `ipc` 9.1, `sync` 7.5, `console` 6.8, `fs` 6.2 | | | core microkernel, nothing to move |
| `blake2` + `chacha20` (entropy) | 8.5 | | needed (TFS-026) |
| asm stubs / unnamed | 20 | 14 | ISR stubs, trampolines, anonymous constants |

### Biggest contributors

1. **PCI / driver ABI (~93 KiB code).** Assignment, DMA accounting, MSI/MSI-X/INTx binding,
   revocation, device resets and quarantine. This is the security boundary of ADR-0026
   (a user-space driver must never keep DMA or IRQs after it dies), so most of it stays.
2. **Shell + translations (~78 KiB code, strings and history).** ADR-0006 and ROADMAP already say
   it leaves the kernel; the terminal window has its own command set in `tfs-client`.
3. **KASLR relocations (35 KiB) and the console font (33 KiB).** Pure data. Both can shrink
   without losing anything (see below).

## Candidates

Estimates are for `kernel_kib` (page-rounded); measured where marked. Savings do not simply add
up: LTO also shrinks the relocation table.

### A. Build and link (no source change, no feature change)

| # | Change | Saving | Risk | Effort | Notes |
|---|---|---:|---|---|---|
| A1 | **RELR packed relocations** (`-z pack-relative-relocs`) | **36 KiB measured** (568 → 532) | low | small | `.rela.dyn` 35,376 → `.relr.dyn` 552 bytes. KASLR unchanged. Limine supports `DT_RELR` (ChangeLog 2024-06-04; present in the pinned `v11.x` branch, `common/lib/elf.c`). Add `.relr.dyn` to `linker-x86_64.ld` (lld put it in the rodata segment only by luck). Relocation at boot gets faster, not slower. Must boot-test BIOS + UEFI in CI. |
| A2 | **Fat LTO** (`lto = "fat"`, keep 16 codegen units) | **44 KiB measured** (568 → 524) | low-medium | small | Cross-crate inlining and dead-code removal; usually equal or faster. Thin LTO: only 12 KiB. `codegen-units = 1` alone: 24 KiB; fat + cu=1: 32 KiB (worse than fat alone). **Done 2026-12-18 (PR 430):** on main 540 → 492 KiB. `tools/lto-bench.sh 20` under KVM: i7-8750H IPC same-core −12.6 % cycles, IRQ avg −1 %; AMD E2-9000e IRQ avg −5.3 %, IPC within ±2 %. Release build time goes up (a few seconds here). |
| A1+A2 | both | **68 KiB measured** (568 → **500**) | | | Under the soft limit with no source change. |

### B. Small source changes (same behaviour)

| # | Change | Saving | Risk | Effort | Notes |
|---|---|---:|---|---|---|
| B1 | **De-monomorphize `sched::spawn`**: box the closure in the generic wrapper, then call one non-generic `spawn_full(…, Box<dyn FnOnce>)` | **8 KiB measured** (568 → 560) | low | small | Same allocations, same error paths (the box is already made inside today). The 9 `pci::retire<…>` spawns are part of it. Speed: one thread start, irrelevant. |
| B2 | **Pack the console font to 4 bits per pixel** (build-time table from the same Noto glyphs, decoded in `console::draw_at`) | ~16 KiB (33 → 17) | low | medium | 16 grey levels instead of 256 on a 20 px console: should look the same, but check visually (John likes the current look). Alternative: 2 bpp ~25 KiB, visible. Keep Latin-1 (Swedish). |
| B3 | **`Debug` on hot paths**: kernel messages printed with `{:?}` pull in `escape_debug` and the Unicode tables (`grapheme_extend`, printable, alphabetic ~7 KiB) and 69 derived `Debug` impls (6.4 KiB) | 4–8 KiB | low | medium | Print stable error codes/names instead (as `panic::FaultReason` does). Keep `Debug` where tests parse the output, or switch those tests at the same time. |
| B4 | **`i18n::t` as a table**: one string blob + `u16` offsets instead of a 280-arm `match` | ~6 KiB | low | small | Only worth it if the shell stays in the kernel past 0.6; otherwise it leaves with C1. |
| B5 | Sorting: one shared `sort_unstable` for `u64` and one for processes (stable sort of `Arc<Process>` is ~3 KiB) | 2–3 KiB | low | small | `ps` order does not need stability if sorted by a unique id. |

### C. Move to user space (ADR-0003)

| # | Change | Saving | Risk | Effort | Notes |
|---|---|---:|---|---|---|
| C1 | **Shell + i18n + JSON output to a user-space shell** (DONE 2026-12-17 in five steps, PRs 388/390/393/397 and step 5: kernel 532 -> 588 while the user shell grew beside the kernel shell, then 504 KiB once `shell.rs` and `i18n.rs` were removed) | ~70–80 KiB | medium | large | Biggest single item. Needs read-only info syscalls for `ps`, `mem`, `cap`, `hwinfo`, `security`, `event` (most exist as capability/IPC queries or would be small). Kernel keeps the panic screen and fatal boot messages (English, stable codes). The text console stays as the panic/early-boot fallback. |
| C2 | **Session/boot orchestration (`programs.rs`, `session_launcher.rs`) to an init/supervisor process** | ~15–20 KiB | medium | large | Kernel would start one init with the boot capabilities; init starts drivers, TFS, settings, compositor and restarts the session. Fits ADR-0025's supervisor target. Kernel keeps ELF loading and capability granting. |
| C3 | **`hwinfo` / PCI listing / boot-keyboard probe text** | 3–4 KiB | low | small | Leaves with C1 if C1 adds a PCI enumeration query. |

### Not worth moving (checked)

- **ACPI** (`acpi.rs`, ~3.6 KiB): MADT/HPET/FADT are needed before any user process exists
  (SMP, timer, power-off). Moving it would add a syscall surface for ~3 KiB.
- **GPT parsing**: already in user space (`user/gpt.rs`), not in the kernel.
- **xHCI BIOS handoff** (`pci_xhci`, ~3 KiB): has to happen before the kernel trusts the device
  with interrupts; small.
- **PCI revocation, DMA accounting, resets, quarantine**: security boundary (ADR-0026). Possible
  later reduction is by sharing code between the `retire`/`revoke`/`cancel`/`process_gone`
  paths (each 2.6–4 KiB with similar shape), not by moving it. Needs a careful review; not
  estimated here.

### Rejected (listed only so the trade-off is visible)

| Change | Saving | Why not |
|---|---:|---|
| `overflow-checks = false` | 32 KiB measured (568 → 536) | Removes a safety check (DOS-070 relies on it). |
| `opt-level = "z"` | not measured | Ruled out by John (speed). |
| Drop KASLR (static, non-PIE) | ~36 KiB | Removes a security feature; A1 gets the same bytes back with KASLR kept. |
| Drop the release test mode (`kernel::test`) | ~14–20 KiB | The shipped kernel would no longer be booted by 31 QEMU cases. |
| Drop Latin-1 glyphs | 16.5 KiB | Breaks Swedish (å, ä, ö) on the console. |

## Side findings (not size, opened as issues)

- **DOS-188 (#372): writable `.data.rel.ro` for the kernel's lifetime.** `paging.rs` maps the whole data range
  RW, and the linker script puts `.data.rel.ro` and `.got` there. After Limine has relocated the
  image, the ISR table, `toren_trampoline_addr`, vtables and other relocated pointer tables stay
  writable. Fix: own page-aligned `relro` range mapped read-only by `paging::init` (costs at most
  one page of padding). Hardening, not a size item.
- **DOS-189 (#373): local `global_asm!` symbols break the link at other optimization settings.**
  `toren_trampoline_addr` (also `isr_table` and the IRQ table) is defined without `.globl` in
  `global_asm!` and referenced from Rust. With `opt-level = 2` the generic `spawn_full`
  instances land in another codegen unit and `rust-lld` fails with *undefined symbol:
  toren_trampoline_addr*. It works today by codegen-unit placement. B1 or A2 could trigger it;
  declare the symbols `.globl` (plus `.hidden`) first.

## Suggested order

1. A1 RELR (with the linker-script line and CI boot of BIOS + UEFI) and the `.globl` fix (DOS-189).
2. A2 fat LTO, gated on unchanged `ipc_roundtrip_us` / `irq_latency_*` in `make test`.
   After 1 and 2 the kernel is at ~500 KiB, under the soft limit.
3. B1 spawn (−8 KiB), then B2 font (−16 KiB) after a visual check: ~476 KiB.
4. C1 shell to user space when the 0.6 work allows: ~400 KiB, which leaves room for NVMe,
   MSI-X and IOMMU in the kernel.

## How this was measured

```sh
cd kernel && cargo build --release
tests/measure.sh's image_kib on target/x86_64-unknown-none/release/kernel   # 568
llvm-size -A target/x86_64-unknown-none/release/kernel
nm -C -S --size-sort target/x86_64-unknown-none/release/kernel               # per symbol
cargo bloat --release --crates                                              # per crate
# experiments, each in its own target dir:
CARGO_PROFILE_RELEASE_LTO=fat cargo build --release                         # 524
RUSTFLAGS='--cfg chacha20_backend="soft" -C link-arg=-zpack-relative-relocs' cargo build --release   # 532
# both: 500; CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=false: 536 (rejected)
```

None of the experiment kernels was booted (no QEMU in the review environment); CI must boot them.
