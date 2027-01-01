### Windows installers can put a shortcut on the desktop

- The shortcut that an installer puts on the desktop of its own `C:` comes on Toren's desktop when the installer is done. The
  desktop makes it itself, so it can only start that program (ADR-0083).
- It comes once: one that the user has deleted stays away. A program can have at most eight.
- A program that has a shortcut on the desktop but none in the Start menu is in the Apps menu too.
