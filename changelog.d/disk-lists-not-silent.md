### Incomplete disk lists say so (DOS-242)
- An MBR disk whose chain of logical partitions is damaged, has more than 16, or has a second extended
  partition now gets a warning in the driver's log line, `lsblk`, `foreign list` and the installer. Before,
  the list was cut and looked complete.
- `nvme-driver` names the namespaces it does not use (it uses the first one).
