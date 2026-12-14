### xHCI abort watchdog probe

- Exercise the abort watchdog in QEMU by advancing its clock and injecting
  the running bit. Verify command-ring restart and controller halt
  through the register path (DOS-153).
