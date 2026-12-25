### The desktop uses your own wallpaper

- A picture put in the place of `/system/assets/wallpaper.png` with Files (ADR-0064) is the desktop's background from its next start: PNG, at most 16 MiB and 3840 x 2160 pixels, without Toren's logo on it. A file that is no such picture is left alone, and the system's wallpaper is shown.
- `/system/assets` takes files of 16 MiB instead of 4.
- The memory for the decoded wallpaper follows the size of the picture.
