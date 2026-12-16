### Shell: `hwinfo` hardware report

- New shell command `hwinfo`: one screen with everything a hardware report
  needs (docs/HARDWARE.md): version and git commit, CPU brand string and
  CPUID family/model/stepping, cores, RAM, firmware type (Limine firmware
  type request), security tier, ACPI table count and IOMMU table, the
  storage, USB and display PCI functions with vendor:device and driver
  state, the screen, and the disk (`lsblk --short`). Labels are English in
  every locale, like `--json` keys.
- The kernel records the last driver start result per PCI function
  (denied with reason, start failed, serving, no disk, not ready), so
  `hwinfo` can say why a controller has no running driver.
- Secure Boot is not read (no UEFI runtime services); `hwinfo` says so.
- `security` shows the security tier (ADR-0026): always `Basic` for now,
  with the reason (`no IOMMU`, or `IOMMU found, not enforced yet`).
- The boot banner and `ver` show the commit (`make` passes `TOREN_COMMIT`
  from `git rev-parse --short=12 HEAD`; other builds show `unknown`).
- `tfs-client lsblk --short`: the disk line and a partition count only.
- Kernel size: 520 -> 524 KiB (default build; +3.8 KiB text, +1.2 KiB
  rodata measured with one codegen unit), still over the soft limit of
  512 KiB set for the driver work, under the hard limit of 640 KiB.
- A paging `dmesg` for the boot console was left out: it needs a console
  text ring buffer in the kernel; the event log (`log`) is unchanged.
- QEMU: `tfs-disk-ahci` (UEFI) and `tfs-disk-gpt-backup` (BIOS) check the
  report lines.
