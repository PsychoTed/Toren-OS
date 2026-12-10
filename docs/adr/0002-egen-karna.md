# ADR-0002: Own kernel, not Linux

- **Status:** Decided
- **Type:** Architecture
- **Date:** 2026-12-08 (v0.1)

## Context

The goal is to test what an OS looks like without forty years of baggage. On Linux, root, global paths, loadable modules and a monolithic kernel are inherited.

## Decision

Own kernel from scratch. Linux programs are supported later via a compatibility layer (COMPATIBILITY.md).

## Alternatives considered

Linux with a stricter sandbox (faster to a usable system, but inherits the architecture), Redox OS as base (good role model, but another project's decisions), seL4 as base (verified, but C and own build environment).

## Consequences and accepted drawbacks

An enormous amount of work for drivers and programs. No promise of a complete desktop system.
