### Driver VM: Toren online through a Linux driver
- The USB driver can hand one device to Linux in the driver VM. In QEMU a USB network adapter works this way: Linux's own
  driver runs it, and `net` and `ping` in Toren work through it, also after unplugging and plugging in again (new case
  `driver-vm-usb`, `make test-driver-vm-emulated`). Not tried with a real device yet, and the Surface's Wi-Fi also needs its
  firmware ([docs/DRIVER_VM.md](../docs/DRIVER_VM.md), "USB devices").
- A kernel with `hypervisor` starts the driver VM on an ordinary boot if the boot medium has a guest. The ordinary images have
  neither.
