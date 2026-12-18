### Docs: ADR-0032 network stack and browser track

- ADR-0032 (proposal): networking entirely in user mode (NIC driver, `net-service` with smoltcp,
  network as a capability, TLS in the program), content blocking split between host level and the
  browser, and a two-stage browser track (pure Rust Blitz + Boa first, Servo later) with one
  capability-limited content process per site.
- ROADMAP: 0.9 names `net-service`; new "Browser" row after networking and the `std` target.
- ADR-0008 amended: MPL-2.0 allowed as unmodified dependencies of separate programs and user-mode
  services (per-crate `deny.toml` exception), never copied into our files, the kernel or `libtoren`.
