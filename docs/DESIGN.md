# Design: why Toren OS looks the way it does

This document describes **why**. How it is built is stated in [ARCHITECTURE.md](ARCHITECTURE.md)
and the detail documents. The order is stated in [ROADMAP.md](ROADMAP.md). Individual decisions with alternatives and
drawbacks exist in [adr/](adr/).

Toren OS is not trying to be a new Linux or Windows. It is an attempt to answer the question:
what would an operating system look like if you started from scratch today, with today's knowledge of security,
hardware and the user's rights, without forty years of backwards compatibility governing the kernel?

There is no end date and no promise of version 1.0. Every working milestone is an
achievement in itself.

## Principles (the project's constitution)

Every architectural decision shall be justifiable from one or more of these. A proposal that violates
a principle requires an ADR explaining why.

1. **Your data is yours.** The user holds the key, not the vendor and not the system. Data shall be
readable even if Torenn OS ceases development (openly documented format, standalone
recovery tools). There are no backdoors and no key escrow, and no protection is
weakened because it could be abused. The system is built for the user's right to privacy.
2. **Always recoverable, as far as possible.** The system shall be able to roll back to a known state.
The boundaries of that promise are stated explicitly in [SECURITY\_MODEL.md](SECURITY_MODEL.md).
3. **Least privilege.** No code receives more access than it has explicitly been granted, and no
program receives more simply because the user who started it has more.
4. **Small kernel.** What does not have to reside in ring 0 shall not do so. No loadable modules in ring 0.
5. **The user is in control.** The system works on the user's behalf, not the vendor's. The owner
can change signing keys, choose update sources and install own system builds.
6. **Transparency by default.** The system shall be able to explain what it is doing, why and on whose request:
what permissions a program has (`cap list`), which protections are active (`security`), which
cryptography is used (`crypto status`).
7. **Faults are isolated, they do not spread.** A component that stops working shall affect as small a part of
the system as possible. If audio crashes, you lose audio, not the computer or the document.

And a working rule that follows from them: **verify the foundation before the next feature is built on top.**
Rust gives a head start, not a proof. See [TESTING.md](TESTING.md).

## The main ideas in brief

### Capabilities instead of root

* Processes receive **nothing** by default. All access (files, network, devices, other processes) is given
as capabilities: unforgeable handles that the kernel keeps track of. Syscalls take handles, not
paths. Details: [CAPABILITIES.md](CAPABILITIES.md).
* The question is not "what is this user allowed to do?" but "what does this specific process need for its
task?". An image editor gets the image you open, not the entire home directory.
* **The file picker is the permission** (powerbox): selecting a file in the system's dialog *is* granting
the program permission to it.
* **No omnipotent root**, but clear ownership: *User*, *Administrator* (temporary, specific
capabilities) and *System Owner* (owns the root of trust and security policy). Ownership and
execution rights are two different things. See [IDENTITY.md](IDENTITY.md). `whoami` = `root` in 0.x is a
placeholder.

### Microkernel and isolated drivers

* The kernel handles only memory, scheduling, IPC, capabilities and interrupt routing. Drivers,
filesystem, network and graphics run in user mode.
* User mode does not in itself make a driver safe: DMA, MMIO, interrupts and shared memory must also
be restricted (IOMMU). See [SECURITY\_MODEL.md](SECURITY_MODEL.md).

### Storage

* Copy-on-write with snapshots, pools and volumes instead of fixed partitions, authenticated
encryption. Own filesystem (TFS) which is **developed as a separate library and tested on Linux** before
it enters the system. See [TFS.md](TFS.md).
* **Recovery shall be independent of Toren OS:** the format and key hierarchy are documented
openly, and `tfs-recovery` shall be able to read a volume on Linux, Windows and macOS with
the recovery key.

### Encryption and keys

