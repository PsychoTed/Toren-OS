### USB: report-protocol keyboards (Surface Touch Cover), xhci-driver stack headroom
- xhci-driver: devices without a boot-protocol keyboard (Surface Touch Cover 2, 045e:07a7) are
  now tried in report protocol: the driver reads each HID interface's report descriptor
  (GET_DESCRIPTOR 0x22) and uses the first keyboard input report it finds (modifier bitfield
  E0..E7 plus key array on page 7, with or without report IDs). New bounds-checked parser in
  `user/xhci-driver/src/report.rs` with unit tests and a deterministic fuzz test; reports of other
  IDs (touchpad, media keys) on the same endpoint are ignored.
- EP0 transaction errors (completion code 4) reset the endpoint and retry the descriptor request
  up to 3 times, like Linux `usb_get_descriptor`.
- Configurations over 1024 bytes (cameras, e.g. Surface LifeCam 045e:0794/0795) are logged with
  their size and skipped, instead of "invalid configuration wTotalLength".
- Diagnostics: hex dump of the configuration and report descriptors of HID devices without a
  boot keyboard; one line per controller with vendor:device, CAPLENGTH, DBOFF, RTSOFF, xECP and
  MaxPorts, and the offset rejected by "unsupported register offset" (DOS-187, #333).
- DOS-185 (#331): xhci-driver overflowed its 16 KiB stack on hotplug once code was added.
  `MAX_PORTS` 255 -> 64 (MaxPorts still validated up to 255; ports past 64 are not driven, as
  Linux limits root hubs to 31 ports each); `probe` frame 9.4 -> 1.9 KiB.
