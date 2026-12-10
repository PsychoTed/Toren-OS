# ADR-0008: License: MIT OR Apache-2.0

- **Status:** Decided
- **Type:** Core principle
- **Date:** 2026-12-08

## Context

The license determines which code we may borrow and what others may do with ours.

## Decision

Dual license MIT OR Apache-2.0, like Rust. Contributions are licensed the same way. SPDX line `// SPDX-License-Identifier: MIT OR Apache-2.0` in source files and `license = "MIT OR Apache-2.0"` in Cargo.toml.

## Alternatives considered

GPL-2.0/3.0 (requires changes to be shared and would open up for btrfs and Linux code, but others then cannot use our code in projects that are not GPL), MPL-2.0.

## Consequences and accepted drawbacks

GPL code (btrfs, bcachefs, Linux drivers) may not be copied in, only studied. A company can take the code, modify it, sell it and never share back. That is a deliberate choice: sharing is caring.

The freedom is broad, but not unconditional: both MIT and Apache-2.0 require that the license text and copyright notices accompany redistribution, and Apache-2.0 furthermore requires that modified files are marked and that any NOTICE file accompanies it. Therefore, the ISO file and binary releases shall contain LICENSE-MIT, LICENSE-APACHE and THIRD_PARTY_NOTICES.md.