* **One key hierarchy:** a random master key is protected by two independent wrappings, one from
the password (Argon2id) and one from the recovery key (24 words). The master key wraps
the volume keys. Changing password = re-wrapping a key, not re-encrypting the disk. See [CRYPTO.md](CRYPTO.md).
* At installation, the user must save the recovery key (paper or USB) and confirm it
before anything is encrypted. A lost key is lost data, and that is stated plainly.
* Quantum-safe cryptography from the first signature, and crypto agility as a requirement. CNSA 2.0 is a reference,
not dogma.

### Shell and scripts

* **The shell's command language** (`ls`, `dir`, `copy`, `mem`) and **the scripting language** are two different things.
* Scripting language: **Rhai** (Rust, sandboxed: scripts can only do what the host program exposes). Fallback: Lua.
Not Python (large, hard to sandbox, requires a lot from the OS).
* **Rhai never runs in ring 0.** Scripts run as dedicated processes with their own capabilities and resource limits:
max time, max memory, max recursion, and file and network access only via explicit capabilities.
* **Structured output early:** commands get `--json` (and `--raw` where appropriate) so that scripts and
future graphical tools never need to parse text written for humans.

### Programs and compatibility

* Linux compatibility is a **separate subsystem** alongside the native API, not something governing the kernel.
Linux programs receive no special privileges. First goal: a small statically linked Linux program
that runs without knowing it is running on Toren OS. Since then also programs with windows, and Windows programs through Wine.
See [COMPATIBILITY.md](COMPATIBILITY.md).
* Open-source emulators run sandboxed and are associated with file types.

## Language and region (i18n)

Decided in 0.1.1 and adjusted after the December 2026 review:

* **No hardcoded text.** Everything the user sees goes via message ID. The table is the shell's,
in user mode (`user/shell/src/text.rs`); the kernel has none (since 0.5).
* **The kernel shall eventually emit only structured events and error codes**, not finished text:
`MEMORY\_ALLOCATION\_FAILED requested=4096 available=1024 pid=1042`. Translation is done in
user mode (the shell, a system service or the graphical interface). The translation tables
left the kernel with the shell (0.5). **Fluent ends up in user mode, never in
the kernel.** The kernel retains only a minimal set of texts for panic screen and early boot, when no
services exist: English with stable codes, outside the translation table (done in 0.5, so the
table is only the shell's and leaves with it). Event codes are defined in [ABI.md](ABI.md).
* **English is the source language, the default and the fallback language.** Swedish is an optional
locale (`lang=sv`, the boot menu entry "Toren OS (svenska)"), one translation among others.
* **Never translated:** command names, flags, filenames, error codes, event IDs and technical names
(e.g. `#PF Page fault`). Scripts shall work the same regardless of language and never parse translated
output (hence `--json`).
* **Four separate settings:** language, keyboard layout, time zone and format (date, numbers). Language,
keyboard and time zone are chosen in Settings; the boot line (`lang=sv keymap=se`) also sets language and keyboard.
* **Date** in ISO 8601 (`2026-12-08 18:49:00`) until format settings exist.
* **Plurals and grammar** are handled by Fluent in user mode.
* **UTF-8 everywhere.** The console today draws ASCII + Latin-1. Cyrillic and Greek are straightforward.
Chinese, Japanese and Korean require double-width characters. Arabic and Hebrew belong in a
graphical interface with a proper text shaper (e.g. rustybuzz).
* **Filenames are a property of the volume**, not a global rule. Default for the home volume: preserve
case, compare case-insensitively with Unicode's default rules (language-independent, so Turkish's
i/İ does not produce different results on different machines), normalize to NFC. Volumes for
Linux compatibility and development may be case-sensitive. The volume stores which
Unicode version and which rules it uses, so that a system update never changes which
existing filenames count as the same. See [TFS.md](TFS.md).

## Architectures

* x86\_64 in QEMU is the main platform until the microkernel is stable. aarch64 is kept compilable at all times
(`make check-arm` is included in the tests), then QEMU `virt`, then Raspberry Pi 5.
* Everything CPU-specific behind `kernel/src/arch/`. New architecture = new folder with the same functions.

## Roadmap

There is a single roadmap: [ROADMAP.md](ROADMAP.md).

