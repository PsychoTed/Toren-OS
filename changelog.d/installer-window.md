### Installer: a window that installs Toren (ABI `app-setup`)

- The boot entry "Install Toren OS" starts the desktop with a window that asks step by step: language, keyboard and city, the disk with the names
  of the volumes on it, Toren's place and size, the password, the recovery key, and at last everything that will be created, erased and left alone.
  It is in English, Swedish, German and French; the installed system can be in English or Swedish.
- Toren goes beside what is there, on the whole disk, or where the person chooses in a table of the partitions, which can also be created, deleted and
  formatted there. What Toren leaves can become an exFAT partition that Windows and Linux use too.
- Nothing is written before the last button, and that one needs the code. Everything the text installer checks is checked again by the same installer
  (`user/installer`), which alone reaches the disks; the window only sends it one order (protocol 19, `user/toren-setup`).
- An installation goes on if the window is closed, and a new window shows how far it is.
- The time zone that was chosen is set in the installed system.
- "Install Toren OS (text)" is the installer with commands, as before.
