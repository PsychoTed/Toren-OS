# ADR-0025: Secure attention key, write-only framebuffer and a minimal input path

* **Status:** Decided
* **Type:** Security policy
* **Supplements:** [ADR-0024](0024-window-decorations.md), [ADR-0019](0019-gui-in-user-mode.md), [ADR-0020](0020-surface-contract-lifecycle-and-recovery.md)
* **Date:** 2026-12-12

## Context

ADR-0019 reserves a marker for trusted system surfaces (passwords, powerbox, recovery). ADR-0024 adds a
trust border and a fullscreen indicator that no client can cover. Both help the user recognize a real
system surface. Neither gives the user a way to **summon** one that a program cannot fake. A fullscreen
program can still draw a fake desktop and a fake TFS password dialog and wait for the user to type.

Windows (Ctrl+Alt+Del) and older trusted systems solve this with a secure attention key (SAK): a key
combination that only the system can receive, which always leads to a system-owned view.

Two related questions come up at the same time, before the compositor runs on real hardware:

* The firmware framebuffer is mapped write-combining (WC). Reads from WC memory are uncached and very
slow. A compositor that blends or draws the cursor directly in the framebuffer becomes slow on real
hardware, even if it looks fine in QEMU.
* Every component that sees raw keystrokes can log them. The input path is part of the trusted
computing base for passwords and should stay small.

The prototype implements the compositor detector and a minimal trusted placeholder. The full view and independent input guard are future work.

## Decision

### 1. Secure attention key (SAK)

* **Detected at raw key level.** The SAK is recognized on physical key events (scancodes or HID usages),
before keyboard layout, remapping, shortcuts or focus are evaluated. Only the compositor, or a small SAK
detector in the input path, sees it.
* **Never delivered to programs.** A program cannot grab, remap, intercept, suppress or inject the SAK.
Synthetic input (e.g. from accessibility tools or remote control) can never trigger it, because synthetic
events never pass through the raw detector.
* **Hard reset of the visual context.** When the SAK triggers, the compositor at once:
  * drops all pointer and keyboard grabs, pointer locks and fullscreen states;
  * hides or dims all program windows;
  * draws a system-owned view only from its own backbuffer, with no pixels from any client buffer.
  From that view the user can reach login/unlock, the TFS password prompt, the task list and recovery.
* **Password prompts follow the SAK.** Documentation and help texts tell the user: "only type your
system password after pressing the secure attention key". Trusted surfaces that the system opens on its
own still carry the ADR-0019 marker.
* **Key combination.**
  * Default: **Ctrl+Alt+Del**. Most users already know it.
  * Alternative: **Super+Esc**. Hypervisors (QEMU, VirtualBox), remote desktop clients and some KVM
  switches often take Ctrl+Alt+Del on the host side, so the user needs a second combination that gets
  through.
  * Only the user or the system owner (ADR-0014) can change the binding, through a trusted surface. A
  program never can.
  * No double-tap or timing-based combinations (e.g. double Right Ctrl). They are hard for users with
  motor impairments and easy to trigger by mistake.
  * After ExitBootServices, UEFI firmware no longer reads the keyboard, so firmware does not compete for the
  combination on bare metal.

### 2. Write-only discipline towards the framebuffer

* All composition happens in a **cached RAM backbuffer** owned by the compositor: blending, shadows,
translucent borders, the trust border and the cursor.
* Only the finished rows inside the damaged rectangles are copied **one way** to the framebuffer. The
compositor never reads from the framebuffer.
* The compositor wraps the framebuffer mapping in its own type (e.g. `WriteOnlyFramebuffer`) that only
offers writes (`write_volatile` or `copy_nonoverlapping` of whole rows). It has no read methods and no
`Deref`, so reading the framebuffer by mistake is a compile error.
* This protection lives in the type system only. x86-64 page tables cannot express write-only pages
(writable always implies readable), so the mapping itself stays readable.
* The same rule applies to a future GPU path: the compositor's final copy or scanout buffer is a sink,
not a place to compose.

### 3. A minimal input path

* Input drivers in user mode (first USB HID, ADR-0022) are small processes that only translate device
data into raw key and pointer events and send them to the compositor's endpoint.
* They get **no capabilities** beyond their device and the compositor endpoint: no files, no network, no
other IPC.
* They avoid dynamic allocation where possible (`no_std` without `alloc`), with fixed-size buffers.
Their parsers are fuzzed (TESTING.md).
* The PS/2 driver is in the kernel today. When the input pump leaves the kernel, it follows the same
rules.

## Alternatives considered

* **No SAK, only the ADR-0019 marker:** the user must spot a missing marker every time. A fullscreen
program can still show a convincing fake prompt, and most users will type into it.
* **Double-tap Right Ctrl as the SAK:** reaches bare metal reliably, but is poor for accessibility and
easy to press by accident.
* **Ctrl+Alt+Del only:** often swallowed by hypervisors and remote desktop clients, where Toren OS will run
a lot during development.
* **Detecting the SAK after layout mapping:** a remapping or layout bug could hide or fake it. Raw key
level is simpler and cannot be configured away by a program.
* **Composing directly in the framebuffer:** less memory, but every read from WC memory is slow, and
blending needs reads.
* **Making the framebuffer write-only in the page tables:** not possible on x86-64.

## Consequences and accepted drawbacks

* The compositor keeps a full backbuffer in RAM (e.g. about 8 MiB for 1920×1080 at 32 bits per pixel).
* Programs cannot use Ctrl+Alt+Del or Super+Esc for their own purposes.
* In a VM the default combination may not reach Toren OS. The user has to use the alternative or the
hypervisor's "send Ctrl+Alt+Del" function.
* **The SAK does not stop keyloggers inside the trusted computing base.** A compromised compositor, input
driver or kernel can still read every keystroke, and can fake the SAK view. The SAK only protects against
ordinary programs that pretend to be the system. Keeping the input path small (section 3) reduces that
risk but does not remove it.
* The `WriteOnlyFramebuffer` guard only covers safe compositor code. `unsafe` code can still read the
mapping and is reviewed as usual (UNSAFE.md).

## Desktop power controls

When the session launcher supplies a power capability, the Apps menu offers
Power off and Restart. The menu requires a separate confirmation. The SAK
view offers the same controls directly, via a complete pointer click or a
fresh P or R key press and release. Its controls use kernel input and invoke
the capability directly, so they do not wait for a client or the app launcher.
They still depend on the current compositor processing input.

With a desktop behind it, the view also offers Reset appearance (T, ADR-0043), which restores the
built-in look and returns to the desktop, and Back to desktop (Esc). When the view opens, held keys
and pointer buttons are released for the desktop, so nothing is stuck down on return. The view's
texts are the system's own, in the selected language.

## Open questions

* What exactly the SAK view contains, and how it looks. That belongs to the theme and GUI.md section 8.
* **Detector location (decided for now):** an isolated module inside the compositor.
  Before 1.0, move the detector to a separate input-guard process between kernel input and
  the compositor. It signals the supervisor so the SAK can work even if the compositor hangs,
  crashes or is compromised. This depends on compositor restart, including an exclusive session
  reservation and client reconnect.
* How the SAK maps onto a future Wayland bridge and onto programs running in the Linux driver VM
(ADR-0022): host-side detection must always come first.
