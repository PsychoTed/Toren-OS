### Review finding DOS-237: ACPI NVS over 4 MiB

- The kernel copies up to 16 MiB of ACPI NVS for `acpi-server` (was 4 MiB) and prints a line for every range it could not copy. Before, a larger range was skipped without a message. The firmware variables in it then read as zero, and devices that depend on them, such as an I2C touchpad, looked absent.
- `acpi-server` lists the NVS ranges it got and the memory pages it had to guess, so a hardware test log shows this kind of fault.
- New self-test `acpi_nvs_select`, with the memory map of an Asus GL553VE.
