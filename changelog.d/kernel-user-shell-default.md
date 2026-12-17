### Shell: the user-mode shell is the default; the kernel shell is gone
- Every boot entry starts the shell in user mode (`shell` boot module). The kernel shell
  (`kernel/src/shell.rs`, 1,735 lines) and the kernel's translation table (`kernel/src/i18n.rs`)
  are removed: Swedish now lives only in the user shell, and the kernel keeps its own messages
  (boot banner, panic screen, recovery screen, events) in English. `lang=` on the boot line is
  passed on to the shell unread. The boot option `shell=user` and the "user-mode shell, preview"
  entry are gone; the boot-trace and USB-keyboard-test entries now carry the `shell` module too.
- Recovery screen: if the shell cannot start, or fails (anything but `exit 0`) three times within
  10 s of starting, the kernel shows a screen that reads single keys, never a line: Enter starts the
  shell again, R restarts, S powers off. An ordinary `exit` just starts a fresh shell. The
  `user-shell` QEMU case checks the keys and a missing shell module reaching the screen twice.
- Fix: the shell's key queue held 64 keys, so a line longer than that pasted on the serial
  console lost its end (the GUI checks type such lines). Now 512 keys, two full lines.
- The motto, "Type 'help'" and the install-boot hint moved from the kernel banner into the
  shell's greeting, in the user's language.
- The test cases `pci_device`, `tfs_disk` (`hwinfo`), `poweroff` (`shutdown`) and `reboot` type
  their commands into the user shell; their checks in tests/run.sh are unchanged. The GUI boot
  entries start their session directly (same "Started process" lines).
- Dead code that only the kernel shell used is removed (PCI listing and `hwinfo` text, capability
  right/kind names, ELF error codes, event texts, self-test display names, keymap names).
- Size: release kernel 588 -> 504 KiB (text 423 -> 371, rodata 99 -> 75 KiB), under the 512 KiB
  soft budget again. No overflow, bounds or safety check was removed.
- Known cosmetic regression: output from a background program (`run ticker`) is no longer
  erased and redrawn around the prompt, as the kernel shell did; it already behaved so in the
  user-shell preview. Follow-up: let the user shell redraw its line.
