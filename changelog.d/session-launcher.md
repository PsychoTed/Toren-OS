### Added

- Add an optional private launcher endpoint for empty managed sessions
  (ABI 0.23). The session supervisor can start one terminal at a time from
  its fixed app list and gives the compositor the new window's IPC endpoint.
- Restore the managed session's single compositor restart allowance after
  60 seconds of stable uptime. A second rapid input failure returns the
  display to the console.
