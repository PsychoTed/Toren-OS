### GUI: bold titles and headings in apps (ADR-0070)

- The title of a window, the name of the open page and the headings in Settings are in bold.
- The system image has Noto Sans Bold (0.6 MB). All apps read the same copy, `font-bold` in their startup block (ABI `bold-font`), as they do with the ordinary font. Without it the text is in the ordinary font.
- For apps: `Element::bold`.
