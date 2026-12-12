# ADR-0019: Graphical user interface entirely in user mode: compositor, surface contract and toolkit

* **Status:** Decided. Supplemented by [ADR-0020](0020-surface-contract-lifecycle-and-recovery.md), which shall be read together with this one, and by [ADR-0024](0024-window-decorations.md) (window decorations), and by [ADR-0025](0025-secure-attention-key-and-display-path.md) (secure attention key, framebuffer, input path)
* **Type:** Architecture
* **Date:** 2026-12-09

## Context

Graphical user interface lies in 0.12 in the roadmap, and [GUI.md](../GUI.md) describes the design direction for
the desktop but deliberately leaves open where the boundaries go (section 9: compositor, rendering,
window protocol and process boundaries). The system's owner wants an external AI (e.g. GPT) to be able to help
write the GUI code. That works only if the boundaries are locked **before** anyone writes a line, otherwise
something is built that must be redone when IPC, capabilities and shared memory exist for real.

Two things shall be decided: whether any of the GUI shall reside in the kernel, and which contract applies between
programs and the process that owns the screen.

The situation today (December 2026, checked against the sources):

* **Wayland** is a protocol, not a server: each compositor implements it itself. A surface
(`wl\_surface`) has double-buffered state (buffer, damaged regions etc.) that is applied atomically at
`commit`. The buffer is owned by the program, and the compositor notifies when it is no longer used
(`wl\_buffer.release`). Explicit synchronization (`linux-drm-syncobj-v1`, in *staging*) replaces the
implicit one: the program specifies when the GPU is done with the buffer (acquire) and the compositor when it
no longer needs it (release). Screen capture has been standardized as `ext-image-copy-capture-v1`
(also staging), but the protocol has no access control of its own; who may use it is decided by each
compositor.
* **Fuchsia Flatland** (Scenic) is a 2D interface with rectangular layers. The program collects changes
and commits them atomically with `Present()`, with wait events that must be signaled before
the content is shown. The compositor sends `OnNextFrameBegin` (time to draw next frame) and
`OnFramePresented` (with timing feedback). Images are allocated via `Allocator` and transferred without
copying. Each session runs on its own dispatcher so that one client does not affect others' submissions,
and layers can go directly to the display's hardware planes or be rendered with Vulkan.
* **Redox Orbital** is display server, window manager and compositor in a single process. Programs
use the library `orbclient`. Rendering is done with CPU (firmware framebuffer via `vesad`, LLVMpipe,
VirtIO 2D in virtual machines); GPU acceleration is missing. Orbital still got a GTK3 interface and
fractional scaling during 2026, and SDL, winit, softbuffer, Slint, Iced and egui work. The lesson: a
simple CPU path goes a long way, and what determines usefulness is which existing libraries can be ported.
* **Experiences from older systems:** in X11 every client can read all input and all pixels.
Windows NT 4.0 moved window and graphics management (win32k) into the kernel for performance reasons, and that
part has since been one of Windows' most exploited attack surfaces.

## Decision

### 1\. No GUI in the kernel

All graphics, window management, text rendering and input interpretation reside in user mode. The kernel
provides only the general mechanisms listed under "Requirements on the kernel" below, and none of them is
specific to graphics.

The kernel's framebuffer console remains for early boot and panic. Once the screen has been handed over to
user mode, the kernel draws there only on panic, when the system is halting anyway.

### 2\. Components

```
 program (the toolkit)      desktop/panel (programs)    system dialogs
         │                          │                          │
         └──── surfaces + buffers (shared memory), via IPC ────┘
                                    │
                              compositor  ◄── input (driver, shared queue)
                                    │
                     display driver (framebuffer, later GPU)
                                    │
                                 hardware
```

