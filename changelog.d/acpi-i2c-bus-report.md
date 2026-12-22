### ACPI: the report shows every I2C bus

- `acpi-server` lists Intel's I2C controllers and every device on them, also those without an I2C HID id, with id, status and resources. `i2c-hid-driver` says so when firmware gives its controller no device. A hardware test log then shows why a touchpad was not started (Asus GL753VD, issue #718).
- The report also names the I/O ports and PCI registers whose reads were guessed.
- The hardware test image builds again: its boot partition is 128 MiB (was 64 MiB, which the test files had outgrown).
