### Kernel boot
- DOS-042: Select a validated Intel CPUID, ACPI PM timer, HPET or PIT reference for x86 timer calibration. Stop at boot when no reliable source is available.
- Report the chosen source and measured frequencies, and exercise the source selection with multiple QEMU CPU models and forced-reference boot cases.
- DOS-043: Require a four-sample quorum and use the median, with a separate PIT tolerance.
- DOS-044: Cross-check direct CPUID calibration against a working ACPI clock when available.
