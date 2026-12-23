### Logs in Settings

- The Settings app has a new page, **Logs**: it turns the hardware log on or off, and saves all the logs as a file on a USB stick with a partition named `TOREN-LOGS`, as `log save` does. The page says beforehand that a USB mouse and keyboard stop meanwhile and that the file is not encrypted, and afterwards what the file is called or why there is none.
- The choice is remembered: the new setting `system.hardware_log` applies now and after each start. `settings set system.hardware_log false` in the shell does the same, and `log hw off` still lasts until the next start ([ADR-0046](docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- The app cannot read the logs. It has one narrow right, to ask a log worker for these things, and gets a state, a file name or a reason back (ABI 0.62).
- Keys and mouse buttons that were held down when a log save took the USB driver away no longer stay down.
- Fixed: a disk could be missing after a start, and files went to RAM, when the USB driver started at the same moment as the disk's (DOS-260).
