### Windows: Steam's client gets windows that can be read

- Steam for Windows draws its windows in one process for another, which Wine can only do with X11. Toren now starts an X server of its own
  inside the app when the program is Steam or its installer (ADR-0077). Other Windows programs start as before.
- The X server (Xwayland and xwayland-satellite, `tools/x11`) is part of the image: 6 MB. `make iso X11=` leaves it out.
