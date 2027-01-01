### A picture and a login while Toren starts
- The first boot entry, "Toren OS", now starts the desktop. "Toren OS (text)" is the shell, as the first entry was before, and "Toren OS (svenska)" is the desktop in Swedish.
- While the desktop starts, the screen has the logo and a bar that follows the steps of the start: devices, disk, network, desktop. The text no longer rolls past.
- An encrypted disk asks for its password in the same picture, in English, Swedish, German or French. Tab changes to the recovery key, and the keyboard layout is shown (#647).
- Esc shows the text in place of the picture and back, also while the password is typed. Page Up and Page Down scroll in it. It comes by itself when the desktop does not start, when a step takes more than a minute, and at a panic.
- `boot-text` on the boot line leaves the picture out.
- An installed disk no longer shows Limine's menu or its line for every file. A key in the first three seconds of the start shows the menu.
- `make iso TEXT_FIRST=1` makes an ISO that starts the text entry, for the tests that type in the shell.
