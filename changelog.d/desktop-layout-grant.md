### Documentation

- Record the compositor-only settings grant required to persist desktop
  component layouts.

### Added

- Serve desktop settings over a separate compositor-only endpoint and save
  the layout lock in `desktop.conf`.
- Let the managed desktop clock and Apps button float or dock on the panel.
  Store floating positions per output as fractions of the output, clamp
  restored positions fully on screen and persist changes on drop. The Apps
  menu follows a floating button.
- Add a per-component look for the clock: `panel` or `transparent`.
