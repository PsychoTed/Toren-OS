### Kernel: 12 KiB smaller, with the same checks
- Two helpers for PCI setup (the walk through a device's capabilities, and opening its configuration page) were copied into every place that uses them, some twenty each. The kernel now has one copy of each. No check was removed, and nothing that runs often is affected.
