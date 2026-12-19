### Hardware test: I2C touchpad drivers in the log (issue #334)
- `test=hwtest` starts `acpi-server` with the `i2c-hid-driver`s as a normal boot does, after the
  hardware report and before the summary, waits for their bring-up and gives the tester 10 s to
  touch the touchpad, so the `i2c-hid:` lines and first reports land in the saved log.
- When the kernel refuses an Intel LPSS I2C controller it now names the step (BAR inventory, BAR
  changed, capability list, power state D0, memory decode, controller registers) with the
  function's command/status and BAR0 values; AHCI shares the same printer. The first Asus GL504GV
  log only said `I2C assignment denied: Handoff` for 00:15.0 and 00:15.1. Release kernel 516 ->
  520 KiB (about 0.5 KiB of code crossing a page boundary).
