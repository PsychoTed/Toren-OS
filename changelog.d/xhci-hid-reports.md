### USB boot HID report reception

- Receive repeated interrupt IN reports during the xHCI enumeration probe.
  Rearm accepted endpoints after completion and keep skipped endpoints idle.
- Send keyboard and mouse input through the QEMU monitor and require enough
  keyboard completions to cross the interrupt ring's Link TRB.