|Component|Responsibility|Capabilities it needs|
|-|-|-|
|**Display driver**|Sets display mode, displays finished frames, signals vblank|Framebuffer/MMIO, later GPU and DMA via IOMMU|
|**Compositor** (one process)|Owns the screen and all input. Receives surfaces from programs, composites the image, delivers input to the focused surface, draws trusted system surfaces|Display capability, input capability. No files, no network|
|**Toolkit** (library)|Linked into each program. Layout, widgets, text and rendering in the program's own buffer|None of its own; the program's|
|**Desktop, panel, start menu, widgets** (GUI.md section 2)|Regular programs|Only what they have explicitly been granted, e.g. a window list|

The window management *policy* (placement, workspaces, viewports in GUI.md section 5) resides in the compositor
from the beginning, as in Orbital and Wayland compositors, but is governed by declarative configuration (GUI.md
section 7), not by code loaded into the compositor. A separate window manager process alongside
the compositor (the X11 model) is not chosen now.

### 3\. The contract between program and compositor

The contract is locked here at **conceptual level**. The binary form is written in the IDL chosen for IPC
([IPC.md](../IPC.md), open question) when IPC exists. Everything below is design requirements, none of it is built.

**Surfaces and roles**

* A **surface** is a capability: a handle to an endpoint at the compositor with a badge
([CAPABILITIES.md](../CAPABILITIES.md)). Programs create surfaces via a connection they received from whoever
started them; there is no global namespace to look up the compositor in.
* A surface gets a **role** once: window, popup or subsurface (part of another surface, e.g. a video).
The role cannot be changed.
* The compositor decides size, position and stacking. The program can suggest, never force, and cannot
place itself above another app or above trusted system surfaces.

**Buffers and handover (zero-copy)**

* A buffer is a **memory object** (ADR-0017 requirement 5) that the program allocates out of **its own
memory budget** and shares with the compositor **read-only**. The compositor never writes into
the program's buffer, and the program never sees any of the compositor's memory.
* The buffer is described by size, row length (stride) and pixel format in the message, not in the buffer.
The compositor checks that the description fits within the memory object before it is used. First format
is 32 bits per pixel, sRGB with premultiplied alpha; more formats are negotiated later.
* A shared buffer object **cannot be shrunk** while the compositor has it mapped. The compositor must never
suffer page faults because the program changed its memory (the known `wl\_shm` problem, where a program
shrinking its file can make the compositor crash).
* The program never writes into a buffer after handing it over, until the compositor has released it.
**A program that violates that only gets broken frames in its own window.** The compositor treats
pixels as untrusted bytes, never interprets them and must never crash or hang from them.

**State, commit and synchronization**

* The surface's state (buffer, damaged regions, scale, subsurface placement) is double-buffered and takes
effect **atomically at commit**, as in Wayland and Flatland. Subsurfaces can be committed together with
their parent, so that a frame is never displayed half-finished.
* **Damaged regions** (damage) are specified in buffer coordinates, so that the compositor only needs to read and
redraw what changed.
* **Explicit synchronization from the start.** Each commit can carry an acquire point (the program or
GPU is done with the buffer) and receives a release point (the compositor is done with it). The points are
wait objects according to ADR-0017 requirements 3 and 7, so that a program can wait on release, input and its
other events in one and the same call. No implicit synchronization is built, since it is hard to
remove when GPUs enter (the Linux world is moving toward explicit synchronization).
* **Backpressure:** each surface has a fixed ceiling for unprocessed commits (proposal: 2). Above the ceiling
the program gets `WOULD\_BLOCK`. The compositor never buffers unboundedly (IPC.md).

**Frame pacing**

* The compositor sends **"draw next frame"** to visible surfaces and **"presented"** with monotonic timestamp
(same time as the time page, ADR-0017 requirement 4) and whether frames were dropped. A program does not draw out of sync, and
a surface that is not visible receives no signals, so that hidden programs do not draw power.
* A program that does not want to draw (e.g. an idle editor) shall use 0% CPU.

**Input**

