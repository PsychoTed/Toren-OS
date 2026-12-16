### Docs: AHCI driver plan

- docs/STORAGE_DRIVERS.md plans an own minimal user-space AHCI driver on the ADR-0026 capabilities:
  BIOS/OS handoff, port bring-up, IDENTIFY and READ/WRITE DMA EXT, polling first then MSI/MSI-X,
  32-bit DMA unless the controller supports 64-bit addressing.
- `ahci-driver` and `ax-driver-block` are reference only (their DMA model clashes with the DMA capability).
- Legacy IDE is deferred and opt-in; a controller in IDE or RAID mode gets a hint to switch to AHCI,
  with a warning about existing Windows installations.
