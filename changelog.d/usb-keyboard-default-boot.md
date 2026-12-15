### USB keyboard in the default boot

- The default boot starts a persistent user-space xHCI driver for each
  controller. It feeds boot keyboard reports into the same input path as
  PS/2 (console, screen owner, secure attention key), repeats a held key
  like PS/2 typematic (500 ms, 10.9/s), releases held keys when a keyboard
  goes away, and enumerates devices plugged in after boot.
- New capability kind 6 `key-source` and syscall 32 `input_push`
  (ABI 0.19): whole set-1 key entries, all or none. Only the kernel's own
  keyboard drivers get the capability.
- `nousb` on the boot line (entry "Toren OS (USB off)") skips the driver.
- Boot menu timeout raised from 1 to 5 seconds.
- New QEMU case `usb-keyboard-shell`: no i8042, typing, key repeat and
  unplug/replug through the USB keyboard reach the console.
