### Installer: encrypted or not; the prompt is no longer hidden under driver lines

- The installer's first question after the code is now "1 Encrypted (recommended) / 2 Not
  encrypted" (Enter = 1, decided by John 2026-12-18). Choice 2 warns once and installs an
  unencrypted TFS pool without the recovery key and password questions; encrypting it later
  means installing again. New QEMU case `install-plain` (install, then two boots from the disk
  alone that mount the pool without unlocking). `install-ahci` also types an unknown answer once.
- The boot warning for an unencrypted pool now reads "WARNING this disk is NOT encrypted: anyone
  with the disk can read it" (no longer "test install").
- Console: a log line (a driver's `debug_write`, a kernel message) that arrives while the shell's
  or installer's line is unfinished, for example right after the prompt, now goes on a line of its
  own above it, and the unfinished line is written again under it. Before, the USB driver's lines
  followed the prompt on the same line and the prompt only came back after Enter. The kept line
  (at most 256 bytes) is wiped at each line break; the serial log gets a line break only. Self-test
  `console_scrollback` checks it.
- Size: release kernel 548 -> 552 KiB (soft limit 512 was already exceeded on main; the kernel
  size review is planned after AHCI and GUI).