* The compositor is **the only one** that receives raw input. It delivers events to the focused surface,
in the surface's coordinates, and to nobody else.
* A program **cannot take focus itself**. It can request activation with a one-time token it received in
connection with a user action (like Wayland's `xdg-activation`), and the compositor decides.
* Locking or confining the pointer (games, remote desktop) requires a visible action from the user and
is visible while active. The escape path out of a lock is owned by the compositor and cannot be disabled.
* **No input can be injected** into another program. Automation and assistive technologies (screen readers,
remote control) require an own capability that the user grants and that is visible while used.
* Global shortcuts are registered with the compositor and deliver an event, never the keystrokes
(GUI.md section 8).

**Pixels, clipboard and drag-and-drop**

* **No program can read another program's pixels.** Screenshot, screen recording and screen sharing
require an explicit capability that the user grants in the compositor's own dialog, applies to a chosen source
(one window or one screen), is visible while used and can be revoked. The user's own screenshot
(e.g. PrtScn) is taken by the compositor, and the user chooses where it is saved.
* Clipboard and drag-and-drop are mediated by the compositor as a **one-time capability** to the recipient,
only on a user action (paste, drop). No free reading in the background.
* Titles and icons for window lists are handed out only to programs that have a capability for it.

**Trusted system surfaces**

* Passwords, capability requests (powerbox) and recovery dialogs are drawn by the compositor or
a trusted system process, in a layer that regular programs cannot cover. The compositor reserves a
visible marker for them that regular programs cannot draw, so that a fake dialog can be recognized
(GUI.md section 7).

**Faults and recovery**

* A program that dies: the compositor removes its surfaces and releases its buffers. Nothing else is affected.
* The compositor dying: programs receive `PEER\_DEAD` (IPC.md), a supervisor restarts it, and programs that
support it reconnect and redraw. A crash in the compositor must never lock up the system, and the user
shall always have a way back (e.g. a text console).
* The compositor's message parser is security-critical and shall be fuzzed (TESTING.md).

**Scaling and displays**

* The compositor communicates preferred scale per surface (including fractional, e.g. 1.25), and the program draws at
the right resolution instead of the compositor scaling. Multiple displays with different scale are handled by
the compositor (GUI.md section 5).

### 4\. Requirements on the kernel (not built now, must not be made impossible)

None of this is graphics-specific, and most of it already exists as requirements in other documents. The table states
what the GUI presupposes, so that 0.5 and 0.6 are not built in a way that closes the door. The roadmap is not changed
by this ADR.

|#|Requirement|Meaning|Already exists in|When (according to the roadmap)|
|-|-|-|-|-|
|G1|**Shared memory objects with permission per mapping**|Same object mapped read-write at the program and read-only at the compositor. Size locked while shared (no page faults at the recipient). Counted against the owner's budget|ADR-0017 requirement 5, RT7 in ADR-0018|0.6|
|G2|**IPC with capability transfer and notifications**|Call/reply for small requests, notification for "draw next frame" and release|IPC.md, CAPABILITIES.md|0.5|
|G3|**One wait call for everything**|A program waits on input, release, timer and IPC simultaneously|ADR-0017 requirements 3 and 7|0.5|
|G4|**The display as capability**|Framebuffer and later GPU device as capability that only the display driver and compositor receive. The kernel's console releases the display at handover|ROADMAP 0.6 (user-mode drivers), HARDWARE\_PORTABILITY.md|0.6|
|G5|**Input in user mode**|Keyboard and mouse from drivers to a single recipient via shared queue. Today's PS/2 rings in the kernel move out with the drivers|ROADMAP 0.5–0.6|0.5–0.6|
|G6|**Time and frame pacing**|Monotonic time without syscalls, high-resolution one-shot timers. Vblank is a notification from the display driver, not from the kernel|ADR-0017 requirement 4, RT4|0.5–0.6|
|G7|**Predictable latency**|The compositor and input path can get high priority via the capabilities that ADR-0018 introduces, with priority inheritance on IPC. The GUI shall work without real-time class, and audio's real-time threads shall not be disturbed by the compositor|ADR-0018 RT1, RT2|0.5|
|G8|**Budget**|Graphics memory is counted against the program that allocates it, not against the compositor, so that a program cannot exhaust the compositor's memory by creating surfaces. The compositor has a ceiling for number of surfaces per client|CAPABILITIES.md (budget per process)|0.5|

**The GPU strategy is not decided here.** It is investigated separately before 0.12 (ADR-0017). The contract above is written
so that it works both with buffers drawn by the CPU and with GPU buffers, which is the reason
why synchronization is explicit from the start.

### 5\. The toolkit

* **Own crate**, developed and tested on Linux before being connected into the system, in the same way as DFS
(ADR-0010). The name is decided in the first PR.
* **The core of the library is `no\_std` + `alloc`** and has no platform code. The platform is reached via an
abstract interface (a trait for surfaces): get a buffer to draw into, hand it over with damaged regions,
receive events and "draw next frame". The interface mirrors the contract in section 3, so that
the Toren backend becomes a thin translation.
* **Three backends:** headless (for tests, draws in memory), Linux window (for development) and Toren
(when IPC and shared memory exist). Only backends may use `std`.
* **CPU rendering first.** It works in QEMU without GPU and goes, as Orbital shows, a long way. The GPU path
is added after the GPU investigation without changing the API for programs.
* **Theme:** ADR-0016's palette is the default theme, and widgets reference roles (background, normal,
bright, dim, green, cyan, yellow, red), never color values. Theme, layout and behavior are kept separate
(GUI.md section 3).
* **Text:** no hardcoded text. Everything the user sees comes via message ID (ADR-0006, DESIGN.md
i18n). The toolkit's own texts (e.g. "Cancel") have English and Swedish from the start.
* **Accessibility from start:** each widget has a semantic tree (role, name, state) that an
assistive service can read via capability, and everything shall be usable with the keyboard. Adding
that afterwards is expensive.
* **Determinism:** same input and same size produce exact same pixels, so that image comparisons in
tests (golden images) work.

