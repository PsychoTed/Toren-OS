### GUI: display scale (`display.scale`)

- New setting `display.scale` = `auto` (default) or 100, 125, 150, 175, 200 percent, set with
  `settings set display.scale 125`. Read when the desktop starts: a change applies the next time
  the desktop starts (a live change is a follow-up).
- `auto` picks the scale from the panel's pixel density when its EDID reports a size (a 10.6-inch
  1080p tablet such as the Surface Pro 2 gets 125 %), and from the resolution otherwise or for
  screens wider than 100 cm (a 4K television gets 200 %).
- Kernel ABI 0.34: `display_info` reports the panel's width and height in centimetres from EDID
  (bytes 19 and 20, 0 when unknown).
- The compositor lays out its desktop, menus, title bars and windows in logical pixels (ADR-0033
  section 8) and draws them scaled, with 20, 24 and 32 pixel bitmap text; icons scale by nearest
  neighbour. Window buffers and the wallpaper stay physical.
- GUI protocol 11: `Configure` carries the scale. Toolkit apps lay out, hit-test and report
  semantics in logical pixels and paint at the scale; the terminal scales its character cells.
- New QEMU checks: `check-gui-control.py --test-scale 150` and `check-calculator.py --scale 125`.
- Size: the extra bitmap sizes add about 114 KiB to `gui-control-server` and 171 KiB to `terminal`
  (user space, not the kernel).
