### The driver VM starts again when Linux dies (ABI 0.86)

- When Linux in the driver VM or `vm-host` ends, the kernel starts it again, at most three times, and the USB adapter
  comes back by itself. Before, the network was gone until Toren restarted. A Wi-Fi network that is remembered is joined
  again; for any other, `wifi` says that Linux ended and that the network has to be named again.
- Toren no longer says that there is a network when the program behind it has ended: `net-service` and `xhci-driver` look
  every two seconds. For this `notify_signal` without bits answers whether anybody can still get the signal.
