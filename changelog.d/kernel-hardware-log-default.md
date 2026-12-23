### Hardware log on from the start

- The hardware log (`log hw`) is on in every boot for as long as Toren is in development, so it is there when something has gone wrong and `log save` always has it. `log hw off` turns it off until the next start. To be decided again before 1.0 ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- Nothing more is shown on the screen. The boot entry **Toren OS (hardware log)** still shows each line there.
- The first lines after the start stay in the system log and the hardware log however long the machine runs: a quarter of each log is for them. When lines after them are gone, `log system` and `log hw` say how many and where.
- What the driver VM's Linux prints no longer shows whole network addresses or USB serial numbers.
- An ordinary boot in QEMU takes no measurably longer time (median 1.41 s against 1.38, single boots 1.3-1.6), and the kernel's memory at rest does not change. The kernel's image grew by 4 KiB (672 with this change; soft limit 512, hard limit 768).
