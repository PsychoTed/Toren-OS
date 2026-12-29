### Linux: Chromium from Flathub starts

- Browsers from Flathub, and programs built on Electron, are started through `cobalt` or `zypak-wrapper`, which need Flatpak's own service. Toren starts the browser itself in their place, and it confines its processes for web pages in its ordinary way (ADR-0063). Tried with Chromium in QEMU.
- A process that locked itself in ended at once if its app had a folder in the user's Downloads. It has five folders then, and only four ways to files fit in one message.
- `.config`, `.local/share` and `.local/state` are there when an app starts for the first time, as with Flatpak.
