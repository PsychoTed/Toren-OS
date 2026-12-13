### xHCI interrupt routing follow-up

- Reject MSI destinations beyond the physical xAPIC unicast range (DOS-110).
- Mask and verify INTx before enabling MSI, and keep it masked at retirement
  (DOS-111).
- Suppress notifications from a storming route and retire the assignment in
  a kernel worker. Document Basic interrupt spoofing limits (DOS-112).
- Test invalid destinations, failed INTx masking, missing rights and
  retirement of an emulated storming route (DOS-113).
