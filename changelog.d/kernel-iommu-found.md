### Kernel: finds the IOMMUs and shows what they can do

- `hwinfo` lists each IOMMU (Intel VT-d or AMD-Vi) with the devices it stands in front of and what its registers say, and the memory that the firmware reserves for devices. This is step 1 of ADR-0062: nothing is written to an IOMMU, so none protects anything yet, and every computer stays at security tier Basic. Until now the kernel saw only that there was a table.
- Without an IOMMU `hwinfo` says so, and that it can be off in the firmware setup.
- An IOMMU table that is damaged, has too many entries or points at memory is reported as skipped, in the boot log and in `hwinfo`.
- A driver cannot be given the registers of an IOMMU.
- `sys_info` kind 17 (ABI 0.79).
- The kernel grows by 8 KiB, to 656 KiB, for the reader of the tables and the answer to `hwinfo`. Its RAM at idle is unchanged on a computer without an IOMMU.
