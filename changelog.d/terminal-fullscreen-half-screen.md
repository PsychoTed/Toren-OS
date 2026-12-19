### GUI: full screen and half screen for the terminal and every resizable window
- The terminal draws straight into a buffer of the window's size (up to 16 MiB) instead of a fixed
  960 x 640 one, with a text grid of up to 240 x 68 cells: F11 and maximize now fill the screen.
- Super+Left and Super+Right tile the focused resizable window on that half of the work area
  (ADR-0033 section 8); the other side or Super+Down restores it, Super+Up maximizes it.
- QEMU `--test-terminal-resize` also checks F11 and both halves on the terminal.
