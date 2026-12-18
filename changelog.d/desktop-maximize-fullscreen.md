### Desktop: maximize and full screen (ADR-0033 section 8)

- Resizable windows get a maximize button between minimize and close; it, a double click on the title
  bar and Super+Up maximize the window to the work area, and Super+Down (or the button again)
  restores the old size and place. A window whose app set a maximum (the terminal) stops at it.
- F11 puts the focused window in full screen: the whole output, no title bar, the desktop components
  hidden. F11 always leaves; Esc leaves too unless the app uses Esc itself (the calculator does).
  A trusted indicator at the top names the key for 3 seconds (new Fluent message
  `window-fullscreen-leave`, en/sv/de/fr).
- Apps can ask for a state (`RequestState`): normal at any time, maximize or full screen only within
  a second of a key or click the app received.
- Toolkit apps can now use buffers up to 16 MiB (was the terminal's 960 × 640), so a full-screen
  1280 × 800 calculator works.
