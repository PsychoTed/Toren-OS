### xHCI event handling and enumeration recovery

- Recheck PORTSC after acknowledging changes and dispatch Port Status
  Change through the same port state machine during command and transfer
  waits (DOS-127 and DOS-128).
- Give reset ports at least 10 ms to recover before addressing their
  devices (DOS-129).
- Log a failing device and continue once Disable Slot has completed.
  Drain late endpoint-zero transfer events during slot disable without
  treating them as port events (DOS-130).
