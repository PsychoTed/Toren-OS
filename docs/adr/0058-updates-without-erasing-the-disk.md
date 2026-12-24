# ADR-0058: An installed Toren is updated without erasing the disk

- **Status:** Decided (John, 2026-12-23): the design and its order, starting with step 1. Decided before step 3 (John, 2026-12-24): a running Toren may write the slot it does not run from, after the user has approved each time (section 4), and John alone keeps the private signing key, offline on a USB stick (section 5)
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0005](0005-limine.md), [ADR-0009](0009-post-quantum-cryptography.md), [ADR-0038](0038-filesystem-layout-and-volume-names.md) section 3, [BOOT.md](../BOOT.md) "A/B updates"
- **Date:** 2026-12-23

## Context

A newer Toren on an installed computer means a new installation, which erases the disk. The Surface Pro 2 now has an
encrypted installation with files, settings and remembered Wi-Fi networks, so that has to end.

What an installed disk looks like today (INSTALLER.md, mode A):

| Partition | Holds | In an update |
|---|---|---|
| EFI system partition (ESP), 256 MiB, FAT32, not encrypted | Limine, `limine.conf`, the kernel, all programs and drivers, the Linux guest, `toren/boot.conf` (language, keyboard layout) | Replaced, except `boot.conf` |
| Toren TFS, the rest of the disk | Files, settings, secrets such as Wi-Fi passwords, the key area | Never written by an update |

So the whole system lies in the ESP and everything that belongs to the user lies in TFS. An update only has to replace
the first without touching the second. Four facts limit how:

- The ESP is written as a finished image, sector by sector. Toren never writes into a FAT file system that boots a
  computer, and the partition server refuses the ESP outside the install boot.
- Limine 11.4.1 has no counter of failed starts and never falls back to another entry by itself.
- A Toren reads only its own exact TFS minor version. New *feature bits* are the only change that leaves older disks
  readable (TFS_FORMAT.md, "Version rule during development").
- Nothing is signed yet.

[BOOT.md](../BOOT.md) already has the goals for 0.8: two slots, automatic return, a manifest with two signatures, and a lowest
allowed security version. It does not say where the slots lie, who writes them or in which order to build it. This ADR does.

## How others do it

- **Android** writes the update into the slot that is not running. The boot loader tries it a few times, and goes back
  if user space never marks it successful \[1].
- **systemd-boot** keeps the number of tries in the entry's file name, renames the file at each start, and the running
  system removes the counter when it is satisfied \[2].
- **Raspberry Pi** firmware can start another partition once (`tryboot`). An ordinary restart after that takes the
  usual one again \[3].

All three keep the old system whole until the new one has worked, and all three let the new one start *on trial*.

## Decision

### 1. Two slots, each a partition with a complete system

| Partition | Size, new installation | Size, converted from today's | Holds |
|---|---|---|---|
| ESP, "selector" | 64 MiB | 36 MiB | Limine, a `limine.conf` of at most 512 bytes, `toren/boot.conf` |
| Slot A | 256 MiB | 110 MiB | One system image, as the ESP holds today: its own Limine, its own menu, kernel, programs, guest |
| Slot B | 256 MiB | 110 MiB | The same |
| Toren TFS | the rest | unchanged, not moved | As today |

The selector's Limine starts the chosen slot's Limine (`protocol: efi`, `path: boot(2):/EFI/BOOT/BOOTX64.EFI`). What a
version needs in its menu, its list of modules and its Limine then travels with it, and the selector hardly
ever changes. The slots get a partition type of their own, so firmware and other systems leave them alone. The last
1 MiB of a slot holds its manifest and signatures (section 5).

An update writes a whole image into the slot that is **not** running. No FAT is changed in place, and a fault in the
writer cannot reach the running system. A system image takes 46 MB today, so 110 MiB is enough for a good while.

A disk with today's layout is converted once, in the space of its old ESP, from a USB stick. TFS is neither moved nor
resized, and its entry in the partition table stays the same byte for byte.

When `/system` becomes a TFS volume (ADR-0038), the slot shrinks to what is needed to unlock the disk, and its manifest
names the hash of the `/system` image that belongs to it. The two are then chosen together.

### 2. The old version stays the usual one until the new one has worked

1. The update clears the first block of the other slot, writes the image, reads it back and compares its hash. The first
   block is written last, so a half-written slot never starts.
