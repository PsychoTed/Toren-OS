# ADR-0007: W^X without exception in the kernel, double mapping for JIT

- **Status:** Superseded by [ADR-0015](0015-physical-wx.md)
- **Type:** Security policy
- **Date:** 2026-12-08 (v0.2)

## Context

W^X stops an entire class of attacks, but can break JIT engines, emulators and Wine.

## Decision

The kernel: W^X without exception. JIT: double mapping (writable and executable view at different addresses) or toggling, as capability. True RWX: explicit, visible capability per program, never default. See MEMORY.md.

## Alternatives considered

Allow RWX for all programs (like regular Linux), forbid JIT completely (like iOS for third parties).

## Consequences and accepted drawbacks

JIT engines requiring true RWX need a visible exception.
