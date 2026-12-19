### USB 2.0 hubs

- The xHCI driver drives USB 2.0 hubs (hub class 9): it configures the
  hub's status change endpoint, reads the hub descriptor, tells the
  controller about the hub (Hub bit, Number of Ports, TT Think Time by
  Configure Endpoint; Hub bit only by Evaluate Context on xHCI 0.95, as
  Linux), powers the ports, then debounces (100 ms), resets and
  enumerates what is plugged in. Keyboards, mice and USB sticks behind
  a hub work, also in the hardware test (`storage` mode).
- Devices behind hubs get the route string and, for a low- or full-speed
  device below a high-speed hub, that hub's Transaction Translator (slot
  and port) in their Slot Context. At most five hubs in a chain and 15
  ports per hub, the limits of the route string.
- Hotplug behind hubs through the status change endpoint; a hub that is
  unplugged or fails takes the devices behind it along. A device that
  fails addressing gets its hub port reset and up to three tries, as on
  root ports.
- Not yet: the SuperSpeed side of USB 3 hubs (logged and skipped; their
  USB 2 side works), multi-TT. The QEMU hub is full speed, so the TT
  path is checked by unit tests only.
- Logs name devices behind hubs `hub port 5.3.2` (root port, then hub
  ports); devices on root ports keep `root port N`.
- An `ActiveSlot` is now stored in its slot table entry instead of being
  returned through every caller, and the hub state shares space with the
  HID report layouts: the driver's deepest stack path is 14.6 KiB of its
  16 KiB stack, down from 15.0 KiB.
- New QEMU case `usb-hub-shell`: keyboard behind a hub and mouse behind a
  second, nested hub type and click in the shell; the keyboard is
  unplugged and plugged back in behind the hub.
