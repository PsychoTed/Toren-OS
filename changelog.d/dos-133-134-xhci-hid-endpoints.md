### xHCI boot HID endpoint discovery

- Copy the preceding TRB's CH bit to the EP0 Link TRB. Require a
  completed control transfer across an unchained link in the QEMU probe
  (DOS-133 and DOS-134).
- Validate descriptor boundaries and associate interrupt IN endpoints with
  boot HID interfaces in their default alternate setting. Report the
  interface number, endpoint address, packet size and polling interval.
