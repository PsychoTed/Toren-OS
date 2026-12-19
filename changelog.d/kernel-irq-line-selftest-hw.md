### Kernel self-test `irq_line` passes on real hardware
- The test binds the last I/O APIC pin with no device behind it. On the Asus GL504 (GSI 119 on
  the Intel PCH) that pin reads as asserted when programmed active-low, so its real interrupt
  masked the pin between the test's writes and readbacks (`programmed=false acked=false`,
  hwtest 75/76). The test now keeps interrupts off on its core, which every binding targets;
  a real interrupt is delivered after the pin is unbound, to an empty slot. The kernel's
  `irq_line` itself was right: the touchpad ran on GSI 95 in the same log.
