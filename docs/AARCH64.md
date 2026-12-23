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
| Several cores | works in QEMU, up to 8 (the limit of GICv2) |
| User mode, system calls, address space per process | works, same ABI ([ABI.md](ABI.md)) |
| Floating point and SIMD for programs | works |
| Programs | all but three run: the shell, file, settings and network services, the desktop and the apps. `linux-runtime`, `vm-host` and the installer are x86-64 only |
| PCIe | works in QEMU: generic ECAM host, message interrupts through GICv2m. Not line interrupts |
| USB with keyboard, mouse and hubs | works in QEMU, with the same driver process as on x86-64 |
| Storage | the virtio, AHCI, NVMe and SD driver processes pass their tests; files on an SD card are there after a restart |
| Network | the Pi 5's port: `gem-driver`, tried in QEMU with the same controller, not yet on a Pi. In QEMU's `virt` also USB adapters |
| Clock | from the network ([ADR-0054](adr/0054-the-clock-from-the-network.md)); no driver for the Pi 5's own yet, which has no battery as delivered |
| Raspberry Pi 5 | starts to the prompt on all four cores (8 GB model). The desktop works, with a USB keyboard and mouse through RP1 |

## Run and test

`make run-arm` boots to the shell in a QEMU window with a USB keyboard and mouse. The terminal it was started from
is the serial port and works too. The desktop:
`make run-arm CMDLINE_ARM="lang=en keymap=us gui-desktop"`. `make test-arm` runs the cases of `tests/aarch64.sh`
([TESTING.md](TESTING.md)). `make user-arm` builds the programs into `build/arm-user`. Both need `qemu-system-arm`, `qemu-efi-aarch64`,
`mtools` and `gdisk`.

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
- **Cores** start through Limine and leave its tables and stacks before its memory is reclaimed. TPIDR_EL1 points
  to a core's own data. Interrupts between cores only wake an idle one and stop the others in a panic.
- **A panic cannot stop a core that masks interrupts.** x86-64 has the NMI for that. GICv2 has none for a kernel
  outside the secure world, so such a core stops when it waits for a lock or lets interrupts in again. One that
  loops for ever with interrupts masked goes on, and the panic report counts it as not stopped.
- **Memory order.** Arm reorders more than x86-64, and QEMU on an x86-64 computer hides that: a missing barrier
  passes every test here. The shared kernel code was read through for it (locks, scheduler, reference counts, lock-free
  tables); the proof has to come from real hardware.
- **User page tables** hang in TTBR0, the kernel's in TTBR1, so entering the kernel changes neither. A live entry
  is never replaced by another one directly: it is emptied and flushed first (break-before-make).
- **Pages shared until a write** ([ADR-0050](adr/0050-a-copy-of-a-process-shares-its-pages.md)) work as on x86-64, with
  one flush more: after a fault the CPU keeps the read-only entry, so the TLBs are flushed also when a page
  only becomes writable. `process_clone` itself is for Linux programs, which are x86-64 only.
- **Programs** are built for `aarch64-unknown-none`, whose ready-made `core` and `alloc` are not
  position-independent. `user/aarch64.ld` therefore puts their constant tables among the data that is made
  read-only after relocation. No text is relocated; `user/check-elf.py` checks that.

- **PCI** is one implementation for both architectures (`kernel/src/arch/pci*.rs`). What differs is behind
  `arch::msi` (address and number of a message interrupt) and `arch::pci_host` (where configuration space is). On
  aarch64 the host comes from the device tree. The kernel uses it only if it is `pci-host-ecam-generic`, says
  `dma-coherent`, and has the same addresses on both sides; otherwise it says why in the log and goes on without PCI.
- **Meltdown.** There is no page table isolation on aarch64. `security` reports a CPU that would need it, from
  `ID_AA64PFR0_EL1.CSV3` and Arm's list of older cores. Cortex-A76 does not.

## Next

1. **Raspberry Pi 5:** its own clock (RTC), the network port at 10 and 100 Mbit/s.
2. **Graphics** (V3D 7.1): a route is not chosen.
3. **Linux programs.** Toren runs x86-64 ones through a library of its own (`linux-runtime`). On the Pi they have to
   be aarch64 programs, and the library has to be ported first: it has x86-64 entry code and uses the x86-64 system
   call numbers, which differ on aarch64. x86-64 programs do not run on aarch64 without an emulator.

## Raspberry Pi 5: what is known

