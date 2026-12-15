# Proposal: the application-facing GUI API (toolkit surface for Toren OS)

* **Status:** Proposal (design document, no implementation)
* **Builds on:** [ADR-0019](adr/0019-gui-in-user-mode.md), [ADR-0020](adr/0020-surface-contract-lifecycle-and-recovery.md), [ADR-0024](adr/0024-window-decorations.md), [ADR-0025](adr/0025-secure-attention-key-and-display-path.md), [ADR-0027](adr/0027-app-sandboxing-policy.md)
* **Existing code this maps onto:** `gui/proto/src/lib.rs` (control protocol v2/v3), `gui/proto/README.md`, `gui/src/lib.rs` (the `Surface` trait and event model), `gui/src/ui.rs` (first toolkit slice), `libtoren` (endpoints, notifications, capability transfer)

Everything below is a design proposal. None of it is built. Where this
proposal names a concrete item that exists, it is quoted; anything I could not
verify is marked **(unverified)**.

---

## 1. Goals and non-goals

### Goals

1. **One API for programs.** An application uses the toolkit and never talks
   to the compositor, IPC endpoints or memory objects directly for drawing.
   The toolkit "mirrors the contract in section 3, so that the Toren backend
   becomes a thin translation" (ADR-0019 §5).
2. **Backend-portable.** The core is `no_std` + `alloc`, platform-free, with
   three backends: headless, Linux window, Toren IPC (ADR-0019 §5). The API
   must be identical across backends, including the full buffer lifecycle
   (ADR-0020 §6).
3. **Honor the surface contract by construction.** Double-buffered state,
   atomic commit, damage in buffer coordinates, explicit sync, backpressure
   with `WOULD_BLOCK` that names the wake condition (ADR-0019 §3, ADR-0020 §3).
4. **Reuse what exists, and specify the protocol extensions we need.** The
   wire protocol already implements most of the frame loop. Two flows are not
   covered by protocol 2/v3 and need new wire formats: the close request
   (GUI-040, new opcodes 20/21, section 3) and the resize flow (GUI-041,
   `Configure` extended with a serial and window state; `Submit` carries the
   configure serial in its first reserved field). Everything else reuses
   existing opcodes unchanged.
5. **Security model preserved.** No focus without user action, no injected
   input, decorations and trust border owned by the compositor, powerbox for
   file access (ADR-0019 §3, ADR-0024, ADR-0027).
6. **Accessibility and i18n from the start** (ADR-0019 §5): semantic tree,
   message IDs, keyboard-usable.

### Non-goals

* **Not a widget zoo.** The first vertical slice is "one window with a few
  widgets, focus and keyboard navigation, semantic tree and the entire buffer
  lifecycle" (ADR-0020 §6). Layout engine breadth comes later.
* **No GPU API yet.** "The GPU path is added after the GPU investigation
  without changing the API for programs" (ADR-0019 §5). We design the seam,
  not the GPU backend.
* **No scene graph per program** (rejected alternative in ADR-0019; surfaces
  and subsurfaces only for now).
* **No title-bar drawing in the toolkit by default** (ADR-0024 §1); CSD is a
  negotiated opt-in.
* **No screen capture, clipboard reading, or input injection** in this API.
  Those are capability-gated services reached through separate interfaces
  (open question Q6 below).
* **No Wayland-bridge concerns**; the bridge translates protocol 2/3 later
  (ADR-0024 §6).

---

## 2. Core API surface

The API has four layers. Layers 1–2 exist in code today; layers 3–4 are the
proposal proper.

### 2.1 Layer 1: the backend seam (exists: `gui/src/lib.rs`)

The existing `Surface` trait is the abstraction the whole proposal hangs on:

```rust
/// Conceptual client interface. Backends own buffer allocation and event delivery.
pub trait Surface {
    fn acquire(&mut self) -> Result<Frame<'_>, Error>;
    fn commit(&mut self, id: FrameId, damage: Damage) -> Result<(), Error>;
    /// Return a client buffer without submitting it.
    fn cancel(&mut self, id: FrameId) -> Result<(), Error>;
}
```

with

```rust
pub enum Error {
    InvalidSize,
    InvalidFrame,
    OutOfMemory,
    WouldBlock(WakeOn),
    PeerDead,
}

pub enum WakeOn {
    SurfaceRelease,
    /// A client-budget notification, potentially caused by another surface.
    ClientBudget,
}
```

