# ADR-0027: App sandboxing policy: every program in its own box

* **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
* **Implementation:** Partly built (2026-12-29): app manifests, the file dialog, private folders, network as a capability, the Permissions page, and folders of their own for Linux apps; [SECURITY_MODEL.md](../SECURITY_MODEL.md) says how far each goes. **Not built:** network rights for single destinations, one-time capabilities for a clipboard, and the simple way to share a file between boxes.
* **Type:** Security policy
* **Supplements:** [ADR-0004](0004-capabilities.md), [ADR-0017](0017-personalities-and-abi-preparations.md), [ADR-0019](0019-gui-in-user-mode.md)
* **Date:** 2026-12-13

## Context

The kernel is capability-based with no ambient authority (ADR-0004, ADR-0023): a process can only touch
what it holds a capability for. The *mechanism* for isolating programs therefore exists. What is missing
is the *policy layer*: who decides which capabilities a program receives at start, how the user sees
that, and how the user changes it later. Without that layer, a launcher that simply hands every program
the user's home directory and the network recreates the ambient authority of a classic desktop, and half
the point of "the user owns their data" is lost.

The threat is not only malware. Ordinary, widely used programs observe the user beyond their own
function: ad-funded social-media apps and browsers that collect telemetry are well-known examples. They
enumerate other running programs, read shared files, query devices and send what they find home.
Mobile systems such as GrapheneOS, and desktop sandboxes such as Flatpak (portals, bubblewrap) and the
macOS App Sandbox (powerbox file dialogs), show that "every app in its own box" is practical.

## Decision

Every program, native or Linux, runs in its own box: it starts with only the capabilities its box
grants, and anything more is granted by the user through a system-owned surface. The following are
**requirements** on the system. None of them is implemented yet.

1. **Manifest.** Every installed program declares the capabilities it requests (storage, network,
   devices, screen capture, etc.). The manifest is a request, not a grant. Undeclared capabilities are
   never granted silently.
2. **Powerbox / portals.** Access to the user's files goes through a system-owned file picker
   (powerbox, drawn as a trusted surface per ADR-0019). The program receives a capability only for the
   file or folder the user chose, never the surrounding directory.
3. **Private storage per program.** Each program gets its own TFS subtree or volume. Programs cannot
   read or list each other's private data. Removing a program removes its box.
4. **Network is a capability.** No network capability means no network access, so the program cannot
   phone home. The goal is per-destination grants (host or service), with a whole-network grant as the
   coarse fallback.
5. **Revocation.** Every grant can be viewed and revoked afterwards in a system settings view
   (GrapheneOS-style per-app permissions), using capability revocation in the kernel (ADR-0023). Revoked
   access stops working immediately; the program must handle the error, not crash the system.
6. **Process enumeration requires a capability.** A list of running programs maps the user's
   activity. A program sees only itself and its own children unless granted more.
7. **Input, screen and clipboard** follow the rules already decided in ADR-0019 and ADR-0020: input goes
   only to the focused surface, no program reads another's pixels, screen capture needs a user-granted
   and visible capability, clipboard and drag-and-drop are one-time capabilities on a user action.
8. **Linux programs get a contained world.** Per ADR-0017 requirement 10 they never get more
   privilege than native programs. The Linux personality shows a view built only from the box's
   capabilities: its own `/proc` showing only itself, no host home directory, only granted files and
   devices (comparable to Flatpak with bubblewrap). Some Linux programs will break under this. That is
   accepted; the fix is a narrower grant, never a wider default.

### Limits, stated honestly

* Side channels (timing, cache, CPU load, power) can be reduced but never eliminated. Boxes protect
  data and authority, not every bit of information about system activity.
* A box is only as strong as the kernel, the compositor and the drivers in the trusted computing base.
  On the **Basic** security tier (ADR-0026), DMA-capable drivers are trusted and a compromised device
  can bypass every box. The policy is the same on both tiers; the guarantee is stronger on **Full**.

### Open question: usability (revisit later)

Strict separation can become very annoying. In GrapheneOS, sharing a file between profiles can require
leaving the current profile and switching to another before the file can be sent. Toren's goal: sharing
a file between boxes is **one powerbox action** (pick file, pick recipient), never a mode or profile
switch. How profiles, defaults and prompts look without causing prompt fatigue is not decided here and
will be designed in a later ADR.

## Alternatives considered

* **Classic desktop model (everything runs as the user):** simplest and most compatible, but any
  program can read all user data and phone home. Contradicts the core principle of data ownership.
* **Sandboxing only for untrusted or downloaded programs:** leaves the most data-hungry programs,
  which users install deliberately, unconfined.
* **Whole-system profiles only (separate user spaces, like Android work profiles):** strong, but
  coarse; sharing between profiles is exactly the friction described above. May still be offered on
  top of per-program boxes.
* **Linux programs in a VM by default:** strong isolation, but heavy and contrary to ADR-0017. The VM
  remains a fallback.

## Consequences and accepted drawbacks

* A launcher, manifest format, powerbox and permission settings view must be built in user space
  before third-party programs are run as a normal workflow.
* Some Linux programs will not work, or will work only after the user grants more.
* Per-destination network grants need a network service that can enforce them; until then only the
  coarse network capability exists.
* Users will meet permission prompts. Their number and design is the open usability question above.
