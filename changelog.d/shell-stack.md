### Fixed: the shell could end when it started an app
- The shell used all but some bytes of its 16 KiB stack when an app started, so that any change to it could make it fault. It has 64 KiB now.
