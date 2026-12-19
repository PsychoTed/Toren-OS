### ACPI: AML interpreter in user space (`acpi-server`, ADR-0035)
- New user program `acpi-server` runs the firmware's AML (DSDT and SSDTs) with the vendored `acpi`
  7.0.0-pre2 crate, finds devices and their `_HID`/`_CID`/`_STA`, and reports I2C HID devices
  (touchpads, touchscreens: `PNP0C50`/`ACPI0C50`) with I2C controller, address and interrupt
  (issue #334, step 1). No firmware code reaches hardware yet: such accesses are counted and
  answered as absent hardware.
- Kernel: copies the AML tables into a memory object before ACPI memory is reclaimed and grants it
  read-only to `acpi-server`, which starts once at boot. New self-test `acpi_server` (74).
  The kernel grows by ~4 KiB (snapshot and launcher); it was already over the 512 KiB soft
  limit. The interpreter itself (~300 KiB) stays in user space, which is the point of ADR-0035.
- `tools/acpi-corpus.sh` runs the scan over the public linuxhw/ACPI dumps: 397 laptops, convertibles
  and tablets; the I2C HID device is found on all 280 that have one.
