### Hardware test: I2C touchpad drivers in the log (issue #334)
- `test=hwtest` starts `acpi-server` with the `i2c-hid-driver`s as a normal boot does, after the
  hardware report and before the summary, waits for their bring-up and gives the tester 10 s to
  touch the touchpad, so the `i2c-hid:` lines and first reports land in the saved log.
