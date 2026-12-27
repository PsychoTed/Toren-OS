### GUI: round corners in every app, and Files in the new style (ADR-0070)

- Buttons, selected rows, check boxes, menus and scroll bars of apps made with the toolkit have round corners.
- In Files, the sidebar goes up to the top of the window with the title above it, and the list, its headings and the path stand on the window without boxes of their own. Rows are a little higher.
- For apps: `Element::flat` leaves out a button's or list's own face, and `Header::sidebar` continues a sidebar into the title bar.
