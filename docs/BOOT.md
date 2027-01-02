# Boot, updates and recovery

Status: design (planned for 0.8 "Secure update", [ROADMAP.md](ROADMAP.md)). Current Toren boots through Limine without
an enforced verified boot chain. Two slots, a start on trial and signed update files are built ([INSTALLER.md](INSTALLER.md)).
An ISO, and the disk that it installs, can be made for a computer with Secure Boot on ("Secure Boot" below).
The signature format is stated in [CRYPTO.md](CRYPTO.md), the guarantees in [SECURITY_MODEL.md](SECURITY_MODEL.md).

## The chain

```
Firmware (UEFI/BIOS or Pi 5's EEPROM)  ← outside our control
   │  verifies (if Secure Boot is on) with the firmware's keys (RSA-2048)
   ▼
Limine (signed with the owner's key)
   │  verifies the kernel's hash (BLAKE2B in limine.conf, configuration embedded in the signed binary)
   ▼
The kernel (signed: SLH-DSA-SHA2-256s + ML-DSA-87)
   │  verifies the system volume's root hash (signed identically)
   ▼
System volume, read-only, Merkle tree of SHA-384 (like dm-verity)
   ▼
Services and programs
```

The diagram describes the target chain. On x86 the firmware-to-loader link
requires UEFI Secure Boot with the selected trust keys. Legacy BIOS boot
provides no equivalent verification. The loader's expected kernel hash
must be covered by the signed loader image. The kernel signature provides
boot-time authentication only when a trusted earlier stage verifies it.
See [CRYPTO.md](CRYPTO.md#boot-and-update-trust-boundaries) for the role of
update signatures and TPM measurements.

## Secure Boot

Built 2026-12-24 (#324), tried in QEMU only. `make iso` with a key makes an ISO that starts with Secure Boot on, on a
computer whose firmware trusts that key's certificate:

```sh
make iso SECURE_BOOT_KEY=key.pem SECURE_BOOT_CERT=certificate.pem
```

`tools/secure_boot.py` writes the BLAKE2b hash of the kernel and of every program after its path in `limine.conf`, puts the hash of
`limine.conf` in Limine, and signs Limine. The firmware checks the signature, and Limine the hashes. So one changed byte in any of
these files stops the start. The hashes are checked with Secure Boot off and through BIOS too, but there nothing protects Limine itself.
Without a key the ISO is the same as before.

- **Never sign a Limine without the hash of its configuration.** With Secure Boot on, such a Limine starts any kernel from any
  `limine.conf` (tried). The signature would then be a way past Secure Boot on every computer that trusts the key. The tool cannot
  make one, and stops at every option in `limine.conf` that it does not know.
- **Limine 12 refuses every file without a hash** when Secure Boot is on and it has the hash of its configuration. All images, signed or
  not, have the same Limine, fixed by its SHA-256 (`LIMINE_SHA256` in the `Makefile`). `tools/secure_boot.py` signs that version and no other:
  whoever changes it reads first how the new one handles hashes.
- **An old signed ISO stays valid.** Nothing yet refuses a version with a known hole (see "Anti-rollback").
- **The key** is any RSA-2048 key with its certificate, which is what firmware in general accepts. Who keeps Toren's own is not
  decided. Toren has none, and no computer's firmware has been changed.

**An installed disk.** `limine.conf` in the first partition says which slot is the usual one, and is written on the machine. No hash made at
build time can cover it. So on a disk from an ISO with a key, the first program is not a Limine but Toren's own, `boot/selector` (decided by John,
2026-12-24):

- It reads only the first lines of that file, which can name slot A or B, and say that Windows is on the disk, and nothing else. The slots are the two partitions right after its own. The firmware loads that slot's Limine and checks
  its signature. That Limine is signed with the hash of its own `limine.conf`, as on the ISO.
- With one version on the disk it says nothing. With two, or Windows, it waits 3 seconds for a number, as the menu before it did. Windows is started
  through the computer's own list ([INSTALLER.md](INSTALLER.md), "Boot entry").
- If a slot is refused or missing, it says so and starts the other version after 10 seconds, if the menu has one.
- If the line cannot be read, it asks, and starts nothing by itself. A person who holds the computer can choose the older of the two
  versions by changing the line, but not start anything that is not signed.
- The file, its place and what the installer, `update` and the partition server write are as before. A disk made without a key still has
  Limine there, until the program has been tried on a real computer.

**Language, keyboard layout and clock.** `toren/boot.conf` in the first partition is written on the machine too, and Limine 12 refuses a module without a
hash. So the program hands the kernel the file's 512 bytes in a UEFI configuration table (`64520cbc-0a5c-4945-b2f4-5e965e715489`), without looking at them:

- Anyone who holds the computer can write the file. The kernel takes four settings from it, each from a fixed list: `lang` (`en`, `sv`, `de`, `fr`), `keymap` (`us`, `se`),
  `time` (`off`) and `cards` (`shielded`). It ignores the rest, so the file can never be a kernel argument. The same holds for the file as a boot module, on a disk without Secure Boot.
- The table's address comes from outside the kernel. The kernel (`kernel/src/boot_table.rs`) reads the firmware's tables only where the memory map says that a whole
  table lies in memory kept for the firmware. If not, or if there is no file, Toren starts with the defaults: English, US.
- The language and the keyboard layout on the boot line still win.

*Not there yet:* the program does not count failed starts (0.8).

**A shim signed by Microsoft** would make Toren start without anyone changing the keys in the firmware. As of December 2026: Microsoft signs with its
2023 certificate only, since the one from 2011 expired in June 2026, so a computer that never got the new certificate refuses it
([LWN](https://lwn.net/Articles/1079808/)). The [review](https://github.com/rhboot/shim-review) asks for a legal entity, protected keys and a kernel
that enforces lockdown, says that a boot loader other than GRUB or systemd-boot needs some convincing, and can take months. So own keys come first.

`make test-secure-boot` tests this ([TESTING.md](TESTING.md)).

## Verified system volume

- The system volume is read-only. Every block is verified against a Merkle tree on read. One changed bit
  gives a read error, not silent execution of modified code.
- **What it provides:** malicious code cannot persist *in the system volume* after reboot.
- **What it does not provide:** protection against malicious code in writable user data, configuration and autostart, or
  in firmware (see SECURITY_MODEL.md). Therefore autostart and configuration shall be few, visible and
  capability-controlled.

## A/B updates

Where the slots lie, who writes them and in which order this is built:
[ADR-0058](adr/0058-updates-without-erasing-the-disk.md).

- Two slots for the system (A and B). An update is written to the inactive slot and verified
  before being marked as next.
- If the new slot does not boot properly three times, the system automatically rolls back to the old one.
- "Boot properly" = the kernel and the critical services report healthy within a timeout. Exact
  definition is an open question.
- Staged rollout: the update source can release a version to a small percentage first (lesson from
  CrowdStrike 2024).

## Update metadata

[TUF](https://theupdateframework.github.io/specification/latest/) is a
candidate for repository metadata. Its root role defines trusted keys and
signature thresholds, targets metadata authenticates artifact hashes and
lengths, snapshot metadata binds consistent versions, and timestamp
metadata supplies a short-lived freshness check. A TUF client needs an
authentic initial root, persisted trusted metadata, and a trustworthy time
source for expiration checks. Recovery must account for unavailable time
and expired metadata before deployment. Adopting TUF with Toren's hybrid
signature policy requires checking Rust implementation support and specifying
how the post-quantum key types and signatures are encoded and verified.

Repository checks occur before an update is activated. Every boot still
checks the selected slot against its signed manifest and the local minimum
security version. For updates over the network, [ADR-0058](adr/0058-updates-without-erasing-the-disk.md) section 8 takes TUF's dated
"this is the latest" as one small signed record of our own, and not TUF as a whole.

## Versions: installed, confirmed and minimum allowed

Automatic rollback (A/B) and anti-rollback must not counteract each other. Therefore there are three distinct
version concepts, and it is defined exactly when each one is advanced.

| Concept | What | Where it is stored |
|---|---|---|
| **Installed version** (per slot A/B) | What resides on the slot | In the slot's signed manifest |
| **Confirmed version** (G) | The slot that most recently booted and reported healthy | Boot status on disk |
| **Minimum security version** (M) | The lowest *security version* allowed to boot. The anti-rollback floor | TPM NV counter where available, otherwise on disk (weaker) |

Each release has two numbers in its signed manifest: **release version** (0.9, 0.10, ...) and
**security version** (SV, an integer). SV is incremented only when a release fixes a security flaw that makes
older versions dangerous to boot. Most releases do not increment SV.

**When each value is advanced:**

1. **Installation:** the update is written to the inactive slot and verified. It is installed only
   if its SV ≥ M. It is marked as "try next" with three attempts. G and M do not change.
2. **Boot:** the loader boots the slot to be tried and decrements the attempts. If they run out, it goes
   back to the slot with G. This is always allowed, since the invariant below guarantees that G's SV ≥ M.
3. **Confirmation:** when the kernel and the critical services have reported healthy, the new slot becomes G.
   M still does not change.
4. **Incrementing M** happens only after confirmation, and only if the new release has a higher SV. The order
   is: confirm the new slot → update the recovery image if its SV is too low → increment M →
   mark the old slot as unbootable if its SV < M.

**Invariants:** M ≤ SV(G) and M ≤ SV(the recovery image), always. Therefore there is always at least
one bootable version, and rollback never breaks anti-rollback.

**Consequence to accept:** after a release that increments SV there is no rollback to the version before.
That is intentional: that version had a security flaw.

## Anti-rollback, storage

- M is stored in TPM NV memory where available, otherwise on the encrypted volume (weaker: an attacker who
  restores the entire disk also restores the counter).
- Lesson from BlackLotus: old but still signed versions with known flaws must be blockable.
- Pi 5 has no TPM. There anti-rollback exists in Raspberry Pi's own EEPROM chain, but not on our part.

## Owner's keys (principle 5)

- **System Owner** (see [IDENTITY.md](IDENTITY.md)) chooses root of trust:
  1. the project's official keys,
  2. own keys (own system build), or
  3. both.
- On x86 the owner's key is enrolled in UEFI Secure Boot (db) instead of, or in addition to, Microsoft's.
  Like GrapheneOS on Pixel: locked, but with *your* key.
- **The owner can disable verification completely.** Then the system displays this clearly at every boot and in
  `security`, and the key for automatic unlocking via TPM is not released (like an unlocked bootloader on
  Android). The system must not be able to lock out its owner.

## Measured boot (x86 with TPM 2.0)

- Each step is measured into the TPM's PCR registers. Each stage is measured by its
  predecessor before control passes to it. TPM-bound unlock is an optional
  additional key slot. An independent recovery slot must remain available.
- Modified boot components → the disk is not unlocked automatically, the recovery key or password
  is required.
- **Limitation:** if the root of the measurement chain (the earliest part of the firmware) is compromised, measurements
  can be forged. Measured boot detects some attacks, it prevents none.

## DMA protection during boot

Toren finds the IOMMUs through ACPI DMAR/IVRS tables. They are turned on after the
PCI scan, before the first driver, with all devices blocked; a driver's device then reaches that driver's
buffers and sends only its own interrupt ([ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)). Limine turns off what the firmware had on, so until
then a device can reach memory. A device without enforceable
isolation cannot be handed to an untrusted driver or guest. If no
IOMMU is available, the plan is to warn and block external hot-plug PCIe ports such as
Thunderbolt. The planned
mapping and revocation sequence is described in [MEMORY.md](MEMORY.md), and the
whole design in [ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md).

## Raspberry Pi 5

- Pi 5's secure boot uses an RSA-2048 key whose hash is burned into OTP memory and verifies
  bootloader and kernel image. **Burning cannot be undone.** Installation must warn clearly and require
  confirmation before anything is burned.
- No TPM, so no measured boot and weaker anti-rollback.
- Our chain verifies everything after Pi's bootloader with our own format.

## Recovery mode

- A separate, read-only and verified recovery image (dedicated slot on disk or USB).
- Can: roll back to a snapshot, switch back A/B, unlock with the recovery key,
  run `tfs-recovery`, change owner keys (requires owner confirmation).
- Cannot: repair firmware.

## Open questions

- Exact criterion for "successful boot" in A/B (determines when a slot becomes G).
- Limine is kept until a concrete need to replace it arises (e.g. if signature verification in
  the first stage proves necessary, since Limine today only verifies hash).

## x86 timer calibration

The kernel tries an invariant Intel TSC described by CPUID leaf 0x15, then
the ACPI PM timer, HPET and PIT channel 2. CPU vendor and leaf support,
nonzero ratios and plausible frequencies are checked. When leaf 0x15 omits
the crystal rate, the nominal core MHz from leaf 0x16 supplies an estimate
that also needs agreement with an independent timer. A direct CPUID rate
is cross-checked against a working PM timer or HPET when available. A
disagreement above 2% falls back to the independent reference. The LAPIC
countdown is measured against the chosen reference, since its rate need not
match the TSC or the core crystal.

The ACPI paths verify the table checksum and register descriptor. The PM
timer is unavailable on hardware-reduced ACPI. Counter waits are bounded,
and at least four of seven measurements must fit within a 1% spread on both
clocks. The kernel uses their median. For a running reference, two paired
snapshots measure the TSC and LAPIC over the same interval. A sample with
a slow snapshot is rejected to bound skew between the reads. The PIT uses a
5% spread to account for one-shot polling jitter and must show its expected
output transition. A rejected PIT window logs why it failed and can be retried
twice. Each window must independently meet the four-of-seven quorum. If no
reference qualifies, boot stops with `timer_calibration_failed`. The boot log
and `uptime --json` report the chosen reference, TSC frequency and LAPIC
frequency at divide-by-16.

The QEMU suite boots Intel and AMD CPU models and selects each reference in
a self-test build. The CPUID fixture checks the selection and ratio math
with an independently measured input because TCG does not provide the
frequency leaves. The all-disabled case must stop with the calibration panic.

## x86 control-register protections

Kernel CPU setup pins CR0.WP and EFER.NXE. Each CPU also pins CR4.SMEP,
SMAP and UMIP when its CPUID advertises them. Kernel-owned register writers
reject attempts to clear those bits before issuing a write and verify them
by reading the register back. A missing bit is restored before the kernel
halts. CR4 policy is derived from CPUID and kernel-image constants, with no
mutable pin table. The optional VMX prototype checks its fixed masks before
entry. Both VMX and SVM verify the restored host protections before exit
dispatch or interrupt restoration.

## Early framebuffer diagnostics

On a supported Limine RGB framebuffer, the top eight scanlines show the
current boot stage. The band starts on the bootloader's mapping after initial
GDT and IDT setup, and continues on the verified kernel write-combining
mapping after CR3 changes. If the framebuffer cannot show the band or its
new mapping fails the band check, the console keeps its normal framebuffer
support. The panic band is drawn after the panic handler has stopped the
other cores and taken ownership of the console.

| Colour | Stage |
| --- | --- |
| Violet (`#7e57c2`) | GDT and IDT ready |
| Blue (`#2878ff`) | Page tables and PAT |
| Cyan (`#15bdd4`) | Console and display setup |
| Amber (`#ffb000`) | ACPI |
| White (`#ffffff`) | Interrupts and timer |
| Lime (`#88cc00`) | Scheduler and secondary cores |
| Green (`#00b45a`) | Boot complete |
| Red (`#ff2020`) | Early panic or CPU exception |

### Diagnosing an x86 boot stall

The folder **More** in the start menu has **boot trace**, **boot trace, PCI off** and
**boot trace, BSP only**. These entries boot the built-in console without
loading the optional user program modules. Use the full trace first and
record the last line, then try the relevant bypass independently.

- `boottrace` prints progress on either side of the early initialization
  stages. PCI tracing reports MCFG ranges, each bus mapping, the first
  config-space access for a BDF and the BAR inventory of each function.
- `original` (the entry **without my changes**, a normal boot to the desktop) shows and uses the system's own files instead of the ones the
  user has put in their place ([ADR-0064](adr/0064-changing-system-files.md)). The changes stay on the disk.
- `hwlog` (in the entry **Log issues**, a normal boot to the shell) shows the lines of the hardware log on the
  screen, each beginning with `hw`. The log itself (`log hw`) is on in every boot unless
  it is turned off in Settings, and here always: what the kernel and the drivers do with the hardware, step by step
  ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).
- `log-start` (the entry **Log issues**) makes the first shell do `log save` by itself, 15 seconds after it started, and once more
  before `shutdown` and `reboot`. The file goes to the partition `TOREN-LOGS` of the USB stick, which `make iso` puts behind the
  system (`tools/iso-logs.sh`) and which is only there if the stick was written as an image. A start that stops before the shell
  writes nothing: then the last lines on the screen are what there is.
- `pci=off` skips enumeration and BAR inventory. Devices are unavailable
  through the PCI driver interface in this mode.
- `iommu=off` leaves the IOMMUs off, for a computer whose firmware describes them wrongly. `security` and `hwinfo` show it.
- `sound-tone=SECONDS` plays a tone through the sound guest and measures it, in an image that has that guest
  ([DRIVER_VM.md](DRIVER_VM.md), "Listening and measuring").
- `cards=shielded` lends the driver VM only network cards that an IOMMU shields fully
  ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)). `cards = "shielded"` in `toren/boot.conf` does the same; the pages Network
  and Security in Settings write it, and going back to all cards needs the password (ADR-0028 section 8).
- `threads=one` lets one thread of each core work, `threads=apart` both but never on two programs at the same time, `threads=guard` both, but what runs foreign
  code has a core for itself, and `threads=shared` both on anything ([ADR-0075](adr/0075-the-threads-of-a-core.md)). Without it `threads = "..."` in `toren/boot.conf` decides, and
  without that it is `guard`. `security` shows what is used.
- `barrier=off` turns off the barrier between programs (IBPB), for speed, and `barrier=on` keeps it whatever `barrier = "off"` in `toren/boot.conf`
  says ([ARCHITECTURE.md](ARCHITECTURE.md#x86-64-speculation-barriers)).
- `branches=all`, `branches=guard` or `branches=off` says from whom the kernel is protected against Spectre v2, on processors that must be told at each entry
  (IBRS): all programs, only Linux and Windows programs and virtual machines, or nobody ([ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md)). Without it `branches = "..."` in
  `toren/boot.conf` decides, and without that it is `guard`. `security` shows what is used.
- `nosmp` leaves secondary CPUs parked and keeps Limine memory they may
  still use. The BSP still uses its local APIC and timer.

AP startup waits use the calibrated TSC so they can expire even if timer
interrupts stop arriving. A CPU stalled inside a synchronous PCI MMIO
transaction may be unable to execute a software timeout. The last trace
line and the PCI bypass help diagnose that case on the affected machine.

If the trace stops between timer calibration and the scheduler, the
LAPIC, I/O APIC, PS/2, serial IRQ and interrupt-enable markers narrow that
interval. **Boot trace, PS/2 off** sets `nops2`, which skips i8042
access and PS/2 IRQ setup. The console may require a serial terminal
when PS/2 is disabled.

### USB keyboard boot probe

On x86, put `usb-keyboard-probe` last on the `cmdline` line of **Toren OS (boot trace)** (E in the start
menu edits an entry for one start, F10 starts it), with the USB receiver connected before power-on. When Toren displays **press and release a key
now**, use the keyboard during the ten-second window. **USB probe:
keyboard input confirmed** verifies a boot keyboard report through the
first enumerated xHCI controller. The probe prints device and endpoint
diagnostics and does not print key contents. Normal console input is
separate. Photograph the final lines if the probe fails.
