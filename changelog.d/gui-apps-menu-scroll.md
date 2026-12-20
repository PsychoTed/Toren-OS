### GUI: the Apps menu scrolls

- A menu group with more entries than fit on the screen (Programs grows with every app manifest,
  ADR-0036) now scrolls: mouse wheel (three rows per step), arrow keys, Page Up/Page Down,
  Home/End. Keys keep the selected entry in view, together with the category heading above it.
- A scroll bar at the right edge of the entries shows that there is more and where the view is.
- A menu that fits neither above nor below its button takes the larger side, cut to whole rows,
  so a top-docked button no longer squeezes a long menu into the space above it. Works in logical
  pixels, so at every `display.scale` and screen size.
- Unit tests with 40 and 60 generated apps on four logical screen sizes, top and bottom button.
