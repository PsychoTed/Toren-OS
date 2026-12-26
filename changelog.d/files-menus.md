### Files: Menus instead of a row of buttons

- A secondary click on an entry offers Rename, Cut, Copy and Delete, and one on the empty part of the list New folder and
  Paste (GUI-174, #762). The Menu key and Shift+F10 open the same menu. The button Menu in the bar has every command, for a
  pointer with one button. The shortcuts work as before, and the menus show them.
- Ordinary folders no longer have a row of command buttons. The Trash, the system and App data keep the buttons that only
  they have, and have menus with the same commands.
- Toolkit: popup menus for every app: `Element::popup`, `Element::context_menu` and `List::row_menu` (ADR-0041).
