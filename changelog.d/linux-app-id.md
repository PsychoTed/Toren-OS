### Linux: apps from Flathub know their id

- An app finds its id in `FLATPAK_ID`, and a folder of its own in `/run/app`. Scripts that start apps look for them; Bitwarden's did not find its own program without the id. `/.flatpak-info` is still not there: Chromium would ask Flatpak to confine its processes then, instead of doing it itself.
