### Added
- **Settings has a page Security:** three levels (Locked, Recommended, Fast) or each choice on its own, what each one costs, what is always on, and what Toren does
  not protect against yet. It shows only what makes a difference on the computer: how the two threads of a core
  are shared (`security.threads`), the barrier between programs (`security.barrier`) and which network cards are used (ADR-0028 section 8).

### Changed
- **Less protection needs the password:** a choice that takes a protection away, such as using all network cards again, is saved only after the user allows it behind
  Ctrl+Alt+Del. No program can do it alone, not even Settings or a shell. More protection is saved at once.
