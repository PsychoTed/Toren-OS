### USB: report-protocol relative mouse (Surface Touch Cover touchpad)
- xhci-driver: the report-descriptor parser (`user/xhci-driver/src/report.rs`) now also finds a
  relative mouse in a Generic Desktop Mouse application collection: buttons 1..3 (page 9, one
  bit each), relative X/Y of 2..16 bits (sign-extended, clamped to the boot range) and an optional
  wheel. Touchpads report through such a collection until the host switches them to multi-touch
  mode, which the driver never does. Absolute pointers (digitizers) are not used yet.
- Devices without a boot keyboard now search all HID interfaces for a keyboard and a mouse. A mouse
  on the keyboard's endpoint is told apart by report ID; one on its own interface gets its own
  receiver. Report-protocol endpoints get no SET_PROTOCOL, only SET_IDLE(0).
- Interfaces with neither input are hex-dumped, as before.
