# ADR-0004: Capability-based security

- **Status:** Decided
- **Type:** Security policy
- **Date:** 2026-12-08

## Context

User-based permissions (Unix, Windows) give every program everything the user can do. A hijacked program then reaches everything.

## Decision

Processes get nothing by default. Access is granted as unforgeable handles. Syscalls take handles, not paths. The kernel holds permissions, delegation and revocation. Services hold richer policy (scope, validity period). See CAPABILITIES.md.

## Alternatives considered

Unix permissions + MAC (SELinux/AppArmor): bolted-on and hard to understand. Permission lists per app (Android): coarse-grained.

## Consequences and accepted drawbacks

Everything must be redesigned around handles, even the Linux layer. Revocation cannot make read data unread.
