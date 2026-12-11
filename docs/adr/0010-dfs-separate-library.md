# ADR-0010: Own filesystem, developed as a separate library

- **Status:** Decided
- **Type:** Architecture
- **Date:** 2026-12-08

## Context

No existing filesystem fits the license, language and requirements (DFS.md). An own CoW filesystem with encryption is an enormous project in itself.

## Decision

DFS is developed as a separate crate and tested on Linux (power outages, fuzzing, millions of operations) before integration in v0.8. The format has authentication tags, key generations, salt/nonce and transactions from the first writable version. `dfs-recovery` and an open format specification are requirements before encrypted user data is created.

## Alternatives considered

DFS directly in the kernel track in v0.7 (rev. 2), porting ZFS, using RedoxFS straight away.

## Consequences and accepted drawbacks

Two codebases to maintain. Integration later than in rev. 2.
