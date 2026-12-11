# ADR-0011: Rhai as scripting language, never in ring 0

- **Status:** Decided
- **Type:** Technology choice
- **Date:** 2026-12-08

## Context

Automation is needed, but a scripting language is a large attack surface and can consume resources.

## Decision

Rhai (fallback: Lua), separate from the shell's command language. Runs as separate processes in user mode with own capabilities and limits for time, memory and recursion. File and network access only via explicit capabilities.

## Alternatives considered

Python (too large, hard to sandbox), shell language only (too weak), Rhai in the kernel (violates principle 4).

## Consequences and accepted drawbacks

Requires user mode (v0.6) before scripts exist.
