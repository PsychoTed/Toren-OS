### USB boot HID activation

- Configure interrupt IN endpoints for boot keyboards and mice in the
  user-space xHCI probe. Select the device configuration and verify each
  selected interface's boot protocol before retiring the slot.
