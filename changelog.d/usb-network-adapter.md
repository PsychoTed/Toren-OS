### USB network adapters in the USB driver

- `xhci-driver` finds network adapters that follow the standard CDC-ECM, also when the maker's own mode comes first,
  and moves frames between them and `net-service`. It never looks into a frame. **Not connected yet**: the kernel
  does not give the driver a way to `net-service`, so nothing changes on a running system. Tried in QEMU only.
- The USB driver limits the controller to one interrupt per 100 microseconds, and takes no new one while it is
  still working through the last. Heavy traffic could otherwise make the kernel shut the controller off, and the
  keyboard with it.
- `ping` no longer waits up to two timer ticks before it sends: 0.6 ms instead of 20 ms in QEMU.
