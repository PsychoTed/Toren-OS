### Documentation: ADR-0019 and ADR-0020, graphical interface in user mode
- New decision ([ADR-0019](docs/adr/0019-gui-in-user-mode.md)): no GUI in the kernel. A compositor
  (a process of its own) owns the screen and all input, programs draw with a toolkit into their own
  buffers that are shared without copying, and the desktop consists of ordinary programs.
- The contract between programs and the compositor locked at the concept level: surfaces as
  capabilities, buffers from the program's own memory budget with read-only access for the compositor,
  atomic commit, explicit synchronization, back pressure, focus only through user action, no injected
  input, screen recording only through a capability. Kernel requirements (G1–G8) refer to existing
  requirements in ADR-0017 and ADR-0018.
- Rules for external contributors and AI. Review findings for the GUI are numbered GUI-NNN
  (CONTRIBUTING.md). The roadmap and the GPU strategy are unchanged.
- Clarifications after external review ([ADR-0020](docs/adr/0020-surface-contract-lifecycle-and-recovery.md),
  complements ADR-0019): the client owns the pixel values, the compositor geometry, stacking and trusted
  overlays (also with direct scanout); no ordinary Rust reference to shared memory; `presented`,
  `discarded` and `release` kept apart, with `release` in every case and a frame loop that never waits
  for a client; a per-client budget for the compositor's resources; `WOULD_BLOCK` names the waking
  event; the supervisor and the display driver take back the screen and input (QEMU acceptance test
  with pointer lock); "zero copy" defined precisely; the first toolkit PR is a vertical slice with a
  test backend that delays release, discards frames and simulates the other side disappearing.
- `docs/adr/README.md`: rule for ADRs that complement without superseding.
