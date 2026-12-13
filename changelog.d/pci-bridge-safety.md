### PCI bridge safety

- Leave host bridge decoding untouched during the boot BAR inventory
  (DOS-092).
- Lock the console while sizing PCI bridges as well as display functions
  (DOS-093).
- Validate the full xHCI BAR against every upstream PCI bridge window and
  verify that config-only assignment preserves bus mastering (DOS-094).
