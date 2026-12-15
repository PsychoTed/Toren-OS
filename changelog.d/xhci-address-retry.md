### xHCI: robust device addressing (DOS-164)

- Address devices in the Linux and Windows order on every port: Address
  Device with BSR=1, read the device descriptor header at address 0,
  then Address Device with SET_ADDRESS. Some devices do not answer a
  SET_ADDRESS that comes first.
- Address Device gets Linux's 5 s command timeout. A device that fails
  addressing is disabled, its port reset and the device tried again on a
  new slot, up to three times.
- A command timeout logs the command type, slot, USBSTS and whether its
  event sits in the ring without an interrupt; a failed port logs PORTSC.
- One port's enumeration error no longer ends the scan of the others, and
  Disable Slot after a timeout waits for the pending command abort.
- `xhci-driver-wrap` forces one SET_ADDRESS timeout and checks the retry.
