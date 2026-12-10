# ADR-0013: Filename policy per volume

- **Status:** Decided
- **Type:** Architecture
- **Date:** 2026-12-08

## Context

Case-insensitive filenames suit regular users, but break Linux programs, Git and build systems.

## Decision

The policy (case, normalization, Unicode version) is a property of the volume and is stored in it. Home volume: preserve case, compare insensitively, NFC. Linux volume: byte-exact. See DFS.md.

## Alternatives considered

One global rule for the entire system (original plan in DESIGN.md).

## Consequences and accepted drawbacks

Programs must handle both kinds of volumes. Upgrading the Unicode version requires collision checking.
