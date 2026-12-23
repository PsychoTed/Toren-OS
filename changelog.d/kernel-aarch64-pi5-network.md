### aarch64: the Raspberry Pi 5's network port and interrupts
- `gem-driver`: a user-mode driver for the wired port (a Cadence GEM in the RP1 chip), 1000 Mbit/s so far. The kernel
  sets the port's clock, resets its chip and gives the driver the machine's own hardware address.
- USB and the network port on the Pi 5 use real interrupts instead of a look 100 times a second. Each is tried at boot, and
  one that does not arrive falls back to looking.