### 6\. Rules for external contributors and AI (e.g. GPT)

Applies to all GUI work. Whoever submits the code is responsible for it, regardless of who or what wrote it
(CONTRIBUTING.md).

1. **Read first:** this ADR, [GUI.md](../GUI.md), [CONTRIBUTING.md](../../CONTRIBUTING.md) and
ADR-0016. The contract in section 3 is changed only through a new ADR.
2. **No code against invented APIs.** Toren's IPC and syscalls for graphics do not exist yet. Code
is written against the trait interface in the toolkit, not against guessed syscalls.
3. **`no\_std` + `alloc`** in the toolkit's core. `std` only in backends.
4. **`unsafe` is forbidden** in the toolkit's core (`#!\[forbid(unsafe\_code)]`). In backends only where
required, with a `// SAFETY:` comment per block and listed in `docs/UNSAFE.md` when that list exists.
`unsafe` for performance (e.g. SIMD) requires a measurement showing the gain and an own review.
5. **No panics on input.** Invalid size, unknown events and out of memory return errors (`Result`),
never panic or crash.
6. **Licenses:** no GPL, LGPL or AGPL code, neither copied nor as dependency. MPL only as
inspiration. MIT, Apache-2.0, BSD, zlib and ISC are permitted **after the license has been verified for the
component, file and version used**, with notice in THIRD\_PARTY\_NOTICES.md (same policy as
ADR-0017). Fonts under SIL OFL may be included as separate data files after the same check.
7. **New dependencies are justified** (CONTRIBUTING.md rule 5). Fewer is better: the toolkit is linked into
every program.
8. **Tests are required:** unit tests per widget, image comparison in the headless backend, fuzzing of
event sequences and layout input. Tests are never weakened to get green CI.
9. **No hardcoded colors or texts** (section 5).
10. **Resources:** no busy-loop, no redraw without damage or "draw next frame", memory usage
is measured. An idle program uses 0% CPU.
11. **Small PRs**, documentation in the same commit as the code and a fragment in `changelog.d/`.
Comments and documentation in Swedish, identifiers in English.
12. **Audit findings** for the GUI code (toolkit, compositor, display driver) are numbered **GUI-NNN**
and reported per ID, like DOS-NNN and DFS-NNN.

