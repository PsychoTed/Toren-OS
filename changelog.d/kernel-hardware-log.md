### Hardware log

- New: `log hw on` makes the kernel and the drivers for USB, SATA, NVMe and I2C touchpads tell step by step what they do with the hardware, `log hw` shows it and `log hw off` stops it. Off by default, and then it costs next to nothing.
- New boot entry **Toren OS (hardware log)**: the log is on from the start and its lines are shown on the screen too, for a machine whose USB keyboard does not work.
- What passes through a device is never in it: no keys, no network traffic, no disk contents ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- ABI 0.55: `hw_log` (55) and `sys_info` kind 15.
- The kernel grew by 8 KiB, from 584 to 592 (soft limit 512, hard limit 640). The 128 KiB of lines are taken when the log is turned on. The system log keeps 48 KiB of lines instead of 64, so the kernel's memory at rest stays at 1236 KiB (hard limit 1242).
