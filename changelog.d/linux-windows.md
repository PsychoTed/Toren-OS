### Linux programs: the first windows on Toren's desktop

- A graphical Linux program that is started with `linux` in the terminal window gets windows of its own on the desktop, with Toren's frame and a title that begins with "Linux: ". They can be moved, resized, maximized and closed. The mouse and the keyboard do not reach the program yet, and there can be four such windows at a time. Tested in QEMU with `weston-simple-shm`, `weston-flower` and a test program.
- A program can start with 24 capabilities instead of 16 (ABI 0.64).
