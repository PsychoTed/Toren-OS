### AHCI handoff on a sub-page ABAR (DOS-181)

- The kernel's own register accesses (AHCI handoff and HBA reset, the
  virtio status register, the MSI-X table) check a BAR smaller than a page
  as the one page that holds it. Before, the page-granular platform MMIO
  check refused a 2 KiB ABAR, so on Intel PCH SATA (Asus i5-7200U) the
  controller was denied with `Handoff` before the BIOS/OS handoff even ran,
  although DOS-176 had made the driver's own mapping possible. Register
  accesses still stay inside the BAR.
- A refused kernel register access logs the BAR, the page range and the
  rule; AHCI preparation logs the step that failed (inventory, MSI-X off,
  BIOS/OS handoff, bus master off, PCIe pending, HBA reset, No Snoop), and
  a forced BIOS/OS handoff logs the last BOHC value and the time waited.
- Release kernel +1.7 KiB of .text, which crosses a page: 520 KiB, over the
  soft limit (512) and under the hard limit (640). The growth is the
  diagnostics a real-hardware denial needs; the planned kernel size review
  after AHCI and the GUI covers it.
