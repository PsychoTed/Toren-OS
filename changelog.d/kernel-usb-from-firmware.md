### USB controllers are taken from the firmware before the IOMMU is turned on

- The firmware could go on running a USB controller whose memory the IOMMU had just closed, and wait for it. That is likely why an HP laptop stood still for
  5.5 seconds at every start; it has not been tried there yet. Toren now takes USB 2 (EHCI) and USB 3 (xHCI) controllers over first, and the log says how long it took (DOS-382).
