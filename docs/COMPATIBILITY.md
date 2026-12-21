# Compatibility: Linux, Windows, emulators

Status: long-term plan. Compatibility is a **separate subsystem** on top of the native API. The kernel
is governed only by the ABI requirements in [ADR-0017](adr/0017-personalities-and-abi-preparations.md), which native
programs also need.

**Why it matters:** the largest risk to Toren is too few apps: without users nobody writes apps, and
without apps there are no users. Linux compatibility is the way out of that circle, so it is vital to
the project even though it comes late in the roadmap. The choice of in-process translation (ADR-0017)
stands; a Linux VM is only the fallback (John, 2026-12-10).

Three layers (ADR-0017): (1) minimal kernel with capabilities, mapping and IPC, (2) native programs via mlibc
and a dedicated Rust `std` target on top of syscalls and IPC, where recompilation is the norm, and (3)
unmodified Linux programs via a Linux personality.

```
┌──────────────────────────────────────────┐
│               Programs                   │
├─────────────────────┬────────────────────┤
│ Native programs     │ Linux programs     │
│ Toren API      │ Linux ABI layer    │
├─────────────────────┴────────────────────┤
│           System services                │
├──────────────────────────────────────────┤
│   Capability-based microkernel           │
├──────────────────────────────────────────┤
│               Hardware                   │
└──────────────────────────────────────────┘
```

## The Linux layer

* Translates Linux syscalls to native calls and IPC. **Per-process personality:** the kernel selects
a table based on the process's personality and handles only a few hot calls itself (wait/wake, memory,
threads, exit). The rest are reflected to a Linux runtime **in the program's own process** (like
Fuchsia's Starnix), and shared services are used only for state shared by multiple processes (PIDs,
`/proc`, `fork`, Unix sockets). One IPC hop per call risks becoming expensive (gVisor, which does this,
measured 2–3× more expensive syscalls in 2019; an illustration, not a prediction for us). That refinement
comes from the investigation behind ADR-0017. Which calls get a fast path in the kernel is decided by measurements.
* **On-demand:** the layer is included by default but inactive when idle. No Linux runtime or
compatibility service runs until the first Linux program starts, and resources can be freed when
the last one exits (ADR-0017, requirement 8).
* Linux constants and structs are taken from the crate `linux-raw-sys` (Apache-2.0/MIT), never from
GPL code. Statically linked musl programs are the first test target.
* **Licenses** (ADR-0017): BSD/MIT/Apache code may be brought in, with the license verified per component and
version. MPL/CDDL only as inspiration. No GPL code in our codebase, but standalone GPL programs,
tools and driver VMs may be run. Permissive test suites (e.g. gVisor's syscall tests)
are reused.
* **Linux programs receive no special privileges** just because they expect a traditional
Linux environment. They receive capabilities like all other programs, and the layer presents them as a normal
Linux environment (e.g. a dedicated root directory containing only what the program has been given).
* What the layer must handle, and which is hard: the process model and `fork()` (we only have `spawn`,
see MEMORY.md), file permissions and UID/GID, signals, `/proc`, `/dev`, sockets, `ioctl`, `mmap` with
W^X (programs requiring RWX need a visible capability, see MEMORY.md), futex, threads, and
case-sensitive filenames (hence volumes with Linux policy, see TFS.md).

### Milestones

1. A small **statically linked** Linux program (e.g. a "hello world" built with musl) runs without knowing
that it is running on Toren OS.
2. BusyBox (static) with shell and file tools.
3. Dynamically linked programs (ld.so, glibc).
4. Programs with threads and networking.
5. Graphical programs (the Wayland protocol against our window system). Far off.

Not web browsers, Steam or graphics first.

## Windows (Wine)

Wine runs on top of the Linux layer once it is mature. We do not need to defeat Windows on Tuesday.

## Emulators

* Open-source emulators run sandboxed and are associated with file types, so that a `.rom` opens in the right
emulator.
* They receive capability to the ROM file, display, audio and controller, nothing else.
* JIT emulators work under W^X via double mapping (see MEMORY.md).

## Open questions

* ~~Should the Linux layer reside in a dedicated service or as a library in each program?~~ Answered in
ADR-0017: runtime in the process on the hot path, shared services for shared state.
* Which Linux ABI version are we targeting (kernel version that `uname` reports)?

