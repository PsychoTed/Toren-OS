### ACPI: firmware NVS values for `acpi-server` (ADR-0035 stage 2)
- Kernel: copies every ACPI NVS memory range at boot (up to 4 MiB) and grants the copy
  read-only to `acpi-server` as `acpi-nvs`; the server's arguments are now both lengths.
- `acpi-server` answers AML SystemMemory reads inside those ranges from the copy, so `_STA`
  and `_CRS` values that firmware keeps in NVS (I2C addresses, device enables) are real instead
  of guessed. All other hardware access is still not performed; the report counts both.
