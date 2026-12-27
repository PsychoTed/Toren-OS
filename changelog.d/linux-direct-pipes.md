### Linux programs: two programs that talk to each other share memory for it

- Two Linux programs that talk much through a pipe now share memory for it and wake each other, instead of sending every request through the service for programs. A key in Wine's Notepad shows after 0.7 s in QEMU instead of 1.7 s. Programs that have locked themselves in, as Chromium's pages, never get it. ([ADR-0069](docs/adr/0069-two-programs-share-memory-for-a-pipe.md))
