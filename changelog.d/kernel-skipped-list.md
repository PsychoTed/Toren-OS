### Kernel: skipped hardware data is listed (DOS-239, DOS-240, ABI 0.50)
- ACPI tables, AML, I/O APICs, interrupt overrides and PCI segments that the kernel leaves out are
  printed in the boot log and shown as `Warning` lines by `hwinfo`. The hardware test counts them.
- A machine without a usable MCFG table (no PCI at all) now says so.
- CPUs listed as x2APIC entries are counted, and up to 64 ACPI table names are kept (was 32).
