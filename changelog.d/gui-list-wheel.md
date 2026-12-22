### Toolkit: scrolling lists and the mouse wheel (ADR-0041)

- `list(count, row)`: a list of any length that builds only the rows in view. Wheel, scroll bar,
  arrows, Page Up/Down, Home and End work without app code; `on_select`, `on_activate` (double click
  or Enter) and `on_secondary` tell the app. `Task::ScrollTo` moves it.
- `Pointer::Wheel` reaches lists and canvases (`Canvas::on_pointer`).
- `Element::truncate` keeps text on one line, ending in "…". Children of a `row` with
  `Length::Fixed` keep that width.
- `SemanticNode::position` gives a list row its number and the list's length; new roles `List` and
  `ListItem`.
- Breaking for apps: `Element<'a, Message>` has a lifetime, so `view` returns `Element<'_, Message>`.
  All bundled apps are changed.
