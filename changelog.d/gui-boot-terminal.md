### Added

- Add a terminal and a demo window to the Toren OS (GUI) entry. The terminal runs file commands through the TFS service and supports line editing and scrollback.
- Exercise terminal keyboard input and verify the resulting file contents on the QEMU framebuffer.

### Fixed

- GUI-062: Start the GUI even when the file service is unavailable.
- GUI-063: Sanitize terminal output independently of font coverage.
- GUI-064: Cancel the input line on Ctrl+C and ignore other Ctrl combinations.
