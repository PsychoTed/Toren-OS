### xHCI driver: no lost interrupts after an early drain

- Fixed DOS-165: the driver could consume an event before the controller set
  Event Handler Busy for it. The interrupt that followed found an empty ring,
  EHB stayed set, and the interrupter never fired again, so the next command
  timed out (seen intermittently on an Intel Kaby Lake xHCI). The driver now
  clears EHB through ERDP whenever a drain ends, as Linux does after every
  interrupt.
- Command timeouts now log USBSTS, IMAN, CRCR, the command TRB, pending
  interrupt bits and how late the driver woke.
