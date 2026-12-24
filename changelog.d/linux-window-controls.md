### Windows with a title bar of their own

- An app can ask the desktop to move its window with the mouse, or to minimize it, right after the user pressed something in the window (GUI protocol 16, `RequestAction`; ADR-0024 section 5).
- Linux programs use it, and can also maximize their windows and fill the screen, so the controls in the title bars of GTK programs work.
