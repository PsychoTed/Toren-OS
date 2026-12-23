### The driver VM is in the ordinary image

- `make iso` fetches the published Linux guest, and the installer puts it on the disk too, so Wi-Fi cards on USB that it has firmware for work without a special image. `make DRIVER_VM=` leaves it out.
- The kernel feature `hypervisor` is on by default. The kernel grows from 616 to 672 KiB, and its hard limit from 640 to 768 KiB (decided by John).
- What Linux prints goes to the hardware log (`log hw`) and no longer to the screen, also what it printed before the log was turned on.
- A hostile guest can no longer keep a CPU busy for ever with an exception that follows itself (DOS-256).
