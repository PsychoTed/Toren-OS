# ADR-0006: Message IDs, structured events and translation in user mode

- **Status:** Decided
- **Type:** Architecture
- **Date:** 2026-12-08 (v0.1.1, adjusted)

## Context

All text shall be translatable. But a kernel that knows plural forms and grammar for hundreds of languages conflicts with a small kernel.

## Decision

No hardcoded text. In the long run, the kernel sends only event IDs and error codes (ABI.md). Translation happens in user mode, Fluent never in the kernel. Minimal panic and early boot text may exist in the kernel. Commands have `--json`. Today the table resides in the kernel because the shell does. It moves out in v0.5.

## Alternatives considered

Fluent in the kernel (original plan), English only.

## Consequences and accepted drawbacks

Event codes must be defined and kept stable. A translation service is needed before the shell moves out.