This maps 1:1 onto the ADR-0020 §3 requirement that "`WOULD_BLOCK` always
specifies what wakes the client", and `PeerDead` onto ADR-0020 §2
("The client receives `PEER_DEAD`"). **Proposal: keep this trait unchanged.**

### 2.2 Layer 2: events (exists: `gui/src/lib.rs`, `gui/src/ui.rs`)

The event enum already carries the frame lifecycle:

```rust
pub enum Event {
    Connected,            // replacement surface after peer loss
    DrawNext,
    Hidden,
    Presented { id: FrameId, monotonic_ns: u64 },
    Discarded(FrameId),
    Released(FrameId),
    ClientBudgetAvailable,
    PeerDead,
}
```

and the demo shows the intended discipline: events tagged with connection
generation ("Tag events at their source endpoint"), draw only on damage or
`DrawNext`, idle stays idle ("A program that does not want to draw ... shall
use 0% CPU", ADR-0019 §3). `Demo::surface_event` and `Demo::draw_scheduled`
are the reference scheduler and should be extracted into the toolkit core, not
left in the demo (see Q1).

**Proposal:** layer 3 adds a richer input event enum plus three lifecycle
events the current enum does not carry (review GUI-040, GUI-041, GUI-045):

* `Event::Configure { size, state }` — the compositor decided new geometry.
  The existing `Configure` wire message (op 3) is only reachable today as a
  one-shot at connect; the toolkit turns it into an event so an app can react
  to resizes, maximize/restore and state changes (section 2.3).
* `Event::CloseRequested { serial }` — the user (or the system) asked to
  close the window. The app may refuse or delay (e.g. unsaved-changes
  dialog) and then answers with the same serial (section 2.3). Closing is
  a request, not a command: the compositor owns the window, but silently
  dropping unsaved work is not acceptable.
* `Event::SurfaceClosed` — **generic** teardown notification, sent for *any*
  reason the surface goes away: accepted close, compositor force-close after
  the user confirmed the "not responding" prompt, surface destruction by the
  app, or peer loss. It exists so an app with an open close dialog (or any
  per-surface UI state) can clean up when the surface is gone, without a
  close-specific error path (GUI-045 orphaned-dialog case).

### 2.3 Layer 3: application API (the proposal)

A program gets one `Connection` (from whoever started it — "Programs create
surfaces via a connection they received from whoever started them; there is no
global namespace to look up the compositor in", ADR-0019 §3) and one or more
`Window`s (each backed by a `Surface`).

```text
Connection                    -- endpoint + generation tracking + reconnect
  .open_window(config)  -> Window
  .wait(events)         -- one wait call for input, release, budget, timer
                               (G3: "One wait call for everything")
  .shutdown()

Window
  .config()          -> WindowConfig        -- last known size/state
  .set_title(title)                        -- bounded, pre-localized string
                                               (not a message ID, see below)
  .answer_close(serial, decision)          -- reply to Event::CloseRequested
  .request_activation(token)               -- one-time token per user action
                                               (xdg-activation analogue)
  .request_csd(mode)                       -- opt-in per ADR-0024 §5
  .semantic_tree() -> SemanticTree         -- role/name/state per widget

Surface (layer 1)  -- reachable from Window for custom drawing
```

Design decisions:

* **Widgets: yes, but a small retained-mode core only.** Buttons, labels,
  text fields, lists — each a `Widget` implementing `render(&mut Frame)`,
  `handle_input(Event)`, and `semantic_node()`. No CSS, no scriptable
  properties. Rationale: ADR-0019 §5 puts "layout, widgets, text and
  rendering in the program's own buffer" in the toolkit, and ADR-0020 §6
  demands the lifecycle slice before breadth.
* **Theme by role, never color values** (ADR-0019 §5, ADR-0016 palette).
  The existing `Theme` struct in `gui/src/ui.rs` uses `background`, `normal`,
  `bright`, `dim`, green/cyan/yellow/red — keep the role names, load values
  from the theme later.
* **Text by message ID** (ADR-0006): the existing `Message`/`Locale` enum in
  `gui/src/ui.rs` is the pattern; the toolkit grows one message table, no
  hardcoded strings. **Exception: the window title.** The compositor draws it
  (ADR-0024 §1) but cannot resolve the app's message IDs — message tables live
  in each program's own address space, and message IDs are per-app numbers
  with no cross-process registry. `set_title` therefore takes a **bounded,
  already-localized string**: at most 128 bytes of UTF-8. The **toolkit
  truncates** at a character boundary; the compositor independently **rejects**
  anything over 128 bytes (`Rejected(Malformed)`), so a client that bypasses
  the toolkit cannot smuggle a longer title. The **compositor sanitizes** by
  Unicode property, not by a hand-maintained list: it drops code points with
  general category **Cc** (control), the **Bidi_Control** property (LRO, RLO,
  LRE, RLE, PDF, LRI, RLI, FSI, PDI), and separator characters **Zl** (line
  separator) and **Zp** (paragraph separator). It does **not** drop all **Cf**
  (format) characters: ZWJ and ZWNJ are required for emoji sequences and for
  Arabic and Indic scripts, so dropping Cf would break i18n. A script
  allowlist is rejected for the same reason. Spoofing of trust-zone labels is
  prevented by the compositor's own styling and layout of the title (a client
  string is always rendered as title text in the trusted title bar, never as
  a zone icon, border or marker), not by character filtering (review GUI-042,
  GUI-046).
* **Close flow (GUI-040, GUI-044, GUI-047).** The user closes the window
  (title-bar control, shortcut, task list). The compositor sends
  `CloseRequested { serial }`; the app answers `answer_close(serial,
  decision)` after any UI it needs, with
  `CloseDecision::{Close, KeepOpen, Pending}`.
  * `Close` — the toolkit destroys the surface; normal teardown, buffers
    released per ADR-0020 §2.
  * `KeepOpen` — the user changed their mind (or the app decided the window
    must stay); the compositor stops its not-responding handling for this
    serial and the window lives on.
  * `Pending` — the app is still showing its own dialog (unsaved changes);
    this stops the timer **once**, not forever. The app must send `Close` or
    `KeepOpen` later with the same serial.
  * **Second user close on a Pending window (GUI-047):** if the user closes
    the window again while a `Pending` answer is outstanding, the compositor
    goes **straight to its "not responding — close anyway / wait" prompt**,
    without sending another `CloseRequested` and without waiting for another
    app answer. A hung app that parked on `Pending` therefore cannot hold a
    closed window open indefinitely.
  * **Force-close (GUI-044):** the surface is destroyed only after the user
    confirms the compositor-drawn prompt. The client is marked "not
    responding" — the same state ADR-0020 §2 defines for a hanging commit —
    and receives `Event::SurfaceClosed`. A hanging app must not be able to
    hold a closed window open forever, but user work must not be dropped
    without the user's confirmation either. The wire format is new: opcodes
    20 and 21 (section 3).
  * A `CloseAnswer` whose serial the compositor does not know (the window
    was already force-closed or replaced) is **ignored**, not rejected: the
    app answered a request that raced with a state change, which is a race,
    not a protocol violation (GUI-045). The app learns the surface is gone
    from the generic `Event::SurfaceClosed`, not from an error reply.
* **Resize flow (GUI-041).** On `Event::Configure { size, state }` the app
  reallocates, because "a shared buffer object **cannot be shrunk** while the
  compositor has it mapped" (ADR-0019 §3) — and cannot be grown either, for
  the same reason. A buffer's size in bytes is `stride × height` (each row is
  `stride` bytes including any padding; only the first `width × 4` bytes of
  each row are pixel data). The flow:
  1. The app allocates a **new** memory object of `stride × height` bytes for
     the new size and registers it with `RegisterBuffer` (subject to the
     client budget; if the budget is full it waits on `ClientBudgetAvailable`).
  2. It draws one frame at the new size and `Submit`s it with the new buffer
     id and the **configure serial in `Submit`'s first reserved u64** — the
     field directly after `buffer`, which today's codec names
     `memory_object_attachment` in `gui/proto/src/lib.rs` and documents as
     "reserved u64" in `gui/proto/README.md`, and which v3 requires to be
     zero. In the next protocol version that field becomes `configure_serial`:
     0 for a normal commit, otherwise the serial from the latest `Configure`
     this frame acks. The ack is explicit, never inferred from the buffer's
     byte size, since different sizes can share a byte count and inference
     would be ambiguous (GUI-045).
  3. Meanwhile the compositor **keeps showing the last frame** of the old
     buffer, clipped or scaled to the new geometry — it never shows a
     half-resized window and never reads a buffer at the wrong size. The old
     buffer is not special: it gets its normal `Released` (or stays
     registered for reuse at the old size, the app's choice; `cancel` returns
     it without submitting).
  4. If no configure-acking `Submit` arrives within a timeout, the compositor
     re-sends the `Configure` (same serial). The serial makes re-sends
     idempotent and lets a stale commit from the previous geometry be
     recognized and ignored. **The resize timeout never marks the client "not
     responding"** — that state is reserved for the close flow (GUI-044) and
     for hanging commits (ADR-0020 §2); a slow app is simply re-pinged.
  5. A configure that changes **only the state, not the size** (e.g.
     maximize without new pixel dimensions) is acked by a **zero-damage
     `Submit`** of the existing buffer with the configure serial set. This
     requires the protocol version bump to allow zero damage: today's codec
     rejects it, since `Damage::valid` requires `self.width != 0 &&
     self.height != 0` and the `Submit` encode guard is `if frame != 0 &&
     buffer != 0 && damage.valid()` (`gui/proto/src/lib.rs`). Zero damage
     means "no pixels changed"; the compositor applies the state change and
     the ack, and reads nothing from the buffer.
  Wire format: opcode 3 `Configure` extended in the next protocol version
  with `serial u64` and `state u32` (normal / maximized / fullscreen /
  tiled). Clients and compositors must use the same protocol version, so
  this is a version bump, not a mid-session change.
