### Review finding DOS-182: block drivers wait for a late interrupt before the next command

- AHCI and virtio-blk drivers: when a command shows complete before its (posted) MSI/MSI-X has
  been taken, the interrupt is now collected with a bounded wait (100 ms) before the next command is
  issued. Before, a late interrupt could land during the next command's wait and merge with that
  command's interrupt in the one notification bit, so the selftest saw one interrupt fewer than
  requests and failed intermittently (`ahci-driver`, `virtio-blk-driver`). The selftest check is
  unchanged; an interrupt that never comes is still counted missing.
