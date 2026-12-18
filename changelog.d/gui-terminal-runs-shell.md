### GUI: the terminal window runs the shell

- New boot module `terminal`: a terminal emulator window for the user shell on its own
  pseudo-console (ABI 0.33). Same commands, history, colours and rights as the text console;
  the old window's own short command list is no longer used when the module is present.
- It honours what the console honours (SGR colours, `ESC [ 2 J`, `\n`, `\r`, tab, backspace),
  keeps 256 lines of scrollback (Page Up/Down) and follows the selected theme live; the
  shell's colours map to theme roles (ok, accent, warning, error, dim, bright).
- `exit` closes the window; closing the window ends its shell.
- The window polls the compositor every 16 ms while idle: the GUI protocol cannot yet wake a
  parked `WaitEvent` when the shell writes (follow-up).
- `check-gui-control.py`: terminal checks follow the shell's layout (greeting, then the prompt
  `toren:/> ` on the fourth row).