* **Input events** delivered to widgets, in surface coordinates:
  `Key { key, modifiers }`, `PointerDown/Up/Motion { x, y, button }`,
  `FocusGained/FocusLost`, `ScaleChanged`. The current protocol only carries
  four keys (Tab/ShiftTab/Enter/Space, `gui/proto/src/lib.rs`), which is
  enough for the slice; the fuller enum is a protocol extension (Q2).
* **Error discipline:** "No panics on input. Invalid size, unknown events and
  out of memory return errors (`Result`)" (ADR-0019 §6). Every fallible API
  returns `Result`; `Error` grows at most one variant per protocol
  `Rejection` reason.
* **`#![forbid(unsafe_code)]`** in the core (ADR-0019 §6), already the case
  in `gui/src/lib.rs`.

### 2.4 Layer 4: services (thin, capability-gated)

Not part of the drawing path. Each is a separate endpoint capability the
sandbox grants (ADR-0027):

* **Powerbox**: `pick_file() -> Option<FileCap>` — a request that opens a
  trusted system surface; the reply is a capability for the chosen item only
  (ADR-0027 decision 2).
* **Clipboard / drag-and-drop**: one-time capabilities delivered on user
  action (ADR-0019 §3). API shape is out of scope here (Q6).
* **Global shortcuts**: "registered with the compositor and deliver an event,
  never the keystrokes" (ADR-0019 §3) — an event on the connection, not a
  grab.

