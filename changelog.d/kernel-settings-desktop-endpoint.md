### Kernel: compositor-only settings endpoint for the desktop layout (ADR-0028)
- `settings-server` gets RECEIVE on a second endpoint, `settings-desktop`. Only the managed
  compositor gets SEND on it, at session start and again after every compositor restart, on both
  session paths. The terminal and apps keep only `settings`, so they cannot write the desktop layout.
  The grant is SEND only, so the compositor cannot pass it on. No ABI change.
- Shutdown closes both settings endpoints and waits until the server receives on each again. The
  server must therefore serve each endpoint from a thread that blocks in `recv`. Until it receives on
  `settings-desktop`, shutdown waits the full 5 s settings timeout.
- The QEMU case `tfs-ram` checks that the two grants name different endpoints and are SEND only.
- Release kernel +4 KiB (532 → 536 KiB; soft limit 512, hard 640).
