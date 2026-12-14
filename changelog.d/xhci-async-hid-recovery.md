### Asynchronous xHCI input recovery

- Advance endpoint recovery and slot retirement through the common event
  loop while other slots continue receiving input reports.
- Exercise a timed-out mouse control request alongside active keyboard
  input in QEMU.
