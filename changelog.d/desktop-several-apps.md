### Desktop: several apps at once, Calculator in the Apps menu (ADR-0033 section 8)

- The session launcher admits up to four running apps (was one); each launch still waits out the
  cooldown, and an exited app frees its place. Toolkit apps (the calculator) start through the
  same path with the settings-read grant; the terminal keeps its own start.
- The Apps menu lists Calculator under Accessories (new Fluent message `menu-app-calculator`,
  en/sv/de/fr). The terminal opens in slot 0 when it is free; other apps take the next free window
  slot, 24 px down and right of the one before. Enter right after the menu opens still
  starts the terminal.
- QEMU `--test-launcher` now starts the calculator from the menu beside the minimized terminal.
