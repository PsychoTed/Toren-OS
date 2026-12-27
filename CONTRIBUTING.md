# Contributing to Toren OS

Glad you want to help out. The project is small and experimental, so a few rules make a big difference.

## Core Rules

0. **Code and documentation change in the same commit.** If a commit changes how something works
(commands, memory layout, security protections, formats, interfaces), the same commit must update
the document describing it, plus an entry in the changelog. The entry is written as a **fragment**,
a separate file in [`changelog.d/`](changelog.d/README.md), not directly under "Unreleased" in
`CHANGELOG.md` (that way parallel PRs do not collide). A reviewer should be able to
reject a change solely because the documentation did not follow. Documents describing something
not yet built must state so explicitly ("plan", "target state"). A change of the kernel's ABI
also adds a file in [`kernel/abi.d/`](kernel/abi.d/README.md), which gives it its version number.
1. **Read the principles** in [docs/DESIGN.md](docs/DESIGN.md). A proposal that violates a principle
needs an ADR (see [docs/adr/](docs/adr/)).
2. **No loadable modules in ring 0.** No exceptions.
3. **Tests first:** a change in the kernel must have tests running in QEMU (`make test`, see
[docs/TESTING.md](docs/TESTING.md)). Never loosen a test to make CI green.
Security-relevant code must have a test attempting to break the corresponding invariant in
[docs/SECURITY\_MODEL.md](docs/SECURITY_MODEL.md).
4. **`unsafe`** only where it is needed, each block with a `// SAFETY:` comment. A list of the
modules that use `unsafe` (`docs/UNSAFE.md`) is planned but does not exist yet; new safe-only
modules should start with `#![forbid(unsafe_code)]`.
5. **No new dependencies** without justification. No GPL dependencies (the license is MIT OR Apache-2.0). MPL-2.0 only as unmodified dependencies of separate programs or user-mode services, never copied into our files ([ADR-0008](docs/adr/0008-license.md)).
6. **No hardcoded text** in the user interface. Every text a user can see lives in the program's
Fluent files (`i18n/en.ftl`, `sv.ftl`, `de.ftl`, `fr.ftl`) and is shown through its message ID
([ADR-0033](docs/adr/0033-app-toolkit-api.md) section 6). A PR that adds a text adds it in English and
Swedish; German and French may be machine-translated and are then marked `# status: machine-translated`
until a fluent speaker has checked them. CI rejects missing IDs and string literals in UI code.
7. **Never write cryptography yourself.** Use audited libraries (see [docs/CRYPTO.md](docs/CRYPTO.md)).
8. **Honest claims** in documentation: every guarantee states its preconditions.
9. **Never skip hardware or firmware data silently.** Code that reads the memory map, ACPI, PCI, USB,
disks, displays or CPU lists may have fixed limits, but when it leaves something out (a limit, a failed
read, a bad checksum, an unsupported form) it prints a line that says what was skipped, how much there
was and which limit or error stopped it. A plain `continue`, `break`, `.take(N)`, `.ok()` or
`unwrap_or_default()` on such data is a review finding. How to write the line and what to test:
[docs/HARDWARE_PORTABILITY.md](docs/HARDWARE_PORTABILITY.md#never-skip-silently).
10. **A driver starts its device from the beginning.** Never trust what the firmware, another system or
an earlier start of Toren left in a device: a warm restart does not clear it. Reset the device the way its
specification says, or, if it has no reset, write every setting that the driver depends on. What to do
and what each driver does: [docs/HARDWARE_PORTABILITY.md](docs/HARDWARE_PORTABILITY.md#never-trust-what-was-left-in-a-device).

## Audit Findings

Findings from audits are numbered per codebase, so it is clear where they belong: **DOS-NNN** for
the kernel and the rest of the system, **TFS-NNN** for the TFS library (`tfs/`) and **GUI-NNN** for the
graphical user interface (toolkit, compositor, display driver; see
[ADR-0019](docs/adr/0019-gui-in-user-mode.md)). Numbers are never reused. TFS was called DFS before
the rename to Toren OS: findings DFS-001–012 keep their IDs, and new TFS findings continue from TFS-013.
A PR fixing findings specifies them in the title or description and accounts for each ID separately.
Every open finding has a GitHub issue titled `<ID>: summary` with the label `finding` and an area label
(`kernel`, `gui`, `tfs`, `usb`); the PR that fixes it closes the issue.

**No known defects are merged (John, 2026-12-20).** Findings from the review of an app or feature PR,
low ones included, are fixed in that PR before it is merged, not left as follow-ups.

## Language

* Code, identifiers, command names and the system's own files: English.
* User interface, documentation and new code comments: English. English is the default language;
Swedish is an optional locale (`lang=sv`). Older code comments are still partly Swedish and are
translated over time; translations are welcome.

## License for Contributions

Unless explicitly stated otherwise, contributions are licensed under MIT OR Apache-2.0, without additional terms.
New source files start with:

```rust
// SPDX-License-Identifier: MIT OR Apache-2.0
```

## AI-Generated Code

Welcome, but the same requirements apply: whoever submits the code is responsible for it being understood, tested and
reviewed. That the code is generated is no reason to trust it more.

## Security Issues

Reported privately, see [SECURITY.md](SECURITY.md).

