# ADR-0001: Rust (stable, no_std) as language for the kernel

- **Status:** Decided
- **Type:** Technology choice
- **Date:** 2026-12-08 (v0.1)

## Context

The kernel must be written in a language without a runtime environment. Memory errors are the largest class of security bugs in C/C++ systems.

## Decision

Rust, stable channel (no nightly), `no_std`. Own implementation of the Limine protocol since the `limine` crate requires nightly.

## Alternatives considered

C (proven but memory-unsafe), C++ (same), Zig (younger, smaller ecosystem), Rust nightly (unstable).

## Consequences and accepted drawbacks

`unsafe` is still needed in the kernel and must be audited (K5). Certain crates cannot be used without nightly. Rust is a head start, not a proof.
