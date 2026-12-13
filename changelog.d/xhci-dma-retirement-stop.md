### xHCI retirement before DMA

- Stop and verify the xHCI controller after revoking userspace MMIO and
  before releasing the PCI assignment. Disable bus mastering and quarantine
  the function if halt or Command readback cannot be confirmed.
- Exercise bounded controller retirement without repeating firmware
  handoff, including readiness and halt timeouts.
