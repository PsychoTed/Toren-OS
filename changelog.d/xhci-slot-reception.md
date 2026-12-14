### xHCI reception across device slots

- Give each device slot independent contexts, rings and DMA buffers. Route
  interrupt completions through a shared event loop that remains active after
  enumeration. The self-test uses an explicit time-limited receive mode.
- Recover interrupt stalls, babble and transaction errors through bounded
  endpoint recovery. Clear the USB endpoint halt on a stall (DOS-143).
- Accept bounded residual lengths on successful interrupt completions and
  ignore unrelated event types during reception (DOS-144 and DOS-145).
- Parse boot keyboard and mouse reports and discard keyboard error usages.
