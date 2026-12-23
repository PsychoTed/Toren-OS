### Linux programs: parts of a window with pictures of their own

- `wl_subcompositor`: a Linux program can have parts in its window that it draws separately, also transparent ones, as many programs do for bars, overlays and video. Toren puts them together. Tested with `weston-subsurfaces` on Linux, and on Toren in QEMU with a test program.
