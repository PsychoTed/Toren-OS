### Kernel boot
- DOS-042: Select a validated Intel CPUID, ACPI PM timer, HPET or PIT reference for x86 timer calibration. Stop at boot when no reliable source is available.
- Report the chosen source and measured frequencies, and exercise the source selection with multiple QEMU CPU models and forced-reference boot cases.
