### xHCI DMA retirement reset

- Reclaim pinned xHCI backing after verified PCIe transaction drain and
  controller reset on systems without firmware-described DMA translation.
- Verify that a PCIe drain timeout leaves the backing pinned and reports
  the drain failure in orphaned DMA accounting (DOS-101 follow-up).