### 7\. Order

The roadmap is not changed. Within it, the following applies:

1. This ADR (before all GUI code).
2. The toolkit can be built now, in parallel and standalone on Linux, like DFS.
3. The protocol between program and compositor is written in IDL when IPC exists (0.5).
4. Compositor and display driver on the framebuffer in QEMU when shared memory and drivers in
user mode exist (0.6 and onward).
5. Basic GUI according to the roadmap (0.12), after the GPU investigation.

## Alternatives considered

* **Graphics or window management in the kernel** (like win32k in Windows NT): faster on 1990s
hardware, but an enormous attack surface in ring 0. Violates ADR-0003. Zero-copy via shared memory gives
most of the performance without the risk.
* **The X11 model** (a server where all clients see all input and can read all pixels): incompatible
with the capability model and the privacy requirements in GUI.md section 8.
* **Wayland as native protocol:** proven model from which we borrow concepts (surface, commit, release,
explicit sync), but the protocol relies on Unix file descriptors and Linux-specific buffers
(`wl\_shm`, dmabuf), and important parts like screen recording lack access control in the protocol. A
**Wayland bridge** for Linux programs under the Linux personality (ADR-0017) is possible later, as
translation to our contract. It is not decided here.
* **Scene graph per program, like Flatland:** more powerful (nested views, layers directly to hardware planes),
but larger and more to specify before anything works. We start with surfaces and subsurfaces. A scene graph
can be added later through a new ADR without changing the buffer contract.
* **Porting Orbital:** shows that a simple CPU path works, but Orbital lacks the access control we
require. Used as inspiration; license is verified if code is ever reused.
* **Waiting with the contract until 0.12:** then the toolkit is written against an invented interface and must be
rebuilt. That was the whole reason for writing this ADR now.

## Consequences and accepted drawbacks

* **The compositor becomes part of the trusted computing base for the GUI**: it sees all input and all pixels.
It must be kept small, have minimal capabilities (no files, no network) and be fuzzed.
* CPU rendering is slow at high resolution until the GPU path exists.
* Buffers per surface cost memory (at least two per window for double buffering). That is counted against the program's
budget, which is intentional but makes GUI programs show up clearly in the memory measurements.
* Every existing GUI library (SDL, winit, Slint, egui and others) needs its own backend to
work, and Linux programs need a Wayland bridge. Orbital shows that that is where usefulness is decided.
* The security requirements (no focus without user action, no injected input, screen recording only
with capability) make certain programs harder to port, e.g. remote control and automation tools.
That is intentional.

## Open questions

* IDL for the protocol (same question as in IPC.md).
* Color management, HDR and more pixel formats.
* Library for Unicode text shaping and rendering (license and size).
* What the Wayland bridge and the XWayland equivalent shall look like.
* Protocol for assistive technologies (semantic trees between program and assistive service).
* Multiple GPUs and displays on different GPUs (belongs to the GPU investigation).

## Sources (retrieved 2026-12-09)

* Wayland protocols: [wayland.app/protocols/wayland](https://wayland.app/protocols/wayland),
[linux-drm-syncobj-v1](https://wayland.app/protocols/linux-drm-syncobj-v1),
[ext-image-copy-capture-v1](https://wayland.app/protocols/ext-image-copy-capture-v1)
* Fuchsia Flatland: [overview](https://fuchsia.googlesource.com/fuchsia/+/main/docs/concepts/ui/scenic/flatland/index.md),
[timeline](https://fuchsia.googlesource.com/fuchsia/+/main/docs/concepts/ui/scenic/flatland/timeline.md)
* Redox: [Graphics and Windowing](https://doc.redox-os.org/book/ch04-09-graphics-windowing.html),
[Phoronix, July 2026](https://phoronix.com/news/Redox-OS-June-2026)

