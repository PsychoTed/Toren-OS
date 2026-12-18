### Kernel: pseudo-consoles for the terminal window (ABI 0.33)

- New capability kind 13 `console-host` and syscall 44 `console_host` (input, output, bind). A
  terminal window drives a shell on its own pseudo-console: it types keys and reads the shell's
  output (16 KiB queue, writers wait while it is full, whole UTF-8 characters only).
- The session launcher starts the `terminal` module, when the ISO has it, with a shell on a new
  pseudo-console that has the same capabilities as the screen's shell (decided by John: same
  person, same rights). Without the module nothing changes.
- Programs the kernel starts on a pseudo-console, and every program they spawn, write their
  `debug_write` text to it (`Process::tty`) instead of the screen.
- Closing the window's last `console-host` capability kills its shell; when the shell has ended
  the window reads `PEER_DEAD` after the last output.
- `test=user_shell` checks the pseudo-console without a shell (keys, UTF-8 boundaries, binding,
  hangup) and with one (echo, a child's output, `cap list`, `exit`, hangup kills, nothing on the
  screen).
- Size: release kernel 520 -> 540 KiB (page-rounded; about 6 KiB of it is the new release-kernel
  test in `test=user_shell`). Above the soft limit of 512 KiB, which main already was; hard limit
  640 KiB unchanged.
