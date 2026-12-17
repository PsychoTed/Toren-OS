### Power-off and restart through ACPI (#348, kernel part)

- `shutdown` (`poweroff`, `halt`) and `reboot` now run one ordered path
  (`kernel/src/power.rs`): the file service stops taking requests and
  answers the one it is working on (every answered write is already a
  committed and flushed TFS transaction, so the pool is left clean), then
  every user-space driver's device is retired (xHCI, virtio-blk, AHCI: DMA
  and interrupts off, `pci-drain` workers waited for), then the power goes.
  Retiring the Intel Panther Point / Lynx Point xHCI controllers hands
  their USB ports back to EHCI before S5, as before (DOS-124).
- Power-off uses ACPI S5: `PM1a_CNT`/`PM1b_CNT` (the 64-bit `X_` blocks
  first) from the FADT and `SLP_TYPa`/`SLP_TYPb` from `\_S5` in the DSDT
  (also the ACPI 1.0 one-integer form), `SLP_TYP` written before `SLP_EN`
  as ACPICA does; `SCI_EN` is set through `SMI_CMD` first if the firmware
  left it clear. Hardware-reduced ACPI uses `SLEEP_CONTROL_REG`. The fixed
  QEMU/Bochs/VirtualBox port writes are gone: they wrote to unknown ports
  on real hardware. Without S5 the CPU halts and says so. `_PTS` is not
  run (no AML interpreter).
- Restart tries, 100 ms apart: the ACPI reset register (`RESET_REG_SUP`),
  the 8042 (`0xFE` to `0x64`), the PCI reset port `0xCF9` (`0x02`, then
  `0x06`), and a triple fault. The console names each step.
- Tests: QEMU cases `poweroff-tfs` (first boot writes a file and runs
  `shutdown`, which must end QEMU with QMP reason `guest-shutdown`; the
  second boot mounts the pool and reads the file), `reboot` and
  `reboot-uefi` (QMP reason `guest-reset` through the ACPI reset register,
  never a later method); `tests/qmp_events.py` records QMP events. New
  self-test `acpi_power` (FADT power registers and `\_S5` AML parsing on
  hand-made tables), self-test count 68 -> 69.
- Size: release kernel 528 -> 536 KiB, still over the soft 512 KiB limit
  and under the hard 640 KiB limit. The growth is the FADT/DSDT parsing and
  the restart chain.
- ABI 0.24: syscall 35 `power(handle, action)` (1 power off, 2 restart)
  with a new capability kind `power` (7). The kernel gives it only to the
  desktop compositor (`session --desktop`), SEND only and not
  transferable, for its Apps menu and the SAK view (ADR-0025); a kernel
  thread runs the shutdown. `libtoren::power`. Self-test `power_cap`
  (only a `power` capability with SEND passes; it cannot be detached for
  transfer); self-test count 69 -> 70. The desktop buttons are GUI work
  (Codex). Size: release kernel 536 -> 540 KiB (new kind and syscall).
