### Language and keyboard layout in Settings

- The entry for language and keyboard in the Apps menu opens a new page in Settings. English or Swedish, and
  the US or Swedish keyboard layout. Open windows follow at once, and the choice is kept on an installed disk.
- `input.keymap` is a new setting. `keymap se` in a shell saves it, as `lang sv` already did for the
  language. `locale.language` and `input.keymap` are `auto` until something is chosen.
- A shell follows a language or a layout chosen elsewhere from its next line, and after a restart.
- The prompt for the password of an encrypted disk keeps the layout from the installation.
- GUI protocol 17: an app can ask which of its pages the user opened it for (`AskPage`, `App::page_opened`).
