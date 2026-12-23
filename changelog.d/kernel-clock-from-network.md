### The clock from the network
- Toren asks a time server when it comes online and every four to six hours, and sets the clock: the one that the network
  names, otherwise `time.cloudflare.com`. A machine without a clock of its own (Raspberry Pi 5) now knows the time.
- `time` says if the time is from the network, and a step of a second or more is a line in the log. A PC's own clock is
  not changed.
- `time=off` on the boot line or in `toren/boot.conf` turns it off. ADR-0054, ABI 0.63: `wall_clock_set` (58) and the
  `clock` capability, which only the network service gets.
