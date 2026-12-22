### Theme import: import-only settings access

- The settings service can serve a fourth endpoint, `settings-import`, that saves a checked theme under
  a new ID and refuses every other request, reads included (ADR-0043 point 6). The kernel does not
  create it yet (#670).
- The isolated theme reader returns the ID inside the theme file, so a file that was renamed or
  downloaded twice can still be imported. Its caller passes the reader's image instead of a launcher.
