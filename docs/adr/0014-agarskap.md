# ADR-0014: User, Administrator and System Owner

- **Status:** Decided
- **Type:** Core principle
- **Date:** 2026-12-08

## Context

Without root, someone must still own the root of trust. Otherwise the project itself becomes the new ruler.

## Decision

Three levels (IDENTITY.md). System Owner owns keys and policy, can install own builds and turn off verification (visibly). Ownership grants no execution rights: programs never get the owner's power just because the owner is logged in.

## Alternatives considered

Root (omnipotent account), vendor control (locked down like iOS).

## Consequences and accepted drawbacks

Trusted path and owner dialogs must be built. Harder to prove ownership without TPM.
