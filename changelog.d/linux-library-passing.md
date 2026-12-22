### Linux library: open files sent to other programs

- A Linux program can send open files to another one through a socket (`SCM_RIGHTS`), which gets them under its own numbers. Wine needs this: `wineserver` hands out every file that way.
- `docs/COMPATIBILITY.md` tells what a small Windows program in text mode needs from Wine and from Toren, measured with Wine 9, and has new times from the Asus mini PC: a thread starts and ends in 86 µs instead of 342 since memory comes on demand.
