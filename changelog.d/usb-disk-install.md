### Install Toren on a USB disk

- New boot entries "Install Toren OS on a USB disk" and "Update Toren OS on a USB disk" (`disk=usb`): no driver is started for the disks
  inside the computer, so nothing in that start can read or write them. The installed system leaves them alone too (`disk = "usb"`
  in `toren/boot.conf`). With more than one USB disk besides the stick, none is used.
- `xhci-driver` serves a disk while the keyboard, mouse and network adapter on the same controller work. The disk has its own thread.
- USB disks over 2 TiB work (READ CAPACITY(16), READ(16), WRITE(16)), and a hard disk gets 15 seconds to spin up.
- Fixed: a USB device that the driver has no use for, connected behind a hub while Toren ran, could end the driver, and with it the keyboard:
  its stack was too small for a copy of the event queue.
- New case `install-by-hand-usb`: the whole installation and two starts, with three disks inside the computer that must stay the same byte for byte.
