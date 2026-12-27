### GUI: apps can draw their own title bar (ADR-0070)

- An app made with the toolkit can put its commands in the title bar (`App::header`). The toolkit draws the bar in the desktop's style, with the title and the window buttons, moves the window by it and maximizes it on a double click. The desktop then draws no title bar of its own (GUI protocol 22). An app that had one when its window opened keeps it, so the window can always be moved and closed.
- Files is the first: its path, back, forward and up, and a menu button with every command are in the title bar. Refresh is in the menu, and is still F5.
- Widgets of a fixed width that do not fit in their row now shrink instead of being drawn outside it, such as a long path in Files.
