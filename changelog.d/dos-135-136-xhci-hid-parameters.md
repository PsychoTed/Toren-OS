### xHCI HID endpoint parameters

- Report mismatched interface endpoint counts and continue parsing
  structurally valid endpoint descriptors (DOS-135).
- Test populated USB enumeration both from the normal EP0 dequeue and
  across the Link TRB (DOS-136).
- Convert interrupt polling intervals to the xHCI endpoint-context encoding
  and mask the packet-size field before selecting a boot HID endpoint.
