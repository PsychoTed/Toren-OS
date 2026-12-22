### Logs saved on a USB stick

- New: `log save` writes the event log, the system log and the hardware log as one text file to the USB stick that has a partition named `TOREN-LOGS`. The stick image of the hardware test has one ([docs/HWTEST.md](docs/HWTEST.md)).
- Nothing else is written: no internal disk, no other partition of the stick, and nothing at all if two partitions have the name. The file is not encrypted, and the command says so ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- USB keyboards and mice stop for some seconds meanwhile and always come back, also if the stick is pulled out.
- A USB network adapter whose driver was started again gets its connection back. Before, the network service took the new driver for a second adapter and refused it.
- The hardware test looks at every USB stick for `TOREN-LOGS`, not only at the first one.
- ABI 0.59: launcher op 10.
- The kernel grew by 16 KiB, from 592 to 608 (soft limit 512, hard limit 640): the chain to the stick, which only the hardware test's kernel had, and the reading of the machine's name for the file. Its memory at rest does not change.
