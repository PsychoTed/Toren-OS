### Console keypad, Num Lock and `keytest` (DOS-206)

- The text console decodes the numeric keypad, which it dropped before.
  Num Lock (on at boot, as in the GUI keymap) toggles it: on, the keypad
  types digits (`,` as decimal key with the Swedish layout) and `/ * - +`;
  off, keypad 8/2/4/6 are the arrows and 9/3 Page Up/Down, as on Windows
  and Linux. So scrollback works on keyboards whose only Page Up is on the
  keypad. Keypad Home/End/Insert/Delete have no console key yet, like the
  dedicated keys. The keyboard's Num Lock LED does not follow yet.
- Scrollback: Shift+Page Up/Down scroll as in the Linux console; plain
  Page Up/Down keep scrolling while no console program can read them.
- New shell command `keytest`: for 30 seconds (Ctrl+C stops) the kernel
  logs every key the text console gets (`ps2`/`usb`, set-1 code with
  `E0`, press/release, Num Lock, the console key) and the shell prints the
  record it receives, to find out what a laptop's keys send. Kernel ABI
  0.35: launcher op 9 `keytest`.
- The USB keyboard driver logs, once per key, a HID usage that has no
  set-1 code (`xhci-driver: key usage 0x.. has no console code`), so a
  key that never reaches the console shows up in the log.
- Self-test `console_scrollback` checks the keypad in both Num Lock
  states, Shift+Page Up and `keytest`; two new xhci-driver unit tests.
- Size: release kernel 516 -> 520 KiB (over the soft 512, under the hard
  640 KiB).
