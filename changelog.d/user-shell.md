### Shell in user mode, step 1 (`shell=user`, ABI 0.27)

- New boot module `shell` (user/shell): the command shell as a user program,
  started by the kernel when the boot line has `shell=user` (boot entry
  "Toren OS (user-mode shell, preview)"). The kernel shell stays the default
  until the remaining steps land.
- It has the line editor (history, Tab completion, Ctrl+C, Ctrl+L), `help`,
  `clear`, `echo`, `history`, `ver`, `time`, `uptime`, `sleep`, `whoami`,
  `lang`, `exit`, the file commands `ls`, `cat`, `write`, `mkdir`, `rm` and
  `lsblk`, and `reboot`/`shutdown`. Commands that still need kernel-only
  information (`ps`, `mem`, `cap list`, ...) say so.
- File commands are the first use of `process_spawn` outside the self-test:
  the shell starts `tfs-client` from a boot-file image with a copy of its
  file-service capability (`KILL_ON_CLOSE`; Ctrl+C ends it). Keys typed
  while a command runs wait for the next line.
- The shell's English and Swedish texts live in the shell (user/shell/src/
  text.rs), the first step of taking i18n out of the kernel.
- New capability kind `console` (10) and syscalls `console_read` (39),
  `console_bind` (40) and `console_write` (41): console keys decoded with the
  keyboard layout, and output with SGR colours and screen clear only; other
  escapes and control characters are dropped. Only the kernel creates one.
- The kernel thread that ran the shell now only moves console keys to the
  user shell and starts it again when it ends; after three quick ends in a
  row it falls back to the kernel shell. It never parses a line.
- Kernel grants can now carry `TRANSFERABLE` (`programs::Grant::flags`); the
  file service's kernel-held sender is transferable so the shell's copy can
  be passed on. Every other grant keeps flags 0.
- libtoren: `console_*`, `process_spawn`, `process_status`, `process_kill`,
  `process_bind`.
- New QEMU case `user-shell` (release kernel): typed lines, file commands
  through spawned clients, Swedish help, history recall and Ctrl+C, and a
  clean `exit`.
- Release kernel 540 -> 556 KiB (over the soft 512 KiB limit, as before):
  the console capability, the supervisor and the `user-shell` test case.
  Removing the kernel shell and its i18n table (last step) is expected to
  save 70-80 KiB.
