### GUI: wallpaper on 4K/8K screens and a window border (GUI-097, GUI-098)

- The kernel raises the page limit of a program it gives the screen by
  one full frame of the real screen, so the compositor's staging frame
  no longer eats the 64 MiB default at 4K (33 MB) or 8K (133 MB).
- The wallpaper is no longer kept as a pre-scaled full-screen copy: the
  compositor keeps the decoded image mapped and scales it straight into
  the damaged rows, with per-column tables computed once. Its memory no
  longer grows with the screen. At 4K the copy did not fit, so the
  desktop fell back to the solid colour (GUI-097, #516).
- Every non-full-screen window gets a 1 px compositor-drawn border on
  all sides, outside the client's pixels (ADR-0024). Apps that paint
  the desktop background colour no longer blend into it (GUI-098, #517).
- CI: QEMU checks that the wallpaper is drawn at 3840x2160 (BIOS) and
  7680x4320 (UEFI).
