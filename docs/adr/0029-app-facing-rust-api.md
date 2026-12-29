# ADR-0029: The app-facing Rust API: layers, stability, capabilities, errors and waiting

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Implementation:** Partly built (2026-12-29): `libtoren`, the service clients, and the toolkit. **Not built:** `std` for Toren (`x86_64-unknown-toren`), mlibc, and the one wait set (`WaitSet`).
- **Type:** Architecture
- **Supplements:** [ADR-0017](0017-personalities-and-abi-preparations.md), [ADR-0019](0019-gui-in-user-mode.md), [ADR-0023](0023-capabilities-and-ipc-implementation.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0028](0028-settings-storage-and-themes.md)
- **Details:** [docs/API.md](../API.md) (area table, kernel gap list)
- **Date:** 2026-12-17

## Context

Programs today call the kernel through `user/libtoren`: a thin, mostly safe wrapper over the raw
syscalls (handles, endpoints, notifications, memory objects, input, PCI, power) plus the startup
block parser and a wire helper. Each service (file service, GUI, block drivers) has its own
protocol file that clients include directly. That was right for bring-up, but it leaves no answer to
three questions an app author asks first:

1. Which layer may I depend on, and what will not break under me?
2. How do I get access to anything (files, the screen, settings) when there is no ambient authority?
3. How do I wait for several things at once without a poll loop?

ADR-0017 already plans an own Rust `std` target and mlibc for C, and requirement 7 asks for "one wait
call". [docs/ABI.md](../ABI.md) leaves open whether programs call the kernel directly or always through
the library. The kernel ABI is still moving (0.24 on 2026-12-17), so apps must not be written
against it.

## Decision

### 1. Five layers, apps use the top three

| Layer | Crate (target name) | Contents | Who uses it |
|---|---|---|---|
| L0 | kernel syscall ABI | numbers, registers, error codes, startup block ([ABI.md](../ABI.md)) | only L1 |
| L1 | `toren-sys` (today `libtoren::sys` + the raw calls in `libtoren`) | one `unsafe fn` per syscall, no policy, `#![no_std]`, no allocation | L2, mlibc, the `std` port |
| L2 | `libtoren` | safe types: owned and typed capabilities, `Deadline`, `Error`, `WaitSet`, threads, memory objects, startup grants | system services, drivers, L3 |
| L3 | service clients: `toren-fs`, `toren-gui` (toolkit), `toren-settings`, `toren-session`, later `toren-net`, `toren-audio` | typed requests over IPC; each owns its protocol and version check | apps |
| L4 | `std` for `x86_64-unknown-toren` (later `aarch64-unknown-toren`), mlibc for C | `std::fs`, `std::thread`, `std::time`, `std::sync` on top of L2 and L3 | apps, ported software |

Rules:

- **The ABI is the contract, the library is the supported way in.** App code never issues syscalls.
  Drivers and services may use L1 where L2 has no wrapper yet, and each such use is a reason to add one.
- **Protocol files move behind L3.** `tfs-protocol.rs`, `gui/proto` and later the settings protocol
  stay the wire definition, but apps import the client crate, not the wire file.
- **`std` waits for the ABI to settle** (decided 2026-12-16: after 0.5 "Usable"). L2/L3 are designed
  so that `std` is a thin mapping; nothing in L4 talks to the kernel directly.

### 2. Stability and versioning

- Each crate follows SemVer on its own. Until 1.0, `0.x` minor bumps may break; every break gets a
  changelog fragment and a migration note in [API.md](../API.md).
- **Three version numbers, never mixed:** the kernel ABI version (`abi_version`), each service
  protocol's `PROTOCOL`/`VERSION` pair, and the crate version. A crate states the minimum ABI and
  protocol versions it needs; L2 checks the ABI version from the startup block before `main` and exits
  with a clear message instead of failing on the first unknown syscall.
- Public enums (`Error`, events, rights) are `#[non_exhaustive]`; new variants are not breaking.
- Calls whose kernel support is missing or temporary sit behind an `unstable-<name>` Cargo feature
  (for example `debug_write`, which ABI.md already marks as temporary). Nothing behind such a feature is
  covered by the stability promise.
- Deprecation: a replaced call stays at least one minor release with `#[deprecated]` and a pointer to
  the new one.

### 3. Capabilities in the API: no ambient authority

- Every resource is a **typed capability object** that owns its handle and closes it on drop
  (`Endpoint`, `Notification`, `MemoryObject`, `Directory`, `File`, `Window`, `SettingsScope`, ...).
  `Handle`/`OwnedHandle` remain for L1/L2 and for generic passing; typed wrappers check the kind with
  `cap_info` once when constructed from a raw handle.
- **Rights are part of the type where it matters** (`Endpoint<Send>`, `Endpoint<Receive>`), so a
  missing right is a compile error, not `CAP_DENIED` at run time. Rare combinations keep a runtime
  check.
- **All authority comes in through the startup block** (`Startup::take::<T>("name")`), through an IPC
  reply, or through the powerbox (ADR-0027). There is no global `open("/path")`: file access is
  relative to a `Directory` capability the app was given (the model of cap-std / WASI preopens).
  `std::fs::File::open` in the `std` port resolves against the app's granted directories and fails with
  `PermissionDenied` outside them.
