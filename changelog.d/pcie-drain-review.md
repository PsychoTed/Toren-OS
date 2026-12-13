### PCIe retirement follow-up

- Test deferred retirement after a driver fault, including reservation
  retention, timeout quarantine and worker stack allocation failure (DOS-097).
- Identify the device by PCI address in drain errors and mark orphaned
  DMA accounting as planned (DOS-098).
