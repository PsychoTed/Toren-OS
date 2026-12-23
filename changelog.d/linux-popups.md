### Linux programs: menus

- Graphical Linux programs can open menus, drop-down lists and tooltips (`xdg_popup`). They are drawn inside the program's window, over all else in it, and cannot reach over its edge: Toren's windows have no menus of their own yet. The last menu gets the keys, and a click in another window closes them all. On Linux the menus of a GTK 4 program work through Toren's library.
- When a part of a window with a picture of its own comes, goes or moves, only that area is drawn again, not the whole window.