- Passing a capability is explicit and moves it (the kernel semantics). Keeping a copy means calling
  `derive` first; the API names this `share()` (derive + `TRANSFERABLE`) and `lend_once()` (derive +
  `ONCE`), so the common cases are one call and attenuation is visible in the code.
- Revocation surfaces as `Error::Revoked` on the next use and, where the kernel offers it (memory
  mappings), as an event in the wait set.

### 4. Error model

- L2 has one `Error` enum that mirrors the stable kernel codes 1:1 (`InvalidHandle`, `CapDenied`,
  `CapRevoked`, `NoMemory`, `InvalidArgument`, `WouldBlock`, `TimedOut`, `PeerDead`, `NotSupported`,
  `WxViolation`) plus `Protocol` for a malformed reply.
- Each L3 crate has its own error enum = `Transport(libtoren::Error)` + its domain errors (the file
  service's `NotFound`, `Exists`, `NoSpace`, ...). Domain codes on the wire stay stable numbers.
- Errors are values. Nothing in L1-L3 panics on a kernel or service error, and arithmetic on values
  that came from the kernel or a peer uses `checked_*` (same rule as DOS-070 in the kernel).
- [API.md](../API.md) keeps one mapping table to `std::io::ErrorKind`, so the `std` port has no
  judgement calls.

### 5. Waiting: one wait call, built on notifications

- The unit of waiting is a **`WaitSet`** in L2: one notification object plus a bit allocator
  (64 sources per set). Every event source the kernel can bind to a notification registers there:
  endpoints with queued calls or a vanished peer (`endpoint_bind`), input (`input_bind`), device
  interrupts (`pci_irq_bind`), revoked mappings (`mem_map_object`'s `notify`), and timers.
  `WaitSet::wait(deadline)` is a single `notify_wait` and returns which sources are ready. This is the
  "one wait call" of ADR-0017 requirement 7 for everything that exists today.
- Every blocking call takes a `Deadline` (`Now`, `Never`, `At(t)`); there are no blocking calls
  without one. Timeouts and sleeps are deadlines on a private notification until a timer object exists.
- **Async is a library, not a kernel feature.** An optional executor (`toren-async`) runs futures on a
  `WaitSet`. Synchronous `ipc_call` stays the base; an async client call needs a kernel change (gap
  list in API.md) or a helper thread.
- Locks, condition variables, thread join and `std::sync` need the wait-on-address primitive of
  ADR-0017 requirement 3, which does not exist. Until it does, L2 offers only a notification-based
  mutex for services; the `std` port is blocked on it.

### 6. Existing Rust code: two routes, not one

- **Source** that uses `std` recompiles for `x86_64-unknown-toren` unchanged once the `std` port
  exists. The target is not declared `unix` at first, so crates fail at build time, not at run time.
  POSIX-using crates (`libc`, `nix`) come later through mlibc. Linux-only APIs (`epoll`, `io_uring`,
  `/proc`) are not offered natively; crates using them are ported (a `mio` backend on `WaitSet` first).
- **Unmodified Linux binaries**, Rust or not, run through the Linux personality (ADR-0017). There is no
  separate "Linux Rust API" to copy: Rust on Linux is Linux syscalls through libc, which is exactly what
  the personality translates.
- Details, the module mapping and the toolchain limits (new targets need nightly until tier 2) are in
  [API.md](../API.md#portability-of-existing-rust-apps).
- **Toolchain (decided by John 2026-12-17, provisional, revisit later):** the kernel, services, drivers
  and every other crate stay on stable Rust per ADR-0001. Only the `std` port target for apps may use
  nightly (`-Z build-std`) until the target reaches tier 2 upstream.

### 7. What the kernel must add

The area table and the prioritized list of missing kernel calls live in [API.md](../API.md) so they
can be updated per PR without amending this ADR. A kernel PR that closes a gap updates that table in
the same commit (CONTRIBUTING: code and docs together).

## Alternatives considered

- **Apps call syscalls directly, the library is optional.** Rejected: the ABI changes every few days,
  and capability misuse would only show at run time. The ABI stays the security boundary either way.
- **Start with the `std` port now.** Rejected for now: it would freeze a syscall surface that still
  lacks futexes, process creation and entropy, and `std` hides capabilities behind paths.
- **Path-based global file API (POSIX style) with checks in the file service.** Rejected: ambient
  authority is exactly what ADR-0027 removes. POSIX paths come back only inside the Linux personality.
- **Async/await in the kernel ABI (completion queues like io_uring).** Not rejected for good, but
  deferred: measure first (ADR-0017 requirement 9). The `WaitSet` design does not block adding a
  completion queue later as one more source.

## Consequences and accepted drawbacks

- Two crates to maintain where there is one today (`toren-sys` split out of `libtoren`), and one client
  crate per service. Size is unaffected (all user space, kernel budget untouched).
- Typed rights add generic parameters to signatures; we accept that for compile-time checks.
- Until wait-on-address and user-space process creation exist, the API cannot offer ordinary threads
  with locks or "start another program", which limits what third-party apps can do before 0.6.
- Every new service must ship a client crate and an error mapping, not just a protocol file.
