### xHCI root-port discovery

- Scan the root ports advertised by the controller and report connected
  ports and their raw speed IDs. Test both an empty controller and devices
  on nonadjacent ports in QEMU.
- Require a recorded cycle transition in both rings before reporting that
  they wrapped (DOS-119).
