### More graphical Linux programs start

- Programs with Qt start: `futex` can change one number and wake threads at two (`FUTEX_WAKE_OP`), which Qt's threads need. Programs with GTK 3 start without settings: `linux` tells programs with windows where the window server is in the way that GTK 3 and Qt look for it. FeatherPad and KeePassXC (Qt 5), Mousepad and Evince (GTK 3), GNOME's calculator and text editor (GTK 4) and mpv, unchanged from Ubuntu, were tried on Toren in QEMU. No kernel change.
- A lock that a thread held when it ended is released in one step, so a thread that starts to wait for it at that moment is not missed.
