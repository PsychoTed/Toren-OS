### Review finding DOS-182: block driver selftests wait for a late interrupt before the next command

- AHCI and virtio-blk drivers: a command can show complete before its posted MSI/MSI-X has been
  taken. In the selftest, which checks that every command's interrupt arrived, that interrupt is now
  collected with a bounded wait (100 ms) before the next command is issued. Before, it could land
  during the next command's wait and merge with that command's interrupt in the one notification bit,
  so the selftest saw one interrupt fewer than requests and failed intermittently (`ahci-driver`,
  `virtio-blk-driver`). Serving never waits: completions are read from the device's own state, and a
  late bit only causes one extra recheck. The selftest check is unchanged.
