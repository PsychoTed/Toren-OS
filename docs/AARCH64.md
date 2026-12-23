# aarch64

The port to 64-bit Arm: first QEMU's `virt` machine, then the Raspberry Pi 5 (roadmap 0.10). It runs beside the
x86-64 work and is not part of the 0.5 goal.

## Status

| Part | State |
|---|---|
| Boot through Limine (UEFI), in EL1 or EL2 | works in QEMU |
| Device tree: serial port, interrupt controller, timer, PSCI | works |
| Page tables, W^X, KASLR, guard pages | works, same rules as [MEMORY.md](MEMORY.md) |
| Interrupts (GICv2), generic timer, scheduler, kernel threads | works |
| Text on the framebuffer, serial console with keys | works |
| Power off, restart (PSCI) | works |
| Several cores | not yet: the others stay in the boot loader |
| User mode, system calls, address space per process | works, same ABI ([ABI.md](ABI.md)) |
| Floating point and SIMD for programs | works |
| Programs | all but three run: the shell, file, settings and network services, the desktop and the apps. `linux-runtime`, `vm-host` and the installer are x86-64 only |
| Keyboard and mouse | not yet: the shell is used over the serial port, the desktop can only be looked at |
| Real-time clock | not yet: `date` has no reading |
| PCIe, USB, storage | not yet |
| Raspberry Pi 5 | never tried |

## Run and test

`make run-arm` boots to the shell in a QEMU window; type in the terminal it was started from. The desktop:
`make run-arm CMDLINE_ARM="lang=en keymap=us gui-desktop"`. `make test-arm` runs the cases of `tests/aarch64.sh`
([TESTING.md](TESTING.md)). `make user-arm` builds the programs into `build/arm-user`. Both need `qemu-system-arm`, `qemu-efi-aarch64` and `mtools`.

QEMU has no Raspberry Pi 5 (its newest model is the Pi 4B), so the machine is `virt` made as similar as it can be:
Cortex-A76, GICv2, device tree and no ACPI.

## Choices

- **Exception level.** Limine enters in EL2 with VHE when the firmware leaves the CPU there, and in EL1 otherwise
  (never in EL2 without VHE). The kernel stays where it is: with VHE the EL1 register names lead to EL2's, so the
  code is the same. The timer is the exception: the virtual one in EL1, the physical one in EL2, because the
  interrupt of EL2's virtual timer is missing in older device trees and in QEMU 8.2. Staying in EL2 keeps the door
  open for a driver VM ([ADR-0022](adr/0022-driver-strategy.md)).
- **Limine base revision 6** on aarch64 (3 on x86-64): Limine 11 accepts nothing older there.
- **Page tables** from the start are the kernel's own. Kernel memory is never both writable and executable, and WXN
  makes the CPU refuse to run writable pages whatever the tables say.
- **Stack overflow.** Arm has no IST. The fault entry asks the MMU whether the stack can be written (`AT S1E1W`)
  before it uses it, and otherwise switches to a stack of its own.
- **Soft float.** The kernel is built for `aarch64-unknown-none-softfloat` and leaves the FPU off for itself.
- **TLB maintenance** is broadcast by the hardware (`TLBI ...IS`); no interrupts between cores are needed for it.

- **User page tables** hang in TTBR0, the kernel's in TTBR1, so entering the kernel changes neither. A live entry
  is never replaced by another one directly: it is emptied and flushed first (break-before-make).
- **Pages shared until a write** ([ADR-0050](adr/0050-a-copy-of-a-process-shares-its-pages.md)) work as on x86-64, with
  one flush more: after a fault the CPU keeps the read-only entry, so the TLBs are flushed also when a page
  only becomes writable. `process_clone` itself is for Linux programs, which are x86-64 only.
- **Programs** are built for `aarch64-unknown-none`, whose ready-made `core` and `alloc` are not
  position-independent. `user/aarch64.ld` therefore puts their constant tables among the data that is made
  read-only after relocation. No text is relocated; `user/check-elf.py` checks that.

## Next

1. **Several cores**, then PCIe with virtio devices in QEMU.
2. **Raspberry Pi 5**, with the monitor as the only debug output: see below.
3. **Graphics** (V3D 7.1): a route is not chosen.

## Raspberry Pi 5: what is known

Read from sources, not tried. BCM2712: four Cortex-A76 (no pointer authentication or BTI), GIC-400 (a GICv2) at
`0x10_7fff9000`, a PL011 debug port at `0x10_7d001000` on its own three-pin connector, PSCI through `smc`. USB, Ethernet and
the GPIO header sit in the RP1 chip behind PCIe.

- **No serial adapter is at hand**, so nothing may fail before there is text on the screen. The kernel already
  draws on the framebuffer the boot loader gives it, before its own page tables. Whatever starts the kernel must
  therefore supply one.
- **What starts the kernel** is open. The Pi has no UEFI of its own. Candidates: an EDK2 port
  ([worproject/rpi5-uefi](https://github.com/worproject/rpi5-uefi), archived; there are forks for newer boards),
  U-Boot's UEFI, or a small boot shim of our own started directly by the Pi's firmware. With the first two the
  image is the same as in QEMU.
