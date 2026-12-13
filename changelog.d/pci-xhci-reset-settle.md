### xHCI reset and direct DMA follow-up

- Wait at least 1 ms after issuing HCRST before reading controller registers
  (DOS-102).
- Reclaim direct xHCI DMA backing after a verified reset even if firmware
  advertises an IOMMU. Exercise the one-failed-retirement quarantine bound
  and test with a DMAR table in QEMU (DOS-103).
