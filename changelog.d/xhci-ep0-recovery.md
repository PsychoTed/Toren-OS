### USB boot HID control recovery

- Recover halted EP0 with Reset Endpoint and Set TR Dequeue Pointer. Skip
  interfaces that reject boot mode and report stalled readback as unverified
  (DOS-137).
- Request keyboard reports on change with SET_IDLE(0) and tolerate a
  recovered stall (DOS-138).
- Exercise real control stalls in the QEMU wrap fixture and unit-test HID
  request policy, context words and no-data transfers (DOS-139).
