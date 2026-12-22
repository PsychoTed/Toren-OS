### Linux programs: terminal settings in the library

- `toren-linux` answers `tcgetattr`, `tcsetattr` and `tcflush` when its host has a terminal, and a read can wait for a limited time (`VMIN` 0). Programs on Toren do not have a terminal yet.
