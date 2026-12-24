### Language and keyboard before the unlock prompt, with Secure Boot too (#324)

- A disk from an ISO with a key now uses the language, the keyboard layout and the clock setting from `toren/boot.conf` before it is unlocked. `boot/selector` hands
  the file to the kernel in a UEFI configuration table. Not tried on a real computer.
- The file is not signed, so the kernel takes only values that it knows from it, on every disk: `lang`, `keymap` and `time = "off"`. An unknown language is
  no longer passed on to the shell.
