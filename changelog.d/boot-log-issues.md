### "Log issues" in the start menu

- The third line of the start menu is for a computer where something goes wrong. It starts the shell, and the whole start is
  written to the USB stick as a text file by itself, with what the kernel and the drivers did with the hardware. `shutdown` and
  `reboot` write one more. It takes the place of "Toren OS (hardware log)" under "More".
- The ISO has an empty partition named `TOREN-LOGS` for it, 36 MiB, which every computer can read. It is there when the stick was
  written as an image (`dd`, Rufus in DD mode), and not when a tool copied the files. `log save` uses it too, so an ordinary stick
  with Toren no longer needs one of its own. The file is not encrypted, and Toren says so before it writes.
- The ISO no longer has the Apple partition map and the HFS+ tree that are meant for old Macs, which Toren was never tried on. They
  stood where a partition table of the usual size has its place, and Toren writes only beside such a table.
- A start that stops before the shell, or where USB does not work, still writes nothing: photograph the screen.
