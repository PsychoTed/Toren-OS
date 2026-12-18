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

## Amendment 2026-12-18: MPL-2.0 as unmodified dependencies

Decided by John together with [ADR-0032](0032-network-stack-and-browser-track.md). MPL-2.0 is a
weak, per-file copyleft: only the MPL files themselves (and changes to them) stay under MPL; the rest
of a program may use any license. It does not spread to our code the way GPL does.

* **Allowed:** MPL-2.0 crates as **unmodified dependencies** of separate programs and user-mode
  services (for example Servo, Stylo, adblock-rust).
* **Not allowed:** copying MPL code into our own files, or MPL code in the kernel or in `libtoren`.
  Our own code stays MIT OR Apache-2.0.
* **If an MPL file must be changed,** the change stays in that file, under MPL, and is published (in
  practice: upstream or a public fork). Prefer upstreaming.
* **Obligations when distributing binaries:** keep the MPL notices, say in THIRD_PARTY_NOTICES.md
  which components are MPL-2.0, and tell recipients where the source of those files is available
  (upstream is enough while we use them unmodified).
* `deny.toml` gets a per-crate exception for each MPL crate when it is added, never a blanket allow,
  so every MPL dependency is a visible decision.

GPL rules are unchanged: GPL code is never copied in; standalone GPL programs may run on Toren.