---

## 3. Mapping onto the existing protocol and capabilities

Control protocol 2/v3 (`gui/proto/src/lib.rs`, `gui/proto/README.md`) already
carries the whole frame loop. Mapping:

| Toolkit concept | Protocol message (quoted from `gui/proto/README.md`) |
| --- | --- |
| Connect + generation | `1 Connect` / `2 Connected`; "The first eight payload bytes carry the connection generation." |
| Configure (size, state) | `3 Configure` — "width and height as u32"; **extended** in the next protocol version with `serial u64` and `state u32` (GUI-041, section 2.3) → `Event::Configure` |
| Pacing | `4 DrawNext`, `5 Hidden` → `Event::DrawNext`, `Event::Hidden` |
| Buffer registration | `16 RegisterBuffer` — "buffer u64 and one memory-object capability in IPC slot zero"; "The receiver validates that the memory-object capability has only READ and MAP." |
| Commit with damage | `6 Submit` — "frame u64, buffer u64, reserved u64, damage x/y/width/height as four u32, reserved u64" → `Surface::commit`; the **first** reserved u64 (directly after `buffer`, today decoded as `memory_object_attachment` and required to be zero in v3) becomes `configure_serial`: 0 for a normal commit, otherwise the serial from the latest `Configure` this frame acks (GUI-045). Zero damage is allowed only for state-only acks (section 2.3 step 5), which today's codec rejects and the version bump must permit. |
| Frame outcomes | `7 Presented` / `8 Discarded` / `9 Released` → `Event::Presented/Discarded/Released`, exactly the ADR-0020 §2 table |
| Budget backpressure | `13 ClientBudgetAvailable` + `Rejected(BufferBudget)` → `Error::WouldBlock(WakeOn::ClientBudget)` |
| Inputs | `10 Input` (Tab/ShiftTab/Enter/Space today) |
| Outputs/displays | `18 GetOutput` / `19 Output` (v3) |
| **Close request (new, GUI-040)** | **`20 CloseRequested`** (compositor to client), 16-byte payload like every other message: `serial u64`, reserved u64 (zero). **`21 CloseAnswer`** (client to compositor), 16-byte payload: `serial u64`, `decision u32` (0 = Close, 1 = KeepOpen, 2 = Pending), reserved u32 (zero). `decision > 2` is rejected (`Rejected(Malformed)`). An answer with an unknown serial is ignored, not rejected (GUI-045); the app learns via `Event::SurfaceClosed`. |
| Peer loss / reconnect | "Peer loss comes from the kernel IPC status. Reconnection is a local transition after the supervisor supplies a replacement endpoint." (README) — maps to `Event::PeerDead` then `Event::Connected` with a higher generation, as `Demo::surface_event` already models |
| Reconnect channel | The `gui-reconnect` endpoint: "returns a fresh GUI capability on recovery" (README) |

