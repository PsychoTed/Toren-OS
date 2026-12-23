### Fixed

- Toren can be installed on an NVMe disk from the real boot menu (DOS-263): the "Install Toren OS" entry did not load
  `nvme-driver`, so the installer found no disk. The install test cases now boot with exactly the programs of that
  entry; before, they loaded every program and hid it.
