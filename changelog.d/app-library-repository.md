### App library

- ADR-0065 (proposal): how Toren gets an app library with Linux programs from Flathub, and in which order it is built.
- New library `user/toren-flatpak`: reads a Flatpak repository, checks its signature and the checksum of every file, and refuses names that lead out of an app's folder. No program uses it yet.
