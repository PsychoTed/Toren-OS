### GUI-069

- `Rect::intersect` in the compositor saturates right and bottom edges instead of using plain `+`,
  so a rect near `u32::MAX` clips correctly instead of wrapping in release builds (GUI-069).
