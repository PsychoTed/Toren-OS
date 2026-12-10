# ADR-0012: One unified key hierarchy

- **Status:** Decided
- **Type:** Security policy
- **Date:** 2026-12-08

## Context

DESIGN.md and ARCHITECTURE.md described two different constructions (key derived from password + recovery key, respectively wrapped master key).

## Decision

Random master key, wrapped separately by Argon2id(password) and HKDF(recovery key), optionally TPM + PIN. The master key wraps random volume keys with generations. See CRYPTO.md.

## Alternatives considered

Key derived directly from the password (changing password requires re-encryption).

## Consequences and accepted drawbacks

The key packages must be protected and documented openly. Lost password and lost recovery key = lost data.
