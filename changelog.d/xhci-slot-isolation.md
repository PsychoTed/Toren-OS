### xHCI slot isolation

- Check port readiness before interrupt endpoint recovery and limit each
  slot to three attempts per ten-second window (DOS-146).
- Cap the enabled device slots by the DMA quota remaining after scratchpad
  allocation (DOS-147).
- Preserve DMA for quarantined slots after failed retirement, and keep
  receiving reports from other slots after local failures (DOS-148).
