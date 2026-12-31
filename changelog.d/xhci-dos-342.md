### A USB network card comes back when the driver VM is started again (DOS-342)

- `xhci-driver` resets the port of the driver VM's device when that Linux has ended, or broke the protocol, also behind a
  hub. The next Linux gets a device that has just been plugged in, not one in the middle of the last one's work. A Surface
  Pro 2 had no Wi-Fi after such a restart until the computer was restarted. Whether the reset is enough for that card is
  not known yet: it keeps the firmware that the last Linux loaded, if it does as after a restart of a computer.
- New test case `driver-vm-restart-hub`, and `driver-vm-restart` checks the reset.
