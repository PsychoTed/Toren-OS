### USB input before storage drivers

- Schedule user-mode xHCI and HID input in 0.6. Bring up virtio-blk, read-only AHCI
  for the Surface, then read-only NVMe on the same driver ABI.
