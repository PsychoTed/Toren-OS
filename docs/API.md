# API: the app-facing Rust interface

Design document for [ADR-0029](adr/0029-app-facing-rust-api.md). It lists every call an ordinary app
needs, which kernel syscall or service backs it, and what is still missing. Nothing here is built
beyond what the **Status** column says. The kernel side is in [ABI.md](ABI.md) (ABI 0.24 when this was
written, 0.25 since `random_fill`); the GUI toolkit surface is designed in [PROPOSAL-GUI-API.md](PROPOSAL-GUI-API.md) and only
summarized here.

**Status values:** **exists** = a safe call in `libtoren` (or the client crate) works today;
**partial** = the kernel or service has it but with a limit that matters to apps, or only a raw or
unsafe wrapper exists; **library** = only user-space work is missing; **missing (kernel)** = needs a
new or changed syscall; **missing (service)** = needs a new or extended user-space service.

A kernel PR that closes a gap updates this file in the same commit.

## Layers

```
app code
  │  std (x86_64-unknown-toren, after 0.5)   mlibc (C)
  │  L3 service clients: toren-fs, toren-gui, toren-settings, toren-session, ...
  │  L2 libtoren: typed capabilities, Error, Deadline, WaitSet, threads, memory
  │  L1 toren-sys: one unsafe fn per syscall
  ▼  L0 kernel syscall ABI (ABI.md)
```

## Error mapping (`libtoren::Error` → `std::io::ErrorKind`)

| Kernel code | `Error` | `io::ErrorKind` |
|---|---|---|
| 1 `INVALID_HANDLE` | `InvalidHandle` | `InvalidInput` |
| 2 `CAP_DENIED` | `CapDenied` | `PermissionDenied` |
| 3 `CAP_REVOKED` | `CapRevoked` | `PermissionDenied` |
| 4 `NO_MEMORY` | `NoMemory` | `OutOfMemory` |
| 5 `INVALID_ARGUMENT` | `InvalidArgument` | `InvalidInput` |
| 6 `WOULD_BLOCK` | `WouldBlock` | `WouldBlock` |
| 7 `TIMED_OUT` | `TimedOut` | `TimedOut` |
| 8 `PEER_DEAD` | `PeerDead` | `BrokenPipe` |
| 9 `NOT_SUPPORTED` | `NotSupported` | `Unsupported` |
| 10 `WX_VIOLATION` | `WxViolation` | `PermissionDenied` |
| (malformed reply) | `Protocol` | `InvalidData` |

File service codes: `NOT_FOUND` → `NotFound`, `EXISTS` → `AlreadyExists`, `NOT_A_DIRECTORY` →
`NotADirectory`, `IS_A_DIRECTORY` → `IsADirectory`, `NOT_EMPTY` → `DirectoryNotEmpty`, `NO_SPACE` →
`StorageFull`, `INVALID_NAME` → `InvalidFilename`, `NO_DISK`/`DISK`/`INTERNAL` → `Other`.

## API areas

### Startup and capabilities

| Call | Backed by | Status |
|---|---|---|
| `Startup::take::<T>(name)`: typed grant from the startup block | startup block (ABI.md) | partial: `Startup::capability(name)` returns a raw `Handle`; typed `take` is library |
| `T::share()` / `lend_once()` / `attenuate(rights)` | `cap_derive` (10) | partial: `Handle::derive` exists, untyped |
| `revoke()`, drop = close | `cap_revoke` (11), `cap_close` (12) | exists (`OwnedHandle` closes on drop) |
| kind/rights check when wrapping a raw handle | `cap_info` (13) | exists |
| ABI version check before `main` | `abi_version` (0), startup block | library |
| ask the user for a file or folder (powerbox) | powerbox service (ADR-0027) | missing (service) |

### Process and threads

| Call | Backed by | Status |
|---|---|---|
| `process::exit(code)` | `exit` (1) | exists |
| `thread::spawn(f)` (allocates stack, TLS) | `thread_create` (6), `mem_map` (4), `thread_set_base` (9) | partial: unsafe raw call only; limit 1,024 threads per process |
| `JoinHandle::join()` | wait-on-address on a thread-exit word | missing (kernel) |
| `thread::yield_now()` | `yield` (2) | exists |
| `thread::sleep(d)` | `notify_wait` (20) with deadline on a private notification | library |
| thread-local storage (`#[thread_local]`) | `thread_set_base` (9) + loader support for `PT_TLS` | partial: base exists; ELF loader refuses `PT_TLS` |
| start another program with chosen grants | `process_spawn` (37, ADR-0030) with a `spawner` capability | exists (raw call); only the kernel hands out spawners, none to apps yet |
| wait for a child, read its exit code, stop it | `process_ctl` (38): status, kill, bind to a notification | exists (raw call) |
| command-line arguments | startup block arguments | exists (`Startup::args`) |
| environment variables | none by design; settings or grants instead | n/a |

