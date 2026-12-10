# ADR-0005: Limine as bootloader (for now)

- **Status:** Decided
- **Type:** Implementation
- **Date:** 2026-12-08 (v0.1)

## Context

The kernel needs to boot from both BIOS and UEFI without us writing our own bootloader first.

## Decision

Limine 11 (branch v11.x-binary), BSD-2-Clause, with KASLR and hash verification of the kernel.

## Alternatives considered

GRUB (GPL, large), own UEFI loader (more work now), the bootloader crate (x86 only).

## Consequences and accepted drawbacks

Limine verifies hashes, not signatures. For verified boot (v0.9), Limine must be signed with the owner's key, or replaced by an own minimal loader (open question in BOOT.md).
