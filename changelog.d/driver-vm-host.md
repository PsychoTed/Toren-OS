### Driver VM: Linux boots in Toren
- New program `vm-host`: it loads the driver VM's Linux into a virtual machine and imitates a serial port and an I/O
  APIC. Linux 7.0 boots to our own program (`make test-driver-vm-emulated`). It is in no ordinary image yet, and brings no
  network yet ([docs/DRIVER_VM.md](../docs/DRIVER_VM.md)).
- The guest's initial RAM disk is built without root.
