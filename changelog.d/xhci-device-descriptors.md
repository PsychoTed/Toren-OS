### xHCI device addressing and descriptors

- Address one ready root-port device at a time and read and validate its
  device descriptor using endpoint zero. Report the USB vendor and product
  IDs, and release the slot before reusing its DMA contexts and ring.
- Use the protocol capability's slot type and adjust the control endpoint
  packet size after reading the descriptor header when needed.
