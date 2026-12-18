### Added

- Apply the selected theme (Toren Night, Toren Day, High Contrast) to the
  desktop and the GUI terminal, live and across reboots (ADR-0028 section 5).
  Palettes are compiled into `toren-settings`; the compositor never parses
  theme text, and the secure attention view keeps fixed colours.
- GUI terminal: `theme list | set <name> | reset` and `settings reset <key>`.

### Changed

- Idle tray icons and the dock's running marker use theme roles (`text_dim`,
  `text`) instead of their own shades.
