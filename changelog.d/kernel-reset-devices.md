### Devices start from a known state

- USB controllers without a PCI Express capability, which is how Intel's chipsets show theirs, are now reset before
  their driver gets them. Until now they kept what the firmware had set (DOS-301, #1061).
- A PCI device that was left asleep is turned on before it is used. Before, only Intel's I2C controllers were.
- Intel's I2C controllers go through their reset, touchpads that sleep get a second try, and a memory card's power is
  turned off and on again before the card is used.
- New rule for drivers in CONTRIBUTING, with a table of what each driver does in docs/HARDWARE_PORTABILITY.md.
