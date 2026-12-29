### Sound for Linux and Windows programs
- Linux programs play through a PulseAudio server of Toren's own (`linux/pulse`), and Windows programs through Wine and the same server (docs/SOUND.md). Tried in QEMU only.
- An installed app can play if its description says so (`sockets=pulseaudio`), as in Flatpak. No program can record.
- `sound-service` makes capabilities that can only play (`PLAYER`), and the worker for installed apps gets `sound` (ABI `installed-apps-sound`).
