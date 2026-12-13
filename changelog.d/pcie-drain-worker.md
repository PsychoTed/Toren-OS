### Deferred PCIe transaction drain

- Hand off pending PCIe transactions to a sleeping retirement worker while
  retaining the device reservation. Specify system accounting for DMA pages
  still pinned after driver exit.
