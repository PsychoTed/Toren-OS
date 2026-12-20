### Apps: Halo Deal's QEMU check waits for the app instead of sleeping (GUI-124)

- `apps/check-halo-deal.py` drove the pointer with fixed pauses and absolute moves and failed intermittently at the drag (CI and locally 2 of 3). It now uses `apps/toren_qemu.py`: it opens the window at the known content origin, drags by the semantic tree and waits for the tree after every step. The Apps menu launch stays covered by its F11 check at 1920x1080.
