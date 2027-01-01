### Disks: larger requests, and the disk works while Toren decrypts

- Files are read and written with requests of up to 448 KiB on NVMe and virtio disks and 128 KiB on AHCI (SATA) disks, instead of 64 KiB. NVMe disks get up to seven commands at a time for one of them.
- When a file is read from start to end, the file service asks for the next part while it decrypts the last one. Writes go on in the background in the same way, and are finished before anything counts as saved.
- The kernel turned off a device that sent more than 256 interrupts in 10 ms. A very fast disk can reach that with short requests. Now the limit counts interrupts that the driver has not picked up, and all together can be 2,048.
