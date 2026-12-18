### Desktop: separate floating components (ADR-0031 step 1)

- No grey bars any more: the start button (Toren logo), a usage widget, the tray, the clock and the dock
  are separate components, each on its own small panel over the wallpaper. Default spots: start button
  top left; usage, tray and clock top right; dock centred at the bottom.
- Every component can be dragged anywhere and is saved per output (new settings keys
  `desktop.primary.tray.position`, `desktop.primary.usage.position`, `desktop.primary.dock.position`).
  Dragging one back over its default spot snaps it home. Saved layouts keep working.
- The dock replaces the bottom panel: the pinned terminal and every running window. A click launches,
  focuses, or minimizes the focused window; a line marks running windows.
- The tray shows four compositor-drawn icons (security, network, sound, battery) in a dim "no status"
  colour: none of their status services exist yet. Programs cannot add tray icons. The usage widget
  shows `CPU --  RAM --` until the compositor can read system statistics.
- Windows open, move and resize only between 40-pixel rows at the top and bottom; the start menu opens
  below the start button.
- `gui-control-server` grows by about 17 KiB in total (231,328 to 248,888 bytes, default features). The
  kernel is unchanged.