### Memory

| Call | Backed by | Status |
|---|---|---|
| global allocator for `alloc`/`Vec` | `mem_map` (4), `mem_unmap` (5) | library (each program brings its own heap today) |
| `MemoryObject::new(pages)`, map, share | `mem_create` (21), `mem_map_object` (22) | partial: map is unsafe raw; at most 1024 objects mapped per process |
| change protection (none, `R`, `R` + `W`) | `mem_protect` (50) | partial: unsafe raw call only |
| executable mappings (loaders, JIT per ADR-0015) | `mem_protect` (50), or `mem_map` (4) that fills the pages, with a `new-code` capability | only for Linux programs (ABI 0.56 and 0.75, ADR-0047, ADR-0061); native programs get `NOT_SUPPORTED` |
| copy-on-write clone of an object | ADR-0017 requirement 5 | missing (kernel) |
| memory usage / quota left | query call | missing (kernel); a program can have all the memory that the system's reserve leaves (ADR-0039) |

### IPC and waiting

| Call | Backed by | Status |
|---|---|---|
| `Endpoint::create`, `call`, `recv`, `reply` | 14–17 | exists |
| `Notification::create`, `signal`, `wait` | 18–20 | exists |
| `WaitSet` (one wait for all sources) | one notification + `endpoint_bind` (26), `input_bind` (25), `pci_irq_bind` (31), map-revoke notify (22) | library (bindings exist) |
| timers in a `WaitSet` (several deadlines) | one-shot timer object that signals a notification | missing (kernel); single deadline per wait works |
| async client call (send, get reply as an event) | non-blocking `ipc_call` with reply notification | missing (kernel); workaround: helper thread |
| `Mutex`, `Condvar`, `Once`, `park` | wait-on-address, multi-wait (ADR-0017 req. 3) | missing (kernel) |
| messages over 4 KiB | memory object passed in the call | library (pattern), exists in kernel |

### Time

| Call | Backed by | Status |
|---|---|---|
| `Instant::now()` | `clock_get` (7): `Result<u64, Error>`, nanoseconds since boot, monotonic | exists |
| app timers (game clock, delayed message) | toolkit `App::timers` (`every`, `stopwatch`, `after`) on `clock_get` deadlines | exists (toolkit apps) |
| fast `Instant::now()` without a syscall | `processor_counter` (ABI 0.70, ADR-0017 req. 4) | the numbers exist on x86-64; std does not use them |
| `SystemTime::now()` (date and time, UTC) | `wall_clock_get` (34) | partial: seconds since midnight only, no date, RTC time zone unknown |
| time zone | `toren-time`, with the user's zone from the settings service ([ADR-0057](adr/0057-time-zones-in-the-programs.md)) | exists (`toren_time::local` in toolkit apps) |
| locale | settings service | missing (service) |

### Files (TFS through the file service)

| Call | Backed by | Status |
|---|---|---|
| list a directory | file service `LIST` | partial: path-based, whole namespace, no per-app root |
| read, write at offset | `READ`, `WRITE` | partial: one message per call (≤ 4 KiB), write at offset 0 truncates |
| create directory, remove | `MKDIR`, `REMOVE` | exists in service, no client crate |
| `Directory` capability (open relative, attenuate to read-only) | per-subtree grant in the file service | missing (service) |
| open file handle, seek, `stat`, rename, flush/sync | file service protocol | missing (service) |
| large transfers | shared memory object per request | missing (service) |
| change notifications (watch) | service → notification | missing (service) |

### GUI and input

Designed in [PROPOSAL-GUI-API.md](PROPOSAL-GUI-API.md); summary of what an app touches:

