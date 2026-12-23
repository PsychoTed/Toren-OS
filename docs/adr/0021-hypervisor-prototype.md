# ADR-0021: Optional hypervisor feature in the kernel, prototyped with x86_vcpu

- **Status:** Decided (prototype scope only; merging the code is a separate decision)
- **Type:** Architecture
- **Date:** 2026-12-10

## Context

[ADR-0022](0022-driver-strategy.md) makes an isolated Linux VM the first way to use existing hardware
drivers, and [ADR-0017](0017-personalities-and-abi-preparations.md) keeps a Linux VM as the fallback
for application compatibility. Both need the kernel to run hardware-virtualized guests. Before any of
that is designed in detail we need evidence that a guest can run on our kernel without breaking the
things the kernel already promises: the timer and scheduler keep working, CPU state does not leak
between guest and host, and memory comes back when a guest is destroyed.

Writing a VMX/SVM layer from scratch is a large amount of hardware-facing `unsafe` code. The
[`x86_vcpu`](https://github.com/arceos-hypervisor/x86_vcpu) crate from the ArceOS hypervisor project
(AxVisor) implements vCPU setup, VMCS/VMCB handling, world switch and nested paging for Intel VT-x and
AMD-V, licensed Apache-2.0. The question was whether to adopt it, use it as a reference, or write our
own, and under which rules a prototype may exist in the kernel at all.

This ADR records the decision taken on 2026-12-10 by the project owner, with the prototype written and
reviewed by an external reviewer (Codex) and checked against the source in this repository.

## Decision

### 1. An optional `hypervisor` cargo feature, off by default

- *(On by default since 2026-12-23, for the driver VM: [ADR-0044](0044-virtual-machine-capability.md).)* The kernel gets
  a cargo feature `hypervisor`. **It is off by default** and the default kernel image
  contains none of the hypervisor code. The feature is selected at build time; it is not a loadable
  module, so [ADR-0003](0003-microkernel.md) (no loadable modules in ring 0) is unaffected.
- `x86_vcpu` **0.7.1** (Apache-2.0) is an optional dependency, enabled only by the feature, together
  with `x86_vlapic` 0.5.4 (Apache-2.0), which `x86_vcpu` uses for the guest's local APIC. *Amended
  2026-12-22:* `x86_vlapic` is gone. It could stop the kernel on odd guest input (DOS-244). The guest's
  APIC is ours, `kernel/src/virtual_guest/lapic.rs`: x2APIC only, with the TSC deadline timer only. The
  vendored crate hands every APIC access to its caller, like any other MSR.
- `x86_vcpu` is vendored in `kernel/third_party/x86_vcpu/`, pinned to the published crate (upstream
  commit `d64451917eb513f3737f7366637cd1e8504b0f84`, SHA-256 of the published archive recorded in
  `THIRD_PARTY_NOTICES.md`). The manifest is patched to build on stable Rust
  ([ADR-0001](0001-stable-rust.md)). Local fixes are kept as separate, documented changes so that the
  diff against upstream stays reviewable (see section 4).
- The crate is adopted **as a component behind our own interfaces**, not as a framework: the kernel
  supplies memory, address translation, timers and host-interrupt handling through the crate's host
  traits (`kernel/src/virtual_guest/runner.rs`), and nothing from ArceOS outside these two crates is
  used. If the crate later blocks us, it can be replaced or forked without touching callers.

### 2. Size: the budget applies to the default kernel

| Build | Kernel size (loaded segments, as `tests/measure.sh` counts) |
|---|---|
| Default (feature off) | 292 KiB, unchanged by the prototype |
| `hypervisor` on, at prototype commit `a198dcd` (measured by Codex) | 392 KiB |
| `hypervisor` on, at integration commit `e291578` (measured 2026-12-10, Rust 1.100.1) | 408 KiB |

Of the growth, `x86_vcpu` is about 37 KiB and `x86_vlapic` about 13 KiB of `.text`; the AMD SVM path
(about 10 KiB) is linked even when only Intel is used. The size budget (soft 300 / hard 384 KiB) applies
to the **default** kernel. A build with the feature on is measured and reported separately and is
allowed to exceed the budget while it is a prototype. Trimming (SVM only when needed, a smaller vLAPIC)
is measured later, and never at the cost of checks or error handling.

### 3. Security rules

These hold for the prototype and for everything built on it:

1. **Creating a VM requires a capability.** Any future way for user mode to create or control a guest
   goes through a capability ([ADR-0004](0004-capabilities.md)). Until capabilities exist (0.5), **only
   an in-kernel test may create a guest**. There is no shell command, syscall or boot option that
   starts a guest outside the test cases.
2. **A guest only gets CPU features whose state we save and restore.** Anything else is hidden in CPUID
   and blocked in hardware. Today that means x87/SSE via FXSAVE; AVX and XSAVE are hidden, attempts to
   set CR4.OSXSAVE are trapped, and XSETBV is refused (on Intel). Full XSAVE/AVX support comes when a
   real workload needs it, with tests that compare host state across guest runs.
3. **The startup check must tell missing hardware support apart from a setup failure.** A machine
   without VT-x/AMD-V, with virtualization disabled in firmware, or without a required feature (nested
   paging, a supported INVEPT type, ASID flush) reports which feature is missing. An error while
   building the VMCS/VMCB or entering the guest is reported as a failure, with the VM-instruction error
   where the hardware gives one.
4. **The host stays in charge.** The host timer and scheduler keep running while a guest runs, a guest
   cannot keep the CPU, and destroying a guest returns every physical page, heap byte and slab object.
5. **No device is given to a guest** in the prototype. The guest has fixed memory and no devices.
   Device assignment follows [ADR-0022](0022-driver-strategy.md) (IOMMU mandatory, fail closed).

### 4. What has been shown, and where

The code lives on branch `prototype/virtual-test-guest-integration` (commit `e291578`, based on main;
the original prototype is `a198dcd` on `prototype/virtual-test-guest`). It adds the feature, the
vendored crate, `kernel/src/virtual_guest*` and test cases run by `make test-virtual-guest`,
`test-virtual-guest-extended` and `test-virtual-guest-restrictions`. These need QEMU with KVM and nested
virtualization.

All three passed on real hardware on 2026-12-10: a ThinkPad with Intel Core i5-3230M (Ivy Bridge),
Linux Mint, QEMU + KVM with `kvm_intel nested=Y`.

- **Proof 1:** a minimal guest (real mode, one page of code, no devices) on one vCPU, started and
  returned via VMCALL four times in a row, with the guest's result checked each time.
- **Proof 2:** a host timer interrupt arrives while the guest runs and is serviced by the host; another
  thread runs on the same CPU before the guest finishes; x87 state is isolated in both directions
  (FXSAVE comparisons of host and guest); physical pages, heap bytes and live slab objects return to
  their baseline over four rounds.
- **Restriction test:** CPUID in the guest hides AVX/XSAVE, attempts to set CR4.OSXSAVE and to execute
  XSETBV are blocked, and AVX in the guest raises #UD while the host's YMM registers are unchanged.
- **Local fix (`fa916bc`)** needed on Ivy Bridge: EPT accessed/dirty bits stay disabled (they exist only
  from Haswell onward), the INVEPT type is chosen from what the CPU supports, and the VM-instruction
  error is read and reported.

## Alternatives considered

- **Write our own VMX/SVM layer now.** Full control and no foreign code, but months of hardware-facing
  `unsafe` before the first guest runs, and the same mistakes others have already fixed. The crate can
  still be replaced later; the feature boundary keeps that cheap.
- **Use x86_vcpu only as a reference.** Kept as the fallback if integration had leaked ArceOS
  assumptions into the kernel. The prototype showed that the host traits are narrow enough
  (frame allocation, address translation, time, host interrupts) to adopt the crate.
- **Adopt AxVisor as a whole.** It brings the ArceOS runtime, its own scheduling and device model. That
  would make another OS's architecture part of ours. Rejected.
- **Hypervisor always compiled in.** Rejected: most installations will not run guests, and the default
  kernel must stay within the size budget and have the smallest possible attack surface.

## Consequences and accepted drawbacks

- About 12 000 lines of third-party code (most of it the two vCPU implementations) enter the
  repository, and must be reviewed before the feature is used outside tests. It is ring 0 code when
  enabled.
- We follow upstream manually: each update means re-pinning, re-applying local fixes and re-running the
  hardware tests.
- **GitHub CI cannot be relied on** to run these tests. The kernel already runs inside QEMU, so the
  test needs nested VMX inside whatever virtualization the CI runner itself uses. Runs on real hardware
  are the evidence, and each such run is recorded in the PR that changes the code. *Amended
  2026-12-22:* QEMU emulates AMD's virtualization without KVM, and once the test guest started in
  64-bit mode with paging on, all three tests ran there (`make test-virtual-guest-emulated`, in CI).
  Intel's is not emulated, so changes to it still need a real machine.
- The feature build is over the hard size limit. That is accepted for a prototype and must be revisited
  before the feature is enabled in any shipped image.

## Open questions

- **AMD SVM first run.** The code has an AMD path (NPT, ASID flush check) but has not run on AMD
  hardware yet.
- **Full XSAVE/AVX** state handling, when a workload needs it, or a permanent decision to hide AVX in
  guests.
- **Merge into main:** under which conditions the branch is merged (review of the vendored code,
  `THIRD_PARTY_NOTICES.md` listing `x86_vlapic` and the crates' own dependencies, a decision on SVM
  trimming). Until then the code stays on its branch.
- **Where the VMM lives.** This ADR covers the vCPU core in the kernel. Device models, virtio back ends
  and guest lifecycle for a Linux guest belong in user mode by default (microkernel,
  [ADR-0003](0003-microkernel.md)); the exact split is a later ADR.
- aarch64 (EL2) virtualization for the Pi 5 track is not covered.

## Sources (fetched 2026-12-10)

- x86_vcpu repository and crate: <https://github.com/arceos-hypervisor/x86_vcpu>,
  <https://docs.rs/x86_vcpu>. License verified from the vendored `Cargo.toml` and `LICENSE` (Apache-2.0).
- x86_vlapic: <https://lib.rs/crates/x86_vlapic> (Apache-2.0).
- Intel 64 and IA-32 Architectures Software Developer's Manual, Vol. 3C (VMX, EPT, INVEPT).
