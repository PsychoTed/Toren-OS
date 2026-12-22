### Import and try themes in Settings

- **Settings > Appearance** has **Import a theme...**: pick a theme file, and it is checked and added to the
  list. Importing never changes how the desktop looks. A file that is refused says why.
- The page lists the bundled and saved themes. Pressing one shows it for 15 seconds, and the desktop asks
  whether to keep it.
- Settings still cannot change any setting itself. Only it may ask the import worker (`theme-import` in
  `app.conf`), and the worker cannot keep a look either (ADR-0043).
