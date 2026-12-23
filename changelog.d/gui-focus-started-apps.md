### GUI: a started app gets the keyboard

- The app the user starts from the Apps menu or the dock gets the focus with its first frame. Before, only a start with the Enter key did that; after a click the keys still went to the window used before, or nowhere.
- No program can take the focus by itself. The right belongs to that one start and ends when the user clicks, switches window or types on in the focused window, so an app that is slow to start cannot take the keys in the middle of a password. A trusted dialog in front keeps the focus.
- When the focus moves without a click or a key (a started app, a system dialog opening or closing), the window that lost it is told at once, forgets its held keys and no longer has the focus mark in its title bar.
- Unchanged: a window that a Linux program opens from a terminal does not get the focus (ADR-0055).