| Call | Backed by | Status |
|---|---|---|
| open window, title, close/configure events | GUI control protocol (`gui/proto`) | exists: app toolkit `toren_gui::app` (ADR-0033) with the `apps/toren-app` backend; rustdoc with `make app-docs` |
| app-drawn content (game boards, charts) | toolkit `canvas` with accessible regions (ADR-0033 section 2), CPU rendered with tiny-skia; the `Canvas` rustdoc has tested examples for click vs drag vs keyboard, overlapping regions and contextual actions | exists (toolkit apps) |
| draw into a shared buffer, present | memory objects + protocol | exists |
| popup menus | toolkit `menu` with `Element::popup` (a button), `Element::context_menu` (secondary button, Menu key, Shift+F10) and `List::row_menu`; drawn inside the window (ADR-0041) | exists (toolkit apps) |
| keyboard, pointer, wheel events | delivered by the compositor in the protocol; apps never get the raw `input` capability. Toolkit apps get them as widget messages: `on_press` (primary button, Enter, Space) and `on_secondary_press` (secondary button, Menu key, Shift+F10), and keys no widget uses as `App::key` (presses and repeats) and `App::key_release` (each release whose press the app got; held keys are released for it on focus loss or input reset); the wheel scrolls the `list` under the pointer (ADR-0041) or goes to a `canvas` | exists |
| window focus and minimize | protocol 13 `SelectActivity`/`Activity`; toolkit `App::activity` (`focused`, `minimized`) | exists (toolkit apps) |
| a file the user picks | `Task::OpenFile` / `Task::SaveFile`, then `App::file_picked` with a `PickedFile` (`read(max)`, `replace`, and `share` for a system service that takes the file itself); manifest grant `files`, or `files-rw` to change an opened file (ADR-0037) | exists (toolkit apps; one file per pick) |
| app's private data (high score, draft) | `toren_app::data::{read, write}` on a folder capability from the powerbox (protocol 13 pick `AppData`, ADR-0038 section 5); `App::data_ready` says when | exists (toolkit apps; one level of small files, at most `MAX_FILE`) |
| text input / IME, clipboard, drag and drop | compositor services | missing (service) |
| theme colours | settings service (ADR-0028); toolkit `Role` values follow the user's theme live | exists (toolkit apps; read-only `settings-read` grant) |
| desktop notifications | notification service | missing (service) |

### Settings

| Call | Backed by | Status |
|---|---|---|
| Typed get, set and watch | `toren-settings` over settings service (ADR-0028 §4) | exists for desktop clients with a settings grant |
| `SettingsScope` for an arbitrary app's own namespace | scoped settings grants | missing (service) |
| Save component layout | compositor-only desktop settings grant (ADR-0028 §6) | partial: the start button, usage, tray, clock and dock (ADR-0031) each float per output and persist; the clock has a look; panel edge and sizes are missing |
| read system settings | settings service | partial: desktop clients can read the compiled schema; read-only client grants are future work |

### Session, apps and power

