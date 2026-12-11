# ADR-0009: Quantum-safe cryptography and crypto-agility

- **Status:** Decided
- **Type:** Algorithm choice
- **Date:** 2026-12-08 (rev. 3)

## Context

NIST phases out RSA/ECC 2030–2035. NSA (Dec 2, 2026) warns of unknown weaknesses in certain systems in use. The new lattice algorithms are young.

## Decision

Signatures everywhere: SLH-DSA-SHA2-256s + ML-DSA-87 (both must match). Key exchange: ML-KEM-1024 + X25519. Disk: AES-256 AEAD. SHA-384/512. Crypto-agility is a requirement. CNSA 2.0 is a reference, not dogma. See CRYPTO.md.

## Alternatives considered

LMS for boot (rev. 2; CNSA-approved but stateful, too large an operational risk without HSM), only ML-DSA (one family), only classical crypto.

## Consequences and accepted drawbacks

Large signatures (approx. 34 KB). Deviation from CNSA 2.0 (SLH-DSA is not approved there). Slow signing, which does not matter for infrequent signatures.
