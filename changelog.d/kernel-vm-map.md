### Kernel: memory that a virtual machine gets and gives back while it runs
- `vm_map` and `vm_unmap`: up to 16384 areas above 4 GiB, which the guest and the cards it has been lent reach. Taken back, an area is out of reach of the CPU and of
  every IOMMU before the call returns. Revoking an area's memory takes the area and leaves the guest running (ADR-0071, docs/ABI.md).
- For the graphics guest, whose programs are to share memory with the card. No program uses it yet.