Opcodes 11 and 12 are reserved and rejected in both directions today
(`gui/proto/README.md`); the close opcodes therefore start at 20 to leave the
reserved pair untouched.

Capability mapping (ADR-0019 §3, ADR-0027):

* The connection capability is **inherited**, not looked up. The launcher/`pair`
  startup endpoint supplies it ("The existing shell launcher supplies one
  dedicated endpoint").
* Surfaces are capability-bearing endpoints created over that connection;
  "A surface is a capability: a handle to an endpoint at the compositor with a
  badge" (ADR-0019 §3). The current protocol has one session per connection;
  multi-surface per connection is a protocol extension (Q3).
* The compositor needs "Display capability, input capability. No files, no
  network" (ADR-0019 §2) — nothing the toolkit API adds to it.
* Budget: "The program's own memory budget (ADR-0019 G8) covers the pixels.
  The compositor's budget covers what the compositor itself must hold"
  (ADR-0020 §3). The API surfaces both as errors, never as hangs.

What the toolkit must **not** hide: the API is a translation, so a program
that bypasses it (raw protocol) still gets the same guarantees from the
compositor. Nothing security-relevant may live in the toolkit — it is part of
every program's untrusted address space.

---

## 4. What the kernel must NOT be asked to do

Per ADR-0019 §1 ("No GUI in the kernel") and §4, the toolkit API must never
require:

1. **Any graphics, compositing, text or widget code in the kernel.** The
   kernel "draws there only on panic" (ADR-0019 §1).
2. **New graphics-specific syscalls.** All graphics needs are already general
   mechanisms G1–G8 (shared memory with read-only mapping, IPC with capability
   transfer and notifications, one wait call, display as capability, user-mode
   input, monotonic time, priority inheritance, budgets — ADR-0019 §4). If
   the API needs a kernel feature not covered by G1–G8, that is a signal the
   API is wrong, not that the kernel should grow a GUI syscall.
3. **Input grabbing, focus setting, or input injection as kernel services.**
   Focus and grabs are compositor decisions; injection requires a user-granted
   capability (ADR-0019 §3), which is a user-space service, not a syscall.
4. **The kernel arbitrating screen capture or clipboard.** Those are
   capability grants enforced in user space (compositor), ADR-0019 §3 /
   ADR-0027 decision 7.
5. **The kernel owning recovery.** "the owner is the supervisor together with
   the display driver, not the kernel" (ADR-0020 §4).
6. **The SAK in the kernel API.** Detected "at raw key level ... before
   keyboard layout, remapping, shortcuts or focus are evaluated" (ADR-0025
   §1); the toolkit must have no way to intercept, remap or observe it.

The only kernel-adjacent touchpoint the toolkit uses is `libtoren`
(endpoints, notifications, capability transfer, memory-object sharing) — all
general mechanisms, all already existing or required by ADR-0023.

---

## 5. Open questions and trade-offs

