### ADR-0029 (proposal): the app-facing Rust API
- Layers above the syscall ABI (`toren-sys`, safe `libtoren`, service client crates, later a `std`
  port and mlibc); apps never issue syscalls directly.
- Stability rules (separate ABI, protocol and crate versions, `#[non_exhaustive]`, `unstable-*`
  features), typed capabilities with no ambient authority, one error model with a `std::io::ErrorKind`
  mapping, and one `WaitSet` for all events.
- `docs/API.md`: every app-facing call with its backing syscall or service and status, how existing
  Rust and Linux apps can run, and a prioritized list of missing kernel support (entropy,
  wait-on-address, user-space process creation, full wall clock first).
