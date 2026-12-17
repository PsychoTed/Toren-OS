### USB: Touch Cover touchpad uses the mouse beside the keyboard
- xhci-driver: when a report-protocol device declares mice on several HID interfaces, a mouse on the
  keyboard's interface now wins over one found earlier on another interface. The Surface Touch
  Cover 2 (045e:07a7) declares an unused mouse (report ID 12) on interface 1 and sends its touchpad
  as report ID 2 on interface 2, next to the keyboard (ID 1); the driver picked the ID 12 mouse and
  left the real reports undecoded (seen on hardware with the PR 349 diagnostics).
- Mice that are found but not used are logged.
