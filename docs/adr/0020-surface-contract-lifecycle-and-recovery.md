# ADR-0020: The surface contract: ownership, buffer lifecycle, compositor budget and recovery

* **Status:** Decided. Supplemented by [ADR-0024](0024-window-decorations.md) (window decorations), and by [ADR-0025](0025-secure-attention-key-and-display-path.md) (secure attention key, framebuffer, input path)
* **Type:** Architecture
* **Supplements:** [ADR-0019](0019-gui-in-user-mode.md) (does not supersede it)
* **Date:** 2026-12-09

## Context

ADR-0019 placed the GUI in user mode and locked the contract between program and compositor at
conceptual level. An external review (2026-12-09) accepted the architecture and the roadmap, but pointed out four
parts that were too imprecise to build the toolkit against, and which are expensive to discover late:

1. Read permission at the compositor does not make the buffer immutable. The program can still write into it,
and the promise "only broken frames in its own window" must hold throughout the entire chain, even during direct
scanout.
2. It was not stated when a buffer is released if the frame is never displayed.
3. The compositor's own resources per client had no limit, and `WOULD\_BLOCK` did not say what the client shall
wait on.
4. Recovery after a crash in the compositor lacked a named owner.

These are clarifications, not a new decision in substance. ADR-0019 applies unchanged. Where this ADR is
more precise, it takes precedence. The roadmap is not changed.

Everything below is design requirements. None of it is built.

## Decision

### 1\. Ownership: the client owns the pixel values, the compositor everything else

* **The program owns the pixel values** in its buffers, and only those.
* **The compositor owns geometry, clipping, stacking and trusted overlays** (system dialogs, the indicator
for ongoing screen sharing, the marker for trusted surfaces). Nothing a client writes in its buffer can
change where it is displayed, how large it is or what lies on top.
* **That applies to every presentation path**, including future direct scanout and hardware planes. A client buffer
on its own plane must never end up above a trusted surface or indicator. If the compositor cannot
guarantee that with the hardware, it leaves direct scanout for that surface and composites itself as long as
the trusted surface is displayed.
* **Concurrent writes in Rust.** Shared buffer memory can be modified by the program while the compositor reads
it. The compositor must therefore **never** create a regular reference (`\&\[u8]`, `\&\[T]`, `\&T`) to shared
memory, since Rust then assumes the memory does not change and the behavior becomes undefined. Reading occurs only
via a small, audited module with raw pointers and volatile or atomic reads, or by
copying into the compositor's own memory. The module shall have `// SAFETY:` comments and be listed in
`docs/UNSAFE.md` when it exists. The same rule applies to the toolkit's Toren backend and anyone else
reading memory that another process can write into.
* The first version may choose the simplest safe path, e.g. copying damaged regions into
the compositor's own memory when a commit is applied. Then the buffer can be released early. The GPU path shall
later preserve the same guarantees.

### 2\. Buffer lifecycle: `presented`, `discarded` and `release`

Three distinct notifications that must not be confused:

|Notification|Means|For what|
|-|-|-|
|`presented`|The frame from a commit **was actually displayed**, with monotonic timestamp|Frame pacing and measurement|
|`discarded`|The frame from a commit **will never be displayed** (replaced, surface hidden, timeout, surface destroyed)|Frame pacing and measurement|
|`release`|The compositor **and the display driver** are finished with the buffer. The program may write into it again|Buffer reuse|

Every commit receives exactly one of `presented` and `discarded`. **Every accepted buffer receives exactly one
`release`**, in all cases:

|Case|When `release` arrives|
|-|-|
|Displayed and then replaced|When the new frame has been applied and nobody is reading the old one anymore|
|Replaced by a later commit before being displayed|Immediately when it has been replaced (`discarded`), if nobody is reading it|
|Acquire point is never signaled|The surface continues displaying its previous content. When a later commit replaces it, or the surface is destroyed, `discarded` and `release` arrive (the compositor has never read it)|
|The surface is hidden|The compositor may keep the last active buffer to be able to draw the surface again (e.g. in the overview). `release` arrives when a new buffer replaces it or the surface is destroyed|
|Direct scanout|Only when the display has **stopped reading** the buffer, i.e. after the next frame swap, not when the compositor is done|
|The surface is destroyed|For all its buffers, when the display driver has stopped reading them|
|The client disconnects or dies|Nothing is sent. The compositor releases its mappings when the display driver has stopped reading|
|The compositor dies|The client receives `PEER\_DEAD` and may then consider all its buffers released. The reclamation in section 4 ensures the display driver has stopped displaying them|

**The frame loop never waits on an individual client.** A commit whose acquire point has not been signaled is
simply not applied in this frame. The compositor continues drawing remaining surfaces and delivering
input. A client that never finishes holds up only its own surface. After a timeout, the compositor may
discard a hanging commit (`discarded` + `release`) and mark the client as "not responding".

### 3\. The compositor's budget per client and `WOULD\_BLOCK`

The ceiling on unprocessed commits per surface (ADR-0019, proposal 2) limits one queue. That is not enough, since
a client can have many surfaces and since certain resources live longer than a queue entry. Therefore:

