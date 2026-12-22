### ACPI: touchpads that firmware sets up in `_INI` (DOS-237)

- `acpi-server` runs the `_INI` methods of the devices on I2C buses and their parents before it reads them. Many laptops, such as the Asus GL753VD, fill in the touchpad's id, address and interrupt there; Toren saw only placeholders. What the methods write to firmware memory stays in the server's own copy, and nothing reaches the hardware. On 397 public laptop dumps, 223 now give an I2C device address, up from 125.
- Loops in firmware code give up after 1 s instead of 10, since no hardware answers here. A device address outside PCI's range no longer stops the interpreter.
- `acpi-server` lists Intel's I2C controllers and every device on them, also those without an I2C HID id, with id, status and resources. `i2c-hid-driver` says so when firmware gives its controller no device. A hardware test log then shows why a touchpad was not started (Asus GL753VD, issue #718).
- The report also names the I/O ports and PCI registers whose reads were guessed.
- The hardware test image builds again: its boot partition is 128 MiB (was 64 MiB, which the test files had outgrown).
