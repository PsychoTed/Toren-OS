### Linux: Windows programs look like Toren's

- Windows programs in Wine get the colours of the user's theme and Toren's font, through Wine's own settings. Nothing of Wine is
  changed, and what the user sets there stays until the theme changes.
- Wine from the app library opens its window with files when it is started from the Apps menu, and runs until the last
  Windows program has ended.
- The worker that starts installed apps can read the system's font, to hand it to them.
