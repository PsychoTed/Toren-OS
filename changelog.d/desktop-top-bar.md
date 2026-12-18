### Desktop: top bar (ADR-0031 step 1)

- The desktop has a top bar: the Apps (start) button with the Toren logo at the left, the tray and
  the clock at the right. The bottom panel keeps the window entries until the dock (step 3).
- The tray shows four compositor-drawn icons (security, network, sound, battery) in a dim "no status"
  colour: none of their status services exist yet. Programs cannot add tray icons.
- Windows open, move and resize only below the top bar; the Apps menu opens below the docked button.
  A clock or Apps button dragged onto the top bar docks there again; dropped elsewhere it floats
  below the bar. Saved layouts keep working: docked components move to the bar, floating ones are
  clamped below it.
- The docked clock is 96 px wide instead of 192 px, so the tray sits right next to it.
- `gui-control-server` grows by about 7 KiB (231,328 to 238,512 bytes, default features). The kernel
  is unchanged.
