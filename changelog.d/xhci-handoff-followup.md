### xHCI handoff register handling

- Remove temporary handoff mappings with TLB invalidation before driver
  assignment (DOS-087).
- Wait for controller readiness before writing USBCMD (DOS-088).
- Preserve reserved USBLEGCTLSTS fields, disable legacy SMI sources, and
  acknowledge pending SMI events (DOS-089).
- Warn and force-clear BIOS ownership on timeout. Continue to require
  verified controller halt and bus mastering disabled.
