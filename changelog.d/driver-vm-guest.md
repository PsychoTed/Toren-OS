### The driver VM's Linux guest, tried in plain QEMU

- New `tools/driver-vm`: configuration, init program and build scripts for the small Linux guest that will bring
  network drivers to Toren ([docs/DRIVER_VM.md](../docs/DRIVER_VM.md)). Linux is downloaded unmodified, no Linux code
  is in the repository.
- `try.sh` boots it in QEMU and runs the protocol code of `net-service` through it: address by DHCP, 20 pings.
- `try-usb.sh` does the same with a USB network adapter whose transfers are forwarded into the guest, without a PCI
  bus and without an IOMMU. The adapter is imitated; no real device has been tried.
- The plan now says what the guest needs from Toren, with measured sizes: about 4.5 MB for Wi-Fi on USB. Toren
  cannot start the guest yet.
