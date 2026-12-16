# Hardware compatibility

Machines Toren OS has been run on, and what worked. Toren OS is an early
prototype: an entry here means "someone tried it", not "supported".
`?` means not tested or not recorded. Nothing below is guessed; add a row
only from a real run.

## Results

| Machine | CPU (generation) | Chipset / platform | Firmware | Boot | Keyboard / mouse | Storage (controller + result) | GUI | Hypervisor | Date + Toren commit/version | Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| Asus mini PC | Intel i5-7200U (Kaby Lake) | ? | UEFI | OK (USB stick) | USB keyboard + mouse OK | AHCI, SanDisk SD8SBAT128G1002 119 GiB: read + GPT OK (PR #322) | Desktop + launcher + terminal OK | ? | 2026-12-16, main after PR #322 | High-speed USB stick needs one retry each boot ([DOS-166, #271](https://github.com/PsychoTed/Toren-OS/issues/271)). VT-x + EPT + VT-d per Intel ARK; VT-d BIOS option not checked. |
| Lenovo ThinkPad | Intel i5-3230M (Ivy Bridge) | ? | ? | ? | ? | ? | ? | Tests pass under KVM nested on Linux Mint host (Intel VT-x) | 2026-12-13, ? | CPU has no VT-d, so no device passthrough. Results: [HYPERVISOR\_TEST\_RESULTS](HYPERVISOR_TEST_RESULTS.md). |
| AMD laptop | AMD E2-9000e | ? | ? | ? | ? | ? | ? | Tests pass (SVM + NPT) under KVM | 2026-12-13, ? | IBPB + RSB fill mitigation verified via KVM. |
| Desktop PC (John) | AMD Ryzen 7 5700X3D (Zen 3) | ? | ? | Boots to shell | ? | ? | ? | ? | ?, ? | |
| Work PC (John) | ? | ? | ? | ISO did not boot | ? | ? | ? | ? | 2026-12-16, ? | Details pending. |
| Microsoft Surface Pro 2 | Intel Core i5 (Haswell) | ? | UEFI only | Not tested | Type Cover (USB) not tested | ? | ? | ? | – | Planned install target. Secure Boot must be turned off. |

## How to report a machine

1. Boot the ISO from USB. Start with the **Toren OS** entry; if it fails,
   try **Toren OS (boot trace)** and the other boot trace entries
   (PCI off, BSP only, PS/2 off), and **Toren OS (USB off)**. For the
   desktop, use **Toren OS (GUI)**. Note which entries you tried.
2. Take a photo of the boot log, including the last lines before any
   hang or crash.
3. If you reach the shell, run `lsblk` and `security` and photograph
   the output.
4. Open an issue (or a PR against this file) with: machine model, CPU,
   firmware type (UEFI, BIOS or CSM) and Secure Boot state, the entries
   you tried, the photos, and the Toren commit or version (shown at boot).

**Your disks are safe.** The normal boot entries never write to a disk
that does not already hold a Toren TFS pool: such disks are only read
(identify, partition table). Toren never formats a disk on real hardware
without an explicit installer confirmation (see
[STORAGE\_DRIVERS](STORAGE_DRIVERS.md)).
