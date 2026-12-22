### Hardware data is never skipped silently (DOS-238)
- New rule in `CONTRIBUTING.md` and `docs/HARDWARE_PORTABILITY.md`: code that leaves out hardware or
  firmware data prints what was skipped, how much, and which limit or error stopped it. It follows from
  DOS-237, where a silently skipped ACPI range hid a touchpad.
- `xhci-driver` now says when it skips HID interfaces past its limit, a report descriptor it cannot
  read or decode, a keyboard or mouse whose report layout it does not support, a port without a known USB
  protocol, and device configurations it did not try.
- `acpi-server` names devices whose `_HID`, `_CID` or `_STA` could not be evaluated, and I2C HID devices
  past its limit.
- `hwinfo` prints a warning when CPU cores were not started or the PCI list is incomplete. A cut PCI list
  was shown as complete before.
