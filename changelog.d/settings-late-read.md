### Settings: a slow disk no longer costs the saved settings for a session (DOS-298, #1054)

- When the file service answers too slowly while Toren starts, the saved settings are read again in the background, for some minutes, and take effect when they arrive. Before, the language, the look and the keyboard stayed at their defaults until the next start.
- The log tells settings that nobody has saved yet from settings that could not be read.
