### USB mouse in the input path

- The default-boot xHCI driver feeds boot mouse reports to the program
  that owns the screen: motion, left/right/middle buttons and the wheel
  byte boot mice may append. Several mice act as one pointer (a button is
  down while any mouse holds it), and an unplugged mouse releases its
  buttons.
- New syscall 33 `pointer_push` (ABI 0.20) and input axis 2 (wheel). The
  capability kind 6 is now named `input-source` (was `key-source`), and
  the driver's grant `input-source`.
- `usb-keyboard-shell` also moves and clicks a USB mouse while the test
  owns the screen.
