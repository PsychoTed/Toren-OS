# ADR-0015: Physical W^X in the kernel, controlled JIT exceptions only in user mode

- **Status:** Decided
- **Type:** Security policy
- **Date:** 2026-12-08 (v0.2, correction)
- **Replaces:** [ADR-0007](0007-wx-policy.md)

## Context

ADR-0007 stated "W^X without exception in the kernel" and "double mapping for JIT" without defining what W^X
means when the same physical memory can be reached via multiple addresses. An external review (Johns, 2026-12-08)
pointed out the risk: the kernel code was mapped read + execute, but all RAM was also mirrored read + write via HHDM.

That was true. The audit per mapping showed 0 violations, but a new audit per physical page showed that
**all 14 code pages in v0.2 were writable via HHDM**. `crash hhdm` could write into the kernel code without
anything stopping it. Each individual mapping followed W^X, but the underlying memory did not.

## Decision

W^X is defined at three levels:

| Level | Definition | Applies to |
|---|---|---|
| **Virtual W^X** | No individual mapping is both writable and executable. | Everywhere, always. `map()` refuses. |
| **Physical W^X** | No physical page is executable via any address and simultaneously writable via another. | The kernel, without exception. |
| **Controlled JIT exception** | A physical page may have a writable and an executable view (double mapping), or toggle between writable and executable. | Only for a process in user mode that has been granted the JIT capability. Never for the kernel's own code. |

Concretely:

1. The kernel's physical image (`EXECUTABLE_AND_MODULES` in the memory map) is mirrored **read-only** in HHDM.
   The kernel writes its data via its normal addresses, never via HHDM.
2. `audit()` checks both levels: virtual violations, physical violations (each writable mapping is compared
   against all executable physical pages) and JIT aliases, which are counted separately.
3. The kernel's JIT mechanism (`mm::jit`) exists to test what is later given to programs. In the kernel
   it is used only by `selftest`, which frees the block immediately. Outside the self-test, JIT aliases shall be 0.
4. True RWX memory for older programs (certain Wine programs, old JITs) is still an explicit,
   visible capability per program, never default. That applies only to user mode.

## Alternatives considered

- **Not mirroring the kernel's memory in HHDM at all.** Also works, but write-protected is sufficient and makes it
  easy to read the kernel's image (e.g. for debugging).
- **Only virtual W^X (as ADR-0007 practically was).** Rejected: one alias is enough to bypass the protection.
- **Forbidding double mapping completely.** Rejected: breaks JIT engines and emulators (see COMPATIBILITY.md).

## Consequences and accepted drawbacks

- The audit is more expensive (two passes over all page tables), but runs only on request.
- Physical W^X is today checked only in the kernel's half of the address space. When processes exist (v0.5),
  the audit must also cover users' address spaces and aliases between processes (shared memory).
- Paths to physical memory other than the CPU's page tables, above all DMA from devices, are not covered.
  That requires IOMMU (v0.6).
