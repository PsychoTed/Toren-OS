### Kernel: say why the desktop has no wallpaper (GUI-080, part)
- New event `WALLPAPER_UNAVAILABLE` (12, warning) with a `reason` when an image that carries
  `wallpaper.png` still ends up with the solid background: decoder missing, module rejected,
  no memory, start failure, decoder timeout (2 s) or a failed decoder. `log` in the desktop's
  terminal now shows it; before, the reason went only to the hidden console.
- `make` warns when the wallpaper theme names no image (not when `WALLPAPER_PNG=` is set on the
  command line, as CI does).
