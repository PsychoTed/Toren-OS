### Documentation

- Record the compositor-only settings grant required to persist desktop
  component layouts.

### Added

- Serve desktop settings over a separate compositor-only endpoint and save
  the layout lock in `desktop.conf`.
- Let the managed desktop clock float or dock on the panel. Clamp its
  restored position to the output and persist changes on drop.
