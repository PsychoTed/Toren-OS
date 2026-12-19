### I2C touchpads read on their interrupt line (issue #334)
- Kernel, ABI 0.36: new syscall 45 `irq_line`. A driver holding MAP on an Intel LPSS I2C
  assignment binds the I/O APIC pin that ACPI `_CRS` gives a device on its bus (op 1, with the
  trigger mode and polarity from the descriptor), acks it after reading the device (op 2) and
  unbinds it (op 3); retirement unbinds too. The kernel refuses ISA lines (GSI 0-15 and MADT
  override targets), pins no I/O APIC has, a second line per controller and a pin already
  bound. Level lines are masked when they fire and unmasked by the ack. More than 64
  interrupts in one tick mask the pin for good. Four vectors (72-75). See docs/ABI.md,
  "Interrupt lines".
- Kernel: every I/O APIC in the MADT is mapped (up to four, pin count from IOAPICVER), not just
  the first, so GSIs on a second chip (common on AMD) can be routed. ISA routing (keyboard,
  mouse, serial) goes through the same locked path.
- Kernel self-test `irq_line` (76 self-tests): bind, refusals, delivery, level masking and ack,
  storm cut-off and unbind on a real I/O APIC pin (GSI 23 on QEMU q35).
- `i2c-hid-driver`: when firmware describes the touchpad's interrupt as an I/O APIC pin (Asus
  GL504: GSI 95), the driver reads the device when it fires instead of sampling every 8-40 ms,
  plus one watchdog read per 250 ms. Reports read on an interrupt are applied even when they
  repeat (sampling must drop repeats). If the line turns out not to work (32 interrupts in a
  row with nothing to read, or 3 watchdog reads that find new input with no interrupt in
  between, or a storm), the driver unbinds it and samples as before, so a wrong `_CRS` costs
  power, not the touchpad. `GpioInt` lines are still sampled (they need a GPIO driver).
- Size: release kernel unchanged at 524 KiB (page-rounded).
