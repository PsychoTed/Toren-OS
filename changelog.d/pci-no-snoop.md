### Verify xHCI DMA coherency

- Clear and verify PCIe Enable No Snoop during xHCI handoff after disabling
  bus mastering. Recheck the bit when granting direct DMA backing (DOS-106).
