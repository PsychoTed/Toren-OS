### Terminal: a resize without memory no longer freezes it (GUI-072)
- If the terminal gets no memory for its new size, it goes on in the old size and tries again four times
  a second. It used to stop drawing for good, and its window could not be moved.
### Desktop: the full-screen indicator comes back (GUI-163)
- While the pointer rests at the top edge of a full-screen window, the indicator shows again (ADR-0024).
  It also names the program, by the name Toren knows it by and not by its window title.
### Shell: `install` says where the installer is (DOS-231)
- In an ordinary boot `install` says to start from Toren's USB stick, instead of only `(NotSupported)`.
### USB: controllers with registers past 64 KiB (DOS-187)
- `xhci-driver` reaches registers in the first 1 MiB of a controller's memory, 64 KiB before. The USB-C
  controllers of some graphics cards need it. Not yet tried on such a card.
### USB sticks: files have a date (DOS-205)
- Files that Toren writes to FAT and exFAT have the date and time, in UTC. They were all dated 1980-01-01.
