### USB: report-protocol diagnostics (Surface Touch Cover touchpad)
- xhci-driver logs one line per HID interface of a device without a boot keyboard, listing its
  top-level application collections as `page:usage id=NN` (e.g. `000d:0005` = touch pad digitizer).
- The first 6 reports that neither the keyboard nor the mouse layout decodes are hex-dumped
  (32 bytes each), showing what a digitizer or vendor interface actually sends.
- Report descriptors are hex-dumped for every interface while no pointer has been found, not only
  for interfaces with no input at all.
