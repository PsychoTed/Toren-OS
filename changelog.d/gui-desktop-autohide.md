### GUI: auto-hide for desktop components

- New desktop setting `desktop.autohide` (`off` by default, or `maximized`), switched in the Apps
  menu under Settings ("Hide panels: off/on") and saved to `desktop.conf` (issue #491).
- With `maximized`, a maximized window fills the whole output instead of the area between the
  40 px component rows, and the Apps button, usage, tray, clock and dock hide while it is on top.
- Resting the pointer on the top or bottom row for 300 ms shows that edge's components as an
  overlay; the window keeps its size and keyboard focus. They hide again when the pointer leaves
  their band. Super still opens the Apps menu and shows its button's edge while the menu is open.
- Turning the setting on or off refits maximized windows once. Full screen and trusted surfaces are
  unchanged.
- Unit tests for the maximized frame, refit, edge assignment, bands and reveal timing; the QEMU
  `--test-terminal-resize` case now toggles auto-hide from the menu, checks the covered rows,
  both edge reveals, Super while hidden and turning it off again.
