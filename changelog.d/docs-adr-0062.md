### Docs: how the IOMMU will confine devices (ADR-0062, proposal)

- Design for letting a device reach only the memory its driver was given, on Intel and AMD, with interrupts checked too.
  Nothing is built yet: every machine still runs without this protection.
- `BOOT.md` says that Limine turns the IOMMU off before the kernel starts.
