### xHCI firmware handoff

- Verify xHCI BAR0, request firmware ownership transfer, and disable legacy
  SMIs before stopping the controller and clearing bus mastering (DOS-084).
- Deny assignment if register bounds, firmware ownership, halt, or PCI
  Command readback cannot be verified.
