### USB boot HID recovery coverage

- Disable the interrupt endpoint when boot protocol activation skips its
  interface (DOS-140).
- Exercise a stalled control IN request and unverified protocol readback
  in QEMU. Check Data TRB matching separately in a unit test (DOS-141).
- Retain a minimum of one Context Entry for EP0 when the last interrupt
  endpoint is removed (DOS-142).
