### Roadmap: usable system first

- Reorder the roadmap toward a usable system: 0.5 "Usable" (boot menu, USB keyboard and mouse,
  compositor with a terminal window, TFS in RAM, target 2027-01-01), 0.6 own disk, 0.7 apps,
  0.8 secure update, 0.9 networking, 0.10 aarch64/Pi 5, 0.11 audio.
- List work already merged after 0.4 and the old 0.5/0.6 items that are still open.
- Redefine 0.5 "Usable": it requires TFS mounted from a real disk (block IPC to the storage driver,
  virtio-blk in QEMU, AHCI on real hardware) and a minimal desktop (background, panel with a clock,
  launcher, windows that can be moved, minimized and closed). Add a 0.5 checklist of delivered and
  remaining items. TFS on disk and AHCI move from 0.6 to 0.5; 0.6 keeps NVMe, MSI-X (DOS-168),
  encryption with recovery key, the Surface Pro 2 installation and the TFS release gate.
