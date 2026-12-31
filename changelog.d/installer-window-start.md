### Fixed: the installer's window opens on slow computers too

- "Install Toren OS" could show only the desktop, without the window that installs. The desktop gave the window a quarter of a second to start, and the
  kernel copies the whole installer (some 100 MB) in that time. It now waits up to 30 seconds.