BCM2712: four Cortex-A76 (no pointer authentication or BTI), GIC-400 (a GICv2) at
`0x10_7fff9000`, a PL011 debug port at `0x10_7d001000` on its own three-pin connector, PSCI through `smc`. USB, Ethernet and
the GPIO header sit in the RP1 chip behind PCIe.

- **No serial adapter is at hand**, so nothing may fail before there is text on the screen. A serial port that never
  has room is given up after the first byte, so that it does not slow the boot down. The kernel already
  draws on the framebuffer the boot loader gives it, before its own page tables. Whatever starts the kernel must
  therefore supply one.
- **What starts the kernel** is U-Boot, as a UEFI for Limine; kernel, Limine and disk layout are the same as in
  QEMU. The Pi has no UEFI of its own. U-Boot has a picture on the Pi 5 since 2026.07 and knows both chip
  revisions (C1 and D0). The EDK2 port ([worproject/rpi5-uefi](https://github.com/worproject/rpi5-uefi)) is archived.
- **`tools/pi5-image.sh`** makes the card image. U-Boot (GPL-2.0-or-later) and the device trees come from their own
  projects and are not in this repository; whoever passes an image on has to follow their licences.
- **Checked without a Pi.** QEMU's Pi 3B runs the same U-Boot binary with the same card: it finds the picture
  and the card and starts Limine, which stops there because a Cortex-A53 has no VHE (a Cortex-A76 does). The same
  card starts to the shell in `virt` with U-Boot built for that. The kernel's device tree reader finds the serial port,
  the interrupt controller, the timer, PSCI and the cores in the Pi 5's own device trees.
- **What it took to get to the prompt (2026-12-23),** with a photo of the screen as the only trace:
  - The firmware gives 16-bit color whatever U-Boot asks for, unless `config.txt` says `framebuffer_depth=32`. U-Boot
    has no text in 16-bit color by default, and Toren's console needs 24 or 32.
  - Limine 11.4.1 turns on the E2H mode of EL2 with the MMU on. That changes how the page table registers are read, and
    the Pi stops there. So does `virt` with 8 GB. `tools/limine-el2-mmu-off.patch` turns the MMU off around it. Limine
    12.12.0 has the same fault. Until it is fixed there, the card needs a Limine built with the patch.
  - U-Boot maps the framebuffer cached and Limine keeps that, so what the kernel drew before its own page tables stayed
    in the cache. `arch::show_pixels` writes it out.
- **USB** (`arch/aarch64/rp1.rs`). With `pciex4_reset=0` the firmware leaves the PCIe link to RP1 up, so the kernel only
  checks its windows. Each of RP1's two xHCI controllers becomes a PCI function whose configuration space is a page of
  memory, and the ordinary driver process gets it. DMA memory is mapped uncached, and devices see it
  0x10_0000_0000 higher. In QEMU the
  same path runs with a stand-in controller; the RP1 part itself can only be tried on a Pi, where a keyboard and a mouse work.
- **Interrupts of RP1** go from its own MSI-X table through the BCM2712's message controller (MIP) to the GIC as
  160 + n. RP1 can raise each of them for a test, and the kernel does so at boot: only one that arrives is used
  (`RP1: interrupt ... arrives` in the log), otherwise the driver looks at every timer tick, 100 times a second.
- **The network port** (`arch/aarch64/rp1_net.rs`, `user/gem-driver`) is a Cadence GEM in RP1 with a separate port chip
  (BCM54213PE). The kernel sets the clock, releases the port chip's reset and takes the hardware address from the device tree.
  The driver process does the rest and offers a link to `net-service` ([NETWORK.md](NETWORK.md)). 1000 Mbit/s only so
  far: the slower speeds need another clock in RP1, and the log says so when the other end is slower.
- **The memory card** (`arch/aarch64/sd.rs`) is a standard SD host controller at a fixed address, so the same
  driver as for a card reader on PCI gets it ([STORAGE_DRIVERS.md](STORAGE_DRIVERS.md), "SD cards"). Its interrupt is
  a line, which the kernel sets to count rises.
- **Files on the card.** `tools/pi5-image.sh` makes two partitions: the boot files, marked as an EFI system
  partition, which Toren never writes, and one with a new, empty file system for files and settings. It is
  made on the build host because Toren never formats a real disk by itself. It is not encrypted: encryption comes
  with an installer for aarch64. **Writing a new image to the card replaces the files too.** To update only Toren, copy the
  new files over the old ones in the boot partition; the image has an old-style partition table beside the GPT, so
  that every computer shows it.
- **Random numbers** (`arch/aarch64/rng.rs`): the chip's RNG200 seeds the kernel's generator, as RDSEED does on x86-64.
