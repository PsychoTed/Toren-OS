### Network: online through a USB adapter
- Toren gets online through a USB network adapter of the standard kind (CDC-ECM): plug it in, and `net` and `ping` work. It
  can be unplugged and plugged in again. So far only tried with QEMU's adapter, which the new QEMU case `usb-net` does in
  every CI run ([docs/NETWORK.md](../docs/NETWORK.md)).
- The kernel gives each USB driver its own right to offer a network card to `net-service`. The release kernel is
  556 KiB.
- Driver VM: the guest has a virtual network card that `vm-host` offers to `net-service` in the same way. It carries
  no traffic until the guest gets a USB device.
