### GUI: only the system has the gold frame (ADR-0070)

- System dialogs (the file dialog, Permissions, the Wi-Fi panel, Ctrl+Alt+Del) have a gold frame and marker instead of the cyan that is also Toren Night's ordinary accent. Their inside has fixed colours too, whatever the theme; High Contrast keeps its own.
- While a system dialog is in front, or the Wi-Fi panel asks for a password, the rest of the screen is dark and nearly grey, and the dialog lies above the dock and the clock. An app can draw a copy of the dialog in its window, but not darken the desktop around it.
- Themes can no longer use colours close to that gold (`#D99A45`) as an accent, a tint or in the terminal. A saved look that has one falls back to its bundled theme until the colour is changed. Cyan close to `#56C8E8` is allowed now.
- ADR-0070 also decides what comes next: Toren's apps draw title, tools and window buttons in one row, other programs get a title bar in the same style, and an app's permissions move from its title bar to a place beside the start button.
