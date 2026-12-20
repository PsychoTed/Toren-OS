### Apps: the heap grows, so a maximized or full-screen game no longer stops (GUI-122)

- `toren-app`'s heap was a fixed 16 MiB. A window frame (width x height x 4) plus a canvas's own buffer did not fit at 1920x1080: maximize or F11 made Echo Grid and Halo Deal panic with `memory allocation of 7632000 bytes failed`. The heap now starts with 16 MiB at 0x4000_0000 and maps more pages after its top when an allocation does not fit, within the kernel's 64 MiB per-process budget.
- `apps/toren_qemu.py`: `Toren(iso, screen=(w, h))` sets the output size. `apps/check-halo-deal.py` checks F11 at 1920x1080.