2. The selector's menu gets the entry "Toren OS, new version (not tried)". **The usual entry is still the old version.**
3. The user restarts and chooses the new entry. This is the only extra step.
4. The new version counts as working when the disk is unlocked and mounted, the settings service answers, and the shell
   or desktop has run for 60 seconds. Since somebody had to type the password, screen and keyboard work too.
5. Only then does it make itself the usual one. The old slot stays in the menu as "previous version" until the next
   update writes over it.

If the new version hangs, crashes or shows nothing, the user turns the computer off and on, and gets the old one.

| Power goes while | At the next start |
|---|---|
| the slot is being written | The old version starts. The update is done again |
| the menu is being changed | One 512-byte sector is written, so the menu is the old or the new one. Both start the old version. If the disk loses the sector itself, starting from a stick repairs it |
| the new version is on trial | The old version starts |
| the new version makes itself the usual one | One sector again: the old or the new version starts, and both work |
| today's layout is being converted | The disk may not start. The stick is started again and finishes. Files are not affected |

**Later, without a key press.** Two ways are known. Limine reads the UEFI variable `LoaderEntryOneShot` and
clears it before it starts the entry, which is a trial start without a menu. But then the kernel has to call the
firmware's runtime services, which is the maker's code in ring 0. Or a small UEFI program of our own replaces the
selector's Limine: it can count three attempts and check signatures, which Limine cannot (it knows only hashes). I
lean towards the second, since verified boot needs such a program anyway. It is decided with 0.8.
*Decided (John, 2026-12-24):* the second. Built the same day for disks with Secure Boot (`boot/selector`, [BOOT.md](../BOOT.md#secure-boot)): it
starts the chosen slot and lets the firmware check the signature. It does not count attempts yet.

### 3. Going back must not be blocked by the disk format

A new version that changes the disk would make the old one useless as a way back. Therefore, **from the first version that
can be updated to**:

- The TFS minor version is no longer raised. Every change of the format is a feature bit.
- A manifest says which TFS version and feature bits its system reads. An update to a system that cannot read this disk
  is refused before anything is written.
- A new feature bit is first *read* by one version and *used* by a later one. It is not set on a disk while one of the slots
  holds a system that cannot read it. If the user wants the feature at once, Toren says that the way back disappears, and asks.
- Settings follow the rule of ADR-0028: a key that a version does not know is kept and ignored. A key never changes its meaning.

Toren takes no snapshot of the user's files that it would restore by itself. Going back changes the system, never the files.

### 4. Who may write, and when

| Where the update runs | May write | Right |
|---|---|---|
| Started from a USB stick, entry "Update Toren OS" | The system partitions of one disk that already has Toren | After the user has typed the code shown for that disk, as in the installer |
| In the running Toren (step 3) | Only the slot that is not running, and the 512 bytes that choose the slot | Decided (John, 2026-12-24): one program, `updater`, only that slot, only signed files, and only after the user has approved that update. Every time |

- The partition server enforces this, not the updater. The kernel tells it which partition the running system came from
  (Limine reports it), and it refuses that one, TFS and every partition that is not Toren's.
- The partition table stays locked by the driver, as now. Only the conversion needs it, and it runs only from the stick.
- A disk without a complete Toren layout is refused. An update never offers to format anything.
- Apps, the shell and the driver VM do not get the endpoint. Nothing is installed without somebody asking for it.

### 5. How an update proves that it is genuine

An update is one file: the manifest, its signatures, and the system image.

- **Signatures:** SLH-DSA-SHA2-256s and ML-DSA-87 over the manifest, and both must be right (ADR-0009). ML-DSA-87 is in
  CNSA 2.0. SLH-DSA is not \[4], and is there in case ML-DSA or its implementation turns out to be weak. That is not theory:
  RustCrypto's `ml-dsa` accepted some malformed signatures before 0.1.0-rc.4 \[5]. As far as we found, no
  Rust implementation of either has had an independent audit \[6].
- **The manifest** holds: product, processor architecture, release version, security version, length and SHA-384 of the
  image, the smallest slot it fits in, and what it reads of TFS. Its size is fixed, and nothing in it or in the image is used
  before the signatures are right.
- **Older versions:** the updater refuses a version older than the running one. The user can still choose an older one
  when started from a stick, down to the *lowest security version*. That number is kept on the encrypted disk and is raised only when a
  release closes a serious hole (BOOT.md, "Versions").
- **Keys:** the public keys are built into the system. Decided (John, 2026-12-24): John makes and keeps the private key himself,
  offline on a USB stick. Whoever writes the code, a person or an AI, never makes, sees or stores it. Tests use a key of their own, made for the run,
  which a release build does not trust. The private keys are made and kept on a computer or stick
  that is not online, never in GitHub or its build machines, and with a copy on paper or a second stick. The next key is announced in a
  release signed by the present one. An owner who builds Toren themself can add a key of their own (principle 5).

What this does not protect against: with Secure Boot off, somebody who holds the computer can replace the selector or
start a stick of their own. The files are still encrypted, but such a person could plant a system that steals the password. Signed
updates close the way through the network and through a forged file. The way through the hardware is closed by verified boot (0.8, #324).

### 6. Where updates come from

1. **A USB stick with the new ISO,** started as for an installation. The image is already inside the installer.
2. **A file on a USB stick,** read by the running Toren.
3. **The network.** The signatures make the file safe also over plain http. What http does not give is secrecy about which version is
   fetched, and an attacker can hide that a newer one exists. So the server also publishes a signed and dated
   "this is the latest", and Toren says when that is too old, as TUF does \[7]. The check sends no identity
   and is off until the user has turned it on. GitHub's downloads need https, which Toren does not have yet, so this
   step waits for TLS or for a server of our own.

### 7. BIOS and Raspberry Pi

- **BIOS:** no installed Toren starts through BIOS, because the installer makes disks for UEFI only. Such computers run from the
  stick, which is replaced as a whole. If installation for BIOS is added, it uses the same slots, but starting one Limine from
  another works differently there and has to be tried first.
- **Raspberry Pi 5:** the same slots. The first partition also holds the Pi's firmware files and U-Boot, which are not in a slot
  and which an update leaves alone. Toren has no installer for ARM, so a card has to be made with the new layout once.
  Until then it is updated as today: copy the new files to the boot partition on another computer.

## Order

1. **Update from the stick, with today's layout.** The new entry writes the ESP image over the old one, keeps
   `boot.conf` and does not touch TFS or the partition table. Before it writes, it checks that the new system can read
   the disk's TFS. If the power goes, the disk does not start until the stick has been run again, and the way back is a stick with the
   older version. That is weaker than sections 1 and 2, but it is small, and it ends reinstallation at once.
   *Built 2026-12-23:* [INSTALLER.md](../INSTALLER.md), "Update from the stick".
2. **Two slots:** the new layout in the installer, the conversion, trial start and the previous version in the menu.
   *Built 2026-12-23:* [INSTALLER.md](../INSTALLER.md), "Two system slots" and "Update from the stick". Differences from the text above:
   - The Toren partition keeps number 2 in the table, so the slots are 3 and 4 (`boot(3)`, `boot(4)`).
   - A new version counts as working when the disk is mounted and the shell, or in a desktop boot also the desktop, has run for 60
     seconds. That the settings service answers is not a condition: the shell and the desktop start without it.
   - With two versions on the disk both menus wait, the selector 3 seconds. With one, the selector does not wait.
   - The conversion replaces the old version, since it lies where the slots go. The first update after it is the first with a way back.
   - *Firmware for many network cards* (John, 2026-12-23: about 400 MB of drivers and firmware so that Wi-Fi and wired cards
     work from the start is acceptable; all Wi-Fi firmware is 195 MiB, [DRIVER_VM.md](../DRIVER_VM.md)). It does not go into the slots:
     two copies would take 800 MB, and a converted disk has 62 MiB free in a slot. Proposed: one signed package on the Toren
     partition, written by `install` and `update` from the stick, which carries all of it, and later updated on its own. It is read after the disk
     is unlocked, as the saved Wi-Fi networks are. What stays in the slot is the driver VM. The slot layout does not have to change for this, on new
     or converted disks. Two things follow: `update` must then be able to write to the Toren partition, which it cannot today (the user would
     type the password), and a stick grows by the same 400 MB. Not built, and not decided.
3. **Signed update files, installed from the running Toren.** Nothing may write a slot from the running system before the signatures are checked.
   *Built 2026-12-24:* [INSTALLER.md](../INSTALLER.md), "Update files". Differences from the text above, and what is left:
   - The user confirms with a short code that is new each time, below the name, date and commit of both versions, instead of typing a name.
   - The partition server changes the menu itself, when `updater` begins and when it is done. `updater` has no access to the start partition.
   - The whole file is read into memory first, and `updater` gets only that memory. So the stick cannot change it between check and write, and the
     program that decides never talks to a USB device. It costs about 60 MB of memory while it runs.
   - While the running version is on trial nothing is written, since the other slot holds the only version that is known to work.
   - *Not built:* the lowest security version is only compared with the running version's, not yet kept on the encrypted disk. It
     matters when a user goes back to the previous version and installs from there, and has to be there before the number is first raised.
   - *Not done:* no public key is in the source yet, so a Toren built today trusts no update file and says so.
4. **The network.**
5. **Verified boot, and return after failed starts without a key press** (0.8).

The rules for TFS in section 3 apply from step 1.

## Tests

In QEMU, for each step: files, settings and the unlock password survive an update, and the TFS partition is unchanged byte for byte by
an update from the stick. QEMU is stopped at each write, and the next start is the old or the new version (in step 1 and the conversion:
the stick finishes the work). A damaged new version is followed by the old one. Refused without a write: a wrong signature, one right and one wrong
signature, an older version, an image for another architecture, an image that is too large, a disk without Toren, a TFS with unknown feature
bits, and a request for the running slot. On hardware the Surface Pro 2 comes first, and only after John's go-ahead.

**Tried already** (2026-12-23, QEMU with OVMF, the unmodified Limine 11.4.1 and a test ISO's system, by hand): with a 36 MiB
selector and two slots of 110 MiB, Toren starts through both Limines to the shell, including the Linux guest.
Changing one byte in the selector's `limine.conf` starts the other slot. With `LoaderEntryOneShot` the new slot starts once and the old
one after that. With the new slot's kernel damaged or the slot wiped, the first start stops and the next one is the old version. Not
tried: real firmware, U-Boot, BIOS, loss of power.

## Alternatives considered

- **Two folders in one FAT partition.** Needs no new partitions. But every update then writes into the FAT that both
  versions depend on, so one mistake or one power cut can take both.
- **Only step 1.** Simple, but there is no way back without a stick, and it can never be done from the running system.
- **Let the new version be the usual one at once,** with the old one in the menu. Saves one key press. But a new version that shows no
  picture or takes no keys then starts again and again.
- **The system in TFS from the start** (ADR-0038). Limine cannot read TFS, so the kernel and what unlocks the disk must lie outside
  in any case.
- **LMS or ML-DSA alone,** as CNSA 2.0 has it. Considered in ADR-0009 and CRYPTO.md.
- **TUF as a whole.** Made for many publishers and a repository of many packages. We have one publisher and one file.
  We take its dated "latest" and reconsider it if there are more publishers.

## Consequences and accepted drawbacks

- 576 MiB of a new disk goes to the system partitions instead of 256.
- A converted disk keeps small slots. An image over about 109 MiB would not fit there, and the updater says so.
- Two menus follow each other at the start. The first one waits only when there is a choice.
- One key press at the first start of a new version, until step 5.
- A change to TFS takes two releases to reach all disks.
- If both private keys are lost, installed systems can only be updated from a stick. If both are stolen, the thief can sign updates.
- About 34 KB of signatures per update, and a slow signing step for each release.

## Sources

1. Android, "A/B (seamless) system updates", https://source.android.com/docs/core/ota/ab
2. systemd, "Automatic Boot Assessment", https://systemd.io/AUTOMATIC_BOOT_ASSESSMENT
3. Raspberry Pi, "config.txt" (`autoboot.txt`, `tryboot`), https://www.raspberrypi.com/documentation/computers/config_txt.html
4. NSA, "CNSA 2.0 FAQ", https://media.defense.gov/2022/Sep/07/2003071836/-1/-1/0/CSI_CNSA_2.0_FAQ_.PDF
5. CVE-2026-24850, https://www.openadvisories.org/vuln/CVE-2026-24850
6. Project Eleven, "The State of Post-Quantum Cryptography in Rust" (2025-07-31), https://www.projecteleven.com/blog/the-state-of-post-quantum-cryptography-in-rust-the-belt-is-vacant
7. The Update Framework, specification, https://theupdateframework.github.io/specification/latest/
8. Limine 11.4.1, `CONFIG.md`, `common/lib/bli.c` and `common/lib/config.c`, https://github.com/limine-bootloader/limine