* **Budget per client for the compositor's own resources:** number of surfaces, number of registered buffers,
mapped bytes in the compositor's address space, wait objects (acquire and release points), queue entries and
unprocessed commits **in total** across all surfaces. Whoever starts the program can set the limits,
otherwise default values apply.
* The program's own memory budget (ADR-0019 G8) covers the pixels. The compositor's budget covers what
the compositor itself must hold on the client's behalf. Both are needed.
* A client exceeding its budget receives an error, never the compositor running out of memory. Other clients are not affected.
* **`WOULD\_BLOCK` always specifies what wakes the client.** The reply states which condition is blocking (the queue
for a specific surface, or the client's budget) and thereby which event the client shall wait on: the next
`release`, `presented` or `discarded` for that surface, or for any of the client's surfaces at the
budget limit. The event always arrives, since every commit is eventually applied or discarded
(section 2). The client waits with the same wait call as for everything else (ADR-0017 requirement 7) and never
needs to poll.

### 4\. Recovery: the supervisor and the display driver own the way back

* **The supervisor** ([IPC.md](../IPC.md)) holds the original capabilities for the display
and the raw input. The compositor receives only derived copies.
* When the compositor dies **the supervisor revokes** the derived capabilities
([CAPABILITIES.md](../CAPABILITIES.md), revocation). Then the following applies:

  * **The display driver** stops displaying client buffers and shows its own recovery view that it draws
itself, without the compositor.
  * **Raw input** returns to the supervisor (or a recovery console that it starts), so
that the user has keyboard and mouse.
  * **Screen sharing and screen recording terminate:** their capabilities are derived from the compositor's and
are revoked with them. They never restart automatically; the user must grant them anew.
  * **Pointer lock and pointer confinement cease.** They exist only as state in the compositor, and
the input driver has no locked mode of its own.
* Then the supervisor starts a new compositor, grants it display and input, and **hands out new
connection capabilities** to the programs that survived, via the channel the supervisor already has to
them (the one that started them). There is no global namespace to look up the compositor in (ADR-0019).
Programs that do not support reconnection exit or continue without windows; that does not affect
the reclamation.
* This clarifies ADR-0019's requirement that the user shall always have a way back: the owner is
the supervisor together with the display driver, not the kernel.

**QEMU acceptance test** (added when the compositor exists, and shall be green before the GUI counts as
working):

|Test case|Steps|Requirement to pass|
|-|-|-|
|`compositor-kill-pointer-lock`|Start compositor and a test program holding pointer lock and an active screen share. Kill the compositor|Keyboard and mouse reach the recovery view or the new compositor **before any program has reconnected**. The pointer is not locked. The screen share's capability returns `CAP\_REVOKED`|
|`compositor-kill-scanout`|Same, with the test program's buffer on screen|The display driver no longer displays the program's buffer after the reclamation|

### 5\. What "zero-copy" means

Zero-copy in ADR-0019 means **no copy at handover** from the program to the compositor:
the buffer is shared instead of sent. It does not mean that the pixels reach the screen without being read
again. A CPU compositor still reads the programs' pixels and writes the composited frame, every
frame, in proportion to the damaged regions. Only direct scanout avoids that cost completely.

That cost shall be measured when the compositor exists, with the same history as the other measurements (TESTING.md):
size of damaged regions, number of windows and resolution (e.g. 1080p and 4K), as time per frame and
CPU share.

### 6\. First toolkit PR: a vertical slice

The toolkit does not start with many widgets, but with a small slice that tests the contract all the way:

* One window with a few widgets, **focus and keyboard navigation**, **semantic tree** and
**the entire buffer lifecycle**: draw, commit, `presented`/`discarded`, reuse after `release`.
* **The test backend (headless) must not always release buffers immediately**, since that hides
lifecycle bugs. It shall be able to:

  * delay `release` arbitrarily long,
  * discard frames (`discarded`) and hide the surface (no "draw next frame" signals),
  * let an acquire point never be signaled,
  * reply `WOULD\_BLOCK` and then wake with the right event,
  * simulate the peer disappearing (`PEER\_DEAD`) and provide a new connection.
* The Linux window backend runs **the same flow**. More widgets are built only once the slice passes all cases above
in both backends.

## Alternatives considered

* **Modifying ADR-0019 directly:** decided ADRs are not modified in substance (adr/README.md). The clarifications get
their own ADR, and ADR-0019 gets a reference here in the status line so nobody reads it without this one.
* **One aggregate commit ceiling per client instead of a budget:** limits the queues but not resources
that live longer than a queue entry (mappings, wait objects).
* **Letting the kernel take back the display on crash:** the kernel draws only on panic (ADR-0019) and shall not
have graphics code. The supervisor and display driver already exist in user mode.
* **Automatic restart of screen sharing after crash:** convenient but violates the principle that recording
occurs only with active, visible consent.

## Consequences and accepted drawbacks

* The compositor needs a small `unsafe` module for reading shared memory, or copies damaged
regions. Both have a cost: audit and memory bandwidth respectively.
* The display driver gets its own simple recovery view, i.e. a little drawing code of its own.
* Budgets and timeouts per client are more to configure and test.
* The test backend becomes more complicated than one that always releases immediately. That is the intention.

