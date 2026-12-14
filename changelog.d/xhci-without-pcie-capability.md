### xHCI without a PCIe capability

- Permit bus mastering when a valid conventional PCI capability list
  has no PCIe control register. Retire direct DMA through a verified
  xHCI reset and bus-master-off checks without reading a TP register.
- List xHCI PCI capabilities in the USB keyboard boot probe.
- Recognize unprogrammed BAR type bits without masking a 64-bit BAR's
  upper address word, and test the LPC/ISA read-only path (DOS-162–163).
