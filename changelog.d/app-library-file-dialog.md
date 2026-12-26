### App library

- A Linux app that was started from the Apps menu can open and save the user's files through Toren's own file dialog, which names the app (ADR-0065, step 9). It gets only the file that was picked, and loses it when it ends. It can save straight to a file that it opened; the dialog says so, and has a box for "read only". Apps that save through a second file beside the first cannot do that there yet, and whole folders are not given.
- The file dialog says in its title which app asks, for Toren's own apps too.
