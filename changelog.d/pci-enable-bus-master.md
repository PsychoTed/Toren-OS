### Explicit xHCI bus mastering

- Add ABI 0.17 PCIe xHCI bus master activation for live driver assignments
  with committed direct DMA buffers and verified No Snoop disabled.
- Reset the halted PCIe controller during handoff before exposing registers
  to the driver. Serialize activation with retirement and verify Command
  readback.
