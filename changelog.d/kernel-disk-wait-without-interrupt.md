### Disks without an interrupt no longer keep a processor busy

- A SATA, NVMe or SD controller that cannot send Toren an interrupt (the SATA controller of an HP 17-ak0xx, many SD card readers) was asked without a pause until each request was done, which took one processor for as long as the disk worked. The driver now sleeps an eighth of the time that it has waited between two looks. Measured in QEMU with a slow disk: 2,079 looks instead of 237,694 for the same reads, in the same time. The same goes for the waits while a disk or a card starts.