**Q1 — Extract `Demo` or write fresh?** `gui/src/ui.rs` `Demo` is documented
as "One window with two buttons" yet contains the scheduler, generation
handling and lifecycle bookkeeping the toolkit needs.
*Chosen:* extract scheduler logic (`surface_event`, `draw_scheduled`) into the
core; keep `Demo`'s paint code as the first widget example.
*Rejected:* writing fresh and risking divergence from the tested lifecycle
logic. *Risk:* the extraction touches tested code; the tests in
`gui/README.md` ("The tests cover the same UI with keyboard input, pixel
comparison, invalid sizes and damage, unready buffers, delayed release,
discarded frames, hiding and reconnecting") must stay green and unchanged.

**Q2 — How far to design the input enum now?** The wire protocol today
carries only Tab/ShiftTab/Enter/Space (`Key` in `gui/proto/src/lib.rs`).
Full keyboard/pointer input is a protocol version bump.
*Chosen:* design the full event enum in the toolkit now (it costs nothing),
freeze the wire format for it until the input capability work lands (G5).
*Rejected:* inventing opcodes now — ADR-0019 §7 says the protocol "is written
in the IDL when IPC exists", and opcode changes need protocol/version review.

**Q3 — One surface per connection, or many?** The current session is
1 connection : 1 surface ("The headless surface models one client and one
surface"). Multi-window apps want many.
*Chosen:* API is multi-window from day one; protocol extension deferred.
*Rejected:* single-window-only API — every real app would need a helper
process. *Trade-off:* the first Toren backend will need a multiplexing
extension (new opcodes or sub-IDs on `Submit`), which I could not verify is
already planned.

**Q4 — Retained widgets vs immediate mode.** Retained-mode widgets match the
semantic-tree requirement (each widget has role/name/state, ADR-0019 §5) and
deterministic golden-image tests. Immediate mode (egui-style) would be less
code but makes the semantic tree and keyboard focus harder to specify.
*Chosen:* retained, small. *Rejected:* immediate mode — deferred, not
forever; an immediate-mode layer could sit on the same `Surface` seam later.

**Q5 — Who owns reconnect?** The toolkit could auto-reconnect on `PeerDead`,
or expose it as an event and let the app decide.
*Chosen:* toolkit handles re-registration of buffers automatically (it owns
the buffers), and exposes `Event::Connected` so the app can reset app state.
Basis: "programs that support it reconnect and redraw" (ADR-0019 §3) and the
`gui-reconnect` endpoint contract (README). *Trade-off:* apps with
transactional state (undo stacks, unsaved edits) must treat `Connected` as
"state may be stale" — documented, not solved.

**Q6 — Services (powerbox, clipboard, capture) API shape.** These need their
own protocol surfaces and ADR-0027's prompt design ("prompt fatigue" is
explicitly open there). *Chosen:* out of scope for this document; only the
seams (separate endpoints, capability replies) are fixed.

**Q7 — Naming.** ADR-0019 §5: "The name is decided in the first PR." This
document deliberately says "toolkit"; crate naming is John's call.

**Q8 — Semantic tree path to assistive technology (GUI-043).** The toolkit
builds a semantic tree per window (role, name, state; ADR-0019 §5 requires
"each widget has a semantic tree (role, name, state) that an assistive
service can read via capability"), but this proposal does not specify *how*
an assistive service (screen reader) reaches it: which endpoint carries the
tree, how the grant is expressed in the manifest (ADR-0027 decision 1), how
the tree stays live across resizes and reconnects, and whether the service
pulls (query) or the app pushes (notifications on change). ADR-0019 already
lists this as an open question ("Protocol for assistive technologies
(semantic trees between program and assistive service)"); this document
inherits it unresolved rather than inventing a wire format here.

### Could not verify

* `gui/src/compositor.rs` and `gui/src/headless.rs` exist but I did not read
  them; claims about backend behavior rest on `gui/README.md` and
  `gui/proto/README.md`.
* `libtoren`'s exact API (`Endpoint`, `Notification`, `Handle`,
  `push_cap`) I saw only in code search fragments
  (`user/gui-control-client`, `user/ipc-demo-client`), not the full source.
* `docs/IPC.md` and `docs/GUI.md` I did not read; section references to them
  in the ADRs are quoted as the ADRs state them.
* ADR-0023 (capabilities implementation) and ADR-0017 (memory objects, wait
  objects) not read in full; G1/G3 requirements quoted from ADR-0019 §4.
* I cannot compile or run anything; all "existing" claims are about code
  text.
  