| Call | Backed by | Status |
|---|---|---|
| launch an app from the launcher | session launcher endpoint (ABI.md, module name and grant bits from the app manifest, ADR-0036) | partial: compositor only; apps are registered by `apps/<id>/app.conf` ([apps/README.md](../apps/README.md#adding-an-app)) |
| power off / restart | `power` (35) | partial: compositor only (by design); apps would ask the session, not the kernel |
| lock screen, log out | session service | missing (service) |

### Devices (drivers only, not apps)

| Call | Backed by | Status |
|---|---|---|
| PCI config, MMIO, DMA, bus master, IRQ | 27–31 | exists (unsafe where memory is mapped) |
| more than one interrupt vector | `pci_irq_bind` | missing (kernel); MSI-X entry 0 only |
| block device | block protocol (`user/block-protocol.rs`) | exists for services |

### Later

| Area | Needs |
|---|---|
| Networking (`std::net`) | NIC driver (virtio-net first), network service, socket protocol; no kernel calls beyond the driver ABI |
| Audio | ADR-0018 RT1–RT8 (RT class, PI futex, hi-res timers, mlock) |
| Random numbers (`HashMap` seeds, keys) | `random_fill` (syscall 36, ABI 0.25) exists; a safe `std` wrapper does not yet |
| Console output (`println!`) | console service; `debug_write` (3) is temporary |

## Portability of existing Rust apps

There is no separate "Linux Rust API". A Rust program on Linux uses `std`, which calls glibc or
musl, which issues Linux syscalls; crates such as `libc`, `nix`, `mio` and `tokio` reach the same
syscalls or Linux-only interfaces (`epoll`, `io_uring`, `inotify`, `/proc`). So "Rust apps for
Linux" splits into two cases, handled by two different mechanisms:

| What the user has | How it runs on Toren | Status |
|---|---|---|
| **Source** that uses only `std` (and pure-Rust crates) | recompile for `x86_64-unknown-toren`; no code changes | blocked on the `std` port (after 0.5) and kernel items 1–4 below |
| **Source** that uses `libc`/`nix` POSIX calls (files, threads, time) | `libc` crate bindings for `target_os = "toren"` over mlibc's POSIX layer | later than the `std` port; needs mlibc port |
| **Source** that uses Linux-only APIs (`epoll`, `io_uring`, `/proc`, `inotify`, `cfg(target_os = "linux")`) | does not compile natively. Either port the crate's backend (for example a `mio` backend on `WaitSet`), or build it for Linux and use the row below | per crate |
| **An unmodified Linux binary** (any language, Rust included) | Linux personality (ADR-0017): Linux syscalls translated in-process, under the app's capabilities | 1.x goal; not started |

How the `std` port maps (first version):

| `std` module | Backed by | First version |
|---|---|---|
| `alloc`, `collections` | L2 allocator on `mem_map` | yes |
| `collections::HashMap` default hasher | entropy call (gap 1) | after gap 1 |
| `thread`, `sync` | `thread_create` + wait-on-address (gap 2) | after gap 2 |
| `time::Instant` / `SystemTime` | `clock_get` / full wall clock (gap 4) | `Instant` yes, `SystemTime` after gap 4 |
| `fs` | `toren-fs`, resolved against granted directories | yes, inside grants only; no permissions bits, symlinks or `chmod` |
| `io::stdin/stdout/stderr` | console service (`debug_write` until then) | stdout/stderr only |
| `env::args` | startup block | yes |
| `env::var` | none (no environment); returns `NotPresent` | by design |
| `process::exit` | `exit` | yes |
| `process::Command` | user-space process creation (gap 3) + supervisor | after gap 3, and only with grants the supervisor allows |
| `net` | network service | `Unsupported` until networking exists |
| `os::unix` | not provided: Toren is not a Unix target | no |

Honest limits:

- **Rust toolchain.** A new `target_os` needs a target in rustc. Out of tree (target JSON +
  `-Z build-std`) only works on nightly, which conflicts with ADR-0001 (stable Rust). Upstream it starts
  as tier 3 (no prebuilt `std`, still `build-std`), and only tier 2 gives app authors `rustup target
  add`. Redox took that road (`x86_64-unknown-redox` is tier 2) and it took years. Plan: tier 3 PR to
  rust-lang once the ABI has settled, nightly only for that target meanwhile, tier 2 as the goal. Decided
  (provisional, revisit later): everything else stays on stable; see ADR-0029 §6.
- **Unix family.** Declaring the target `target_family = "unix"` would make many crates compile, then
  fail at run time on calls that do not exist. The first version is **not** `unix`; we reconsider when
  mlibc covers enough of POSIX. Crates that only need `std` are unaffected.
- **Async runtimes.** `tokio`/`async-std` need a reactor backend (`mio`). Without one they do not build;
  a `mio` backend on `WaitSet` is the single most valuable port after `std`.
- **Sandboxing changes behaviour, not code.** An app that reads `$HOME/.config` or walks `/` sees only
  its grants (ADR-0027). That is intended; some apps will need a manifest entry or the powerbox.
- **Linux personality is not a shortcut for native apps.** It runs Linux binaries well enough to be
  useful, but they do not get the GUI toolkit, theme or settings natively; native Toren apps should use
  L3/`std`.

## Missing kernel support, in priority order

Ordered by what blocks ordinary apps and the `std` port first. Each item becomes a DOS ticket or ABI PR
when started.

1. **Entropy** (`random_fill`): **done** in ABI 0.25 (syscall 36, `libtoren::random_fill`; TFS-026).
   Returns whether a hardware source seeded it; jitter-only output is not for keys.
2. **Wait-on-address with multi-wait** (ADR-0017 req. 3): `Mutex`, `Condvar`, `Once`, `park`, thread
   join (kernel clears and wakes a thread-exit word). Blocks `std::sync` and `std::thread`.
3. **User-space process creation**: create a process from an ELF in a memory object with a startup
   block of chosen grants, returning a process handle with an exit notification, exit code and kill.
   Blocks a user-space supervisor (ADR-0027) and every "open with" flow; replaces kernel `run`/`pair`.
   **Done in ABI 0.26** (ADR-0030: `process_spawn` 37, `process_ctl` 38).
4. **Full wall-clock time**: date and time in UTC, with the RTC's time-zone question settled once
   (store UTC, as Linux recommends). Blocks `SystemTime`.
5. **Timer objects** that signal a notification (several deadlines per `WaitSet`). Needed for any GUI
   app with animations or timeouts beside input.
6. **Executable mappings** within W^X for native programs (Linux programs have them since ABI 0.56, ADR-0047): needed for loaders, `PT_TLS`-free
   dynamic code and JITs (browsers, emulators). Also: ELF loader `PT_TLS` support.
7. **Async IPC call** (reply delivered as a notification bit). Lets an event loop talk to several
   services without helper threads.
8. **Time without a system call** (ADR-0017 req. 4): performance only; the numbers exist (`wall_clock_get`, ABI 0.70), `clock_get` works meanwhile.
9. **Copy-on-write memory objects** (ADR-0017 req. 5), and a
   quota query.
10. **More than one IRQ vector per device** (drivers, not apps).

Service-side gaps that are not kernel work, in the same spirit: file service handles and directory
grants, settings service, powerbox, console service for stdout, clipboard.
