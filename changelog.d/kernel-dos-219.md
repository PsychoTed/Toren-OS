### Review finding DOS-219

- Toren no longer stops with `tlb_shootdown_timeout` when nobody reads its serial port, as when a script pauses reading
  QEMU's output. Each byte waited in full for room, so a long line held a CPU for many seconds with interrupts off, and
  the others gave up on it. Now one byte waits and the rest are dropped until there is room again; the port then says how
  many were lost. The system log and the screen still have them, and the end of a panic still gets out.
- The same code now serves the serial ports of x86 and ARM.
