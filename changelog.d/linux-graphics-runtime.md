### Proton draws with the graphics card

- Windows programs that use Direct3D send their drawing to the graphics guest, when there is one, and the finished pictures go to their windows without a copy of the
  program's. Tried in QEMU with test programs for Direct3D 11 and 12, where the guest itself draws with the processor; no real card and no real game yet. No released image has
  the guest, and without it everything is as before.
