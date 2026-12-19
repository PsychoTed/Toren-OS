### I2C touchpads: `i2c-hid-driver` on Intel LPSS controllers (issue #334, first step)
- Kernel: new PCI driver class for Intel LPSS I2C controllers (190 product ids and input clocks
  from Linux `intel-lpss-pci.c`). Before the grant the kernel brings the function to D0, turns
  memory decoding on (firmware often leaves both off), takes the controller out of LPSS reset,
  checks for a DesignWare core and stops it; retirement stops it again. The class gets no DMA
  pages, so bus mastering stays off.
- Kernel: at boot, with USB input on, every LPSS I2C controller on bus 0 gets an
  `i2c-hid-driver` with its controller, an `input-source` and the send side of a new `acpi`
  endpoint; `acpi-server` gets the receive side and the number of drivers (third argument).
- `acpi-server`: evaluates the HID-over-I2C `_DSM` (HID descriptor register), the controller's
  `_ADR` (Intel `I2C0`..`I2C3` names as fallback) and its `SSCN`/`FMCN`/`FPCN`/`HSCN` timings,
  prints them, and answers each driver's question (`user/acpi-protocol.rs`) before it exits.
  Corpus (39 Asus notebook dumps): `_DSM` found for 31 of 31 I2C HID devices.
- `i2c-hid-driver` (new): polled DesignWare I2C master, HID over I2C bring-up (HID descriptor,
  SET_POWER, RESET, report descriptor), then samples the input register (8 ms while reports come,
  40 ms when idle, as FreeBSD's `iichid` sampling mode) and feeds the touchpad's mouse collection
  to the pointer through the USB driver's HID report parser. No interrupt yet (the GSI or GPIO
  line needs a capability), no precision touchpad mode yet.
- Size: release kernel 512 -> 516 KiB (over the 512 KiB soft limit): +3.4 KiB code for the new
  driver class (power state, reset, retirement) and the start path, +0.6 KiB id table. A real
  hardware driver class cannot be smaller than its safe take-over and retirement steps.
