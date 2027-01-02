# Installer plan (first step: a Toren partition on a real disk)

Status: **mode A implemented** (2026-12-16, see "Implemented in 0.5" at the end), **mode B
implemented** (2026-12-30, see "Beside another system"); the
rest is plan. It covers the first installer step: putting an EFI
system partition and a Toren TFS partition on a real disk (AHCI or NVMe) and making the
disk boot Toren on its own. The target machine is the Surface Pro 2 (UEFI only, internal SSD on
SATA/AHCI, possibly still with Windows). Rules from [STORAGE_DRIVERS.md](STORAGE_DRIVERS.md) that
this plan keeps:

* Real disks are never formatted or partitioned automatically. Only the installer writes to them,
  and only after the user confirmed the disk by model and size.
* On real hardware Toren changes nothing it did not create, unless the user confirmed it.
* The Toren TFS partition type is `74FEEB0D-DC47-4976-8AAB-AE87B2058072`.
* Since 0.6 an install is encrypted by default: a 24-word recovery key and a password (see
  "Encryption" under "Implemented"). Not encrypted is a choice the person makes after a warning
  (decided, John 2026-12-18), for trying Toren out without the 24 words.
* DOS-180 (#317): GPT parsing runs in the partition server (`part-server`), not in the driver
  process. The installer talks to the partition server; the driver accepts writes to the
  partition table's zones only in the install boot (docs/STORAGE_DRIVERS.md "Partition layer").

## Install modes

| Mode | What it does | When |
| --- | --- | --- |
| **A: whole disk** | Erases the whole disk and writes a new GPT: EFI system partition, two system slots and a Toren TFS partition over the rest, or up to the chosen size | First. The Surface Pro 2 as a dedicated Toren machine (Decided, John 2026-12-16: the Surface may be wiped completely) |
| **B: free space** | Adds the same four partitions in unallocated space of an intact GPT, all of it or the chosen size. Never moves, shrinks or rewrites an existing partition | "Beside another system" below |
| **C: shrink** | Shrinks a foreign partition (NTFS) to make room | Not planned. Needs NTFS write support with the same testing as TFS; until then the user shrinks Windows' partition from Windows (Disk Management) and uses B |

Mode B refuses, with a reason, when the GPT is not writable by the partition layer's rules (one
damaged copy, copies that differ, no protective MBR, backup not at the end of the disk), when the
disk has an MBR without GPT, when Toren is on it already, when the table has no four places left, or when
the largest 1 MiB-aligned free region is smaller than the minimum (about 1.6 GiB). It repairs only what a
cut-off installation of its own left.

**Later goal (John, 2026-12-16): a full installer** where the user picks the target disk, and
can delete and create partitions and pick the partition Toren goes on. It builds on modes A and B
and on the same rules (nothing changes without a confirmation that names the disk and the
partitions affected); deleting a foreign partition is then an explicit, per-partition choice.

**Later goal (John, 2026-12-19): the final USB boot menu** has four entries: a bootable Toren with the
desktop and the installer on it, terminal, install, and the hardware test with a log that can be sent
in. Not before the basics work. Starting the installer from the desktop needs an answer to "Where it
runs" below, which gives whole-disk writes only to the install boot
([#646](https://github.com/PsychoTed/Toren-OS/issues/646)). The first entry is the
desktop since 2027-01-01, with a graphical unlock screen ([user/README.md](../user/README.md), "Unlocking the disk at boot").

**The start menu of the stick** (John, 2027-01-01) has five lines: Toren OS (the desktop, which starts by itself after 5 seconds),
Toren OS (text), Log issues, and two folders that Enter opens. **Log issues** is the shell, and the whole start is written to the stick
by itself ([BOOT.md](BOOT.md), `log-start`). **Install or update** has every entry of this document. **More** has the
desktop in Swedish, the start without the user's changes to the system, and the entries for a computer where something does not
work ([BOOT.md](BOOT.md), "Diagnosing an x86 boot stall"). An installed disk has the same menu without "Install or update".

## The EFI system partition

(Since 2026-12-23 an installed disk also has two partitions for the system, see "Two system slots" below. What this
section says about how the images are made holds for both of them.)

Toren has no FAT32 write support yet, and writing into a foreign file system is the riskiest
thing an installer can do. So the installer never writes into a FAT file system it did not
create:

* **The ESP content is built on the build host**, not by Toren: `make esp-image` lays out a FAT32
  image (Limine `BOOTX64.EFI` as `\EFI\BOOT\BOOTX64.EFI`, `limine.conf`, the kernel and user
  programs) with host tools (`mtools`; a build tool, not code in the tree). It is stored as a
  sparse extent list (only non-zero clusters) and loaded as a Limine module of the "Install Toren
  OS" boot entry. The installer copies it sector by sector into the new partition. No FAT code
  in Toren, and the same image is what CI checks.
* **One file is written in place:** `toren/boot.conf` (ADR-0028, the boot tier: the language and
  keyboard layout the unlock prompt needs). The image holds it with a fixed size of 512 bytes, one
  cluster, and a locator in a reserved sector says where it lies (`tools/esp_sparse.py`,
  `user/boot-slots.rs`). The installer replaces that sector with the language and layout the install ran
  in and reads it back; the FAT does not change. The installed `limine.conf` loads it as a boot
  module and leaves `lang`/`keymap` off the default entries' boot lines, which would win.
* **Size:** 64 MiB, FAT32 (256 MiB before the two system slots). Start aligned to 1 MiB.
* **Mode A:** the ESP is new and Toren's own.
* **Mode B with an existing ESP (Windows):** Toren creates a **second, own ESP** in free space and
  leaves Windows' ESP untouched. The UEFI specification allows several ESPs. Reusing Windows' ESP
  (writing `\EFI\toren\` into it) is deferred until Toren has FAT32 write support with crash and
  fuzz tests.

### Boot entry

Toren's kernel does not call UEFI runtime services, so an installed Toren cannot add itself to the computer's own list of what
it can start (`BootOrder` and `Boot####` in NVRAM):

* **Alone on the disk** (mode A) it does not need to: firmware starts `\EFI\BOOT\BOOTX64.EFI` on the disk's only ESP. Windows' old
  "Windows Boot Manager" entry may stay in the list, pointing at a partition that no longer exists.
* **Beside another system** (mode B) the other one is first in the list, and firmware need not show a second ESP on the same disk at all.

**"Start Toren OS from the disk"** (2026-12-30) in the boot menu of the stick is for that, and the installer says so when it is done. It
starts no Toren but a small EFI program, `boot/selector/src/bin/start-disk.rs`:

1. It looks for Toren's start partition on every disk that is not on USB, by the start menu in it. With more than one the person chooses.
2. If Toren is not first in the computer's list already, it asks: put it first, or start it this time only.
3. Put first: it writes one entry, "Toren OS", which names the partition by its GUID, and then the order with that entry first. Every other
   entry stays in the list, in the order it had, and none is changed, except an entry "Toren OS" for a partition that is on no disk in the
   computer: that one is used again. Both variables are read back. Then the computer restarts.

Nothing on a disk is written. The same entry can be used again when another system has put itself first, which Windows is known to do on the
Surface Pro 2 ([javispedro's notes](https://javispedro.com/linux/surface-pro-2.html)). Some firmware ignores or rewrites the list;
the program can then still start Toren each time from the stick.

**Windows in Toren's start menu.** When the disk has Windows' own reserved partition, the menu has "Windows" after the versions of Toren, and waits
5 seconds. It does not start Windows' files itself: it sets `BootNext` to the entry "Windows Boot Manager" and restarts, so the computer starts Windows its
usual way, once. Disk encryption that watches what is started before it (BitLocker) then sees nothing new. Without such an entry in the computer's list, Limine says that and goes back to
its menu. A Linux beside Toren is not in the menu yet.

### Secure Boot

(Since 2026-12-24 an ISO can be signed with a key of one's own, [BOOT.md](BOOT.md#secure-boot), and the disk that it installs starts with Secure Boot on
too. Tried in QEMU only.)

Limine boots under Secure Boot only when its executable is signed with a key the firmware trusts
(Limine `USAGE.md`). The Surface Pro 2 ships with only Microsoft's own key, without the
"Microsoft UEFI CA" key, and its firmware settings offer Secure Boot on/off, delete all keys and
restore default keys, no custom key enrollment
([Microsoft support](https://support.microsoft.com/en-US/surface/drivers-firmware/how-do-i-use-the-bios-uefi-on-surface-pro-3-and-earlier-devices)).
So Toren on the Surface needs **Secure Boot off** until 0.8 "Secure update" (verified boot) has
its own answer; the firmware then shows a red startup screen, which is expected. The installer
shows the Secure Boot state as part of the security tier (ADR-0026: Full needs Secure Boot) and
never blocks the install because of it. Decided (John, 2026-12-16): the
first installer is built and tested with Secure Boot off; Secure Boot support (own keys, a
Microsoft-signed shim, or off on locked firmware) is tracked in issue #324. The TPM can stay on:
Toren does not use it yet, and it is needed later for the Full tier.

Warning shown in mode B (and before mode A if the user wants to keep a Windows backup): turning
Secure Boot off changes what the TPM measures, so a Windows volume with BitLocker or device
encryption asks for its recovery key at the next Windows boot. Have that key before switching.

## Confirmation

The installer runs only from its own boot entry, "Install Toren OS" (see "Where it runs"). It
shows, then asks:

1. **Every disk** found: model, size (GiB and bytes), sector size, transport (AHCI/NVMe), table
   kind and state, and its partitions as `lsblk` prints them (type name, name, size, recognized
   file system). Disks that cannot be used are listed with the reason.
2. **The user picks a disk and a mode.** The screen then says exactly what will happen, in plain
   words, for example: "Erase SanDisk SD8SBAT128G1002 (119.2 GiB). These 4 partitions and all
   their data will be destroyed: EFI system 100 MiB, Microsoft reserved 16 MiB, Microsoft basic
   data (NTFS) 118.5 GiB, Windows recovery 0.5 GiB." For B: "Add 2 partitions in 20.0 GiB of free
   space. No existing partition is changed."
3. **Mode A: the user types a four-character code** shown next to the disk's model, size and
   partitions (case-insensitive, spaces ignored; no 0/O or 1/I). A yes/no prompt is not enough
   for erasing a disk; the code is random per boot, so it has to be read off the screen beside
   the description of the disk, and a command typed from memory or copied from an earlier
   install is refused. (Until 2026-12-17 the whole model name had to be typed; that proved
   tedious for repeated test installs.) Mode B has the same code, and types it once more under the finished plan.
4. Anything else, or Esc, cancels; nothing has been written. The installer re-reads the disk
   (model, size, table) right before writing and stops if anything differs from what was shown.

Since 0.6 the installer asks after the code, before anything is written, whether the disk is
encrypted and, if so, the recovery key and the password ("Encryption" below); Ctrl+C at any of
those questions still writes nothing.

Before that it says if the computer cannot fully shield its network card, and asks if the card may be used
([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md), the amendment). A no becomes `cards = "shielded"` in `toren/boot.conf`.
It can be changed later in Settings, on the page Network.

## Write order and crash safety

Principle: **the new partitions are fully written before any partition table points at them**, and
every state a crash can leave is either "old table" or "new table" (or, in mode A, "no table"),
never a table describing half-written contents. Every step ends with a `FLUSH`.

**Mode A (whole disk):**

1. Overwrite the protective MBR, both GPT headers and both entry arrays with zeros. From here the
   disk has no table: Toren never uses or formats it on its own, firmware and Windows see an empty
   disk. A crash leaves exactly that; the user runs the installer again.
2. Write the ESP image into its range.
3. Format TFS in its range (the existing TFS format path, through a partition-relative window).
4. Write the backup entry array and backup header, then the primary array and header, then the
   protective MBR last (the order `gpt::create` already uses).
5. Re-read: the partition layer must find a writable table with exactly the two new partitions,
   the ESP image must read back identical (hash), TFS must mount.

**Mode B (free space):**

1. Re-read and check the table: writable by the partition layer's rules and identical (its checksum) to
   what was shown at confirmation.
2. Write the system, the start partition and TFS into the free region. Nothing references that
   space yet, so a crash leaves only unused garbage there.
3. Write the backup entry array and header with the new entries added, then the primary array and
   header. Existing entries are copied byte for byte; only empty slots are filled; the disk GUID,
   usable range and entry count stay the same.
4. Re-read: both copies valid and equal, every old entry byte-identical, new partitions as planned.

A crash in step 3 leaves copies that differ. The firmware or Windows may restore one copy from the
other. Either result is safe: the old table (the space is free again) or the new one (its partitions
are complete). The installer can be run again and knows its own half-done table, whose only difference is
Toren's four entries:

* **The second copy is half-written, the first is as before.** The second is made like the first again, and
  the installation starts over.
* **The second copy is whole, the first is not yet changed.** The installation is complete but for that:
  `install` says so, and with the code writes the first copy.

A table that differs in anything else is refused.

GPT code: the minimal writer in `user/gpt.rs` grows into a general one (add entries to an
existing table, any entry count and size the reader accepts, 512 and 4096-byte sectors). It stays
`no_std`, without allocation or `unsafe`, fuzzed, and cross-checked against `sgdisk` in QEMU. It
moves with the parser into the partition process of DOS-180.

## Where it runs

* A user program, `installer`, started from the boot entry "Install Toren OS" on the USB stick.
  0.5: a text UI in the terminal session; a graphical one comes with the desktop.
* **Whole-disk write is a capability, not a mode flag.** Today the block service only serves the
  Toren partition. For the installer the driver gets a second endpoint with raw, whole-disk
  access, and the kernel's boot path hands it only to `installer`, only when booted from the
  install entry. In a normal boot no process can obtain whole-disk write access.
* The ESP image comes from the install entry's boot modules (RAM), not from the USB stick.
* Since DOS-180 the partition server owns both the read and the write side of the table; the
  installer talks to it, not to the driver.

## Before encryption existed

History: this was the plan for 0.5. Since 0.6 the installer is encrypted-only; pools from these
test installs still mount, with a warning at every boot, and are never reformatted
automatically (decision F, John 2026-12-17): reinstall to get encryption.

TFS encryption, the key hierarchy and the recovery key are 0.6. Two ways for 0.5:

1. **Unencrypted test install. Decided (John, 2026-12-16).** Allowed, with a loud warning at install ("Data on
   this disk is NOT encrypted. Anyone with the disk can read it. Do not store personal data.") and
   a line at every boot. The pool is marked as a test pool, and **0.6 reformats it: no migration**
   from an unencrypted to an encrypted pool. This gets the Surface running as a real installed
   system in 0.5 and gives the 0.6 SSD measurements a real installed disk to run on.
2. (Not chosen) Wait for 0.6 and install encrypted from the start. Simpler promise ("Toren data is always
   encrypted"), but the Surface stays a USB-boot machine until then.

Order after the unencrypted install works (John): disk management (the full installer) and
encryption, in either order.

## Tests in QEMU

All with AHCI (`-device ahci` + `ide-hd`) and OVMF, images built by `tests/gpt_disk.py` with
`sgdisk`:

| Case | Image | Must hold |
| --- | --- | --- |
| `install-blank` | Blank 4 GiB disk | Mode A after typed confirmation; then a boot **from the disk alone** (no ISO, fresh OVMF variables, so no NVRAM entry) reaches the shell, TFS mounts, `/a.txt` survives a second boot; `sgdisk -v` clean |
| `install-windows-full` | Windows-like layout filling the disk: ESP 100 MiB, MSR 16 MiB, basic data with an NTFS signature and random data, recovery 500 MiB at the end | Mode B refuses (no space); mode A erases after confirmation and boots as above |
| `install-windows-free` | The same with 2 GiB unallocated in the middle and 3 GiB at the end | Mode B uses the largest region; hash of every old partition and of every byte outside the new ranges unchanged; Windows' ESP unchanged |
| `install-cancel` | Windows-like | Wrong model typed, then Esc: image hash unchanged |
| `install-refuse` | Backup GPT damaged; copies differ; MBR only | Mode B refuses with the reason; image unchanged |
| `install-crash` | Windows-like + free space | QEMU stopped at each write step (pause points): the next boot sees the old table, the new table, or (mode A step 1) no table, never a table pointing at half-written data; a rerun completes |
| `install-4kn` | Blank, `logical_block_size=4096` | Mode A works; table valid by `sgdisk` |
| `install-not-from-normal-boot` | Blank | A normal boot has no whole-disk endpoint: `installer` started from the shell fails closed |

Plus host tests for the GPT writer (fuzzed: add entries to random valid tables and re-read with
the parser) and a CI check that `make esp-image` output is a valid FAT32 image (`fsck.fat -n`).

## Hardware test on the Surface Pro 2

0. **Before anything (Windows still there):** note the firmware version; check BitLocker /
   device encryption (`manage-bde -status`) and save the recovery key if Windows might be needed
   again; optionally make the Surface recovery USB from Microsoft (needs the serial number).
1. **Read only:** turn Secure Boot off (red startup screen expected), boot Toren from USB
   (hold volume-down while powering on). Check: framebuffer, Type Cover keyboard over USB, AHCI
   finds the SSD, `lsblk` lists Windows' partitions, nothing served. Record model and size. This
   step writes nothing and can be done today.
2. **Install** from the "Install Toren OS" entry, mode A.
3. **Boot without the stick.** If the firmware does not boot the default path, use a fallback
   from "Boot entry" and record the firmware behaviour in [BARE_METAL.md](BARE_METAL.md).
4. **Persistence:** write files, reboot five times; cut power during a write (hold the power
   button) and check that the pool mounts or is refused cleanly, never silently damaged.
5. The installed system is then the SSD half of the 0.6 TFS measurement gate.

## Two system slots

Step 2 of [ADR-0058](adr/0058-updates-without-erasing-the-disk.md), built 2026-12-23. What the installer makes, and what
`update` makes of a disk from before:

| Partition | Number | New installation | Converted | Holds |
| --- | --- | --- | --- | --- |
| EFI system partition, the "selector" | 1 (other numbers: "Beside another system") | 64 MiB | 36 MiB | Limine, a start menu of 512 bytes, `toren/boot.conf` |
| Slot A | 3 | 256 MiB | 110 MiB | A complete system: its own Limine and menu, the kernel, the programs, the driver VM |
| Slot B | 4 | 256 MiB | 110 MiB | The same, or nothing |
| Toren TFS | 2 | the rest | unchanged | Files, settings, keys |
| Toren swap | 5 (other numbers: "Beside another system") | as below | none | Memory that programs do not use, encrypted |

On the disk they lie in the order of the table, from 1 MiB on. The Toren partition is number 2 because it was that before, and
its entry in the partition table is never changed. The slots have a partition type of their own,
`02E84EFE-EA52-4D22-AFEC-5B3236523897`. A smaller disk than about 1.6 GiB is refused.

**The swap partition** ([ADR-0039](adr/0039-shared-memory-model-and-swap.md), [MEMORY.md](MEMORY.md) "Stowed pages") has the type
`D1C43838-BBC4-45D1-B0FF-448DD7AC9694` and lies after Toren TFS. It is as large as the memory, twice that below 2 GiB of memory, at most 16 GiB, and at
most an eighth of what Toren gets of the disk. The plan shows its size. A USB disk and a memory card (SD, eMMC) get none: they are slow, wear out and can be pulled
out. What is in it is encrypted with a key that is gone after a restart, also when the files are not encrypted. An update makes none, so a Toren that was installed
before this has none until its user makes one with the app Disks ("Disks in the running system").

**Two images** (`make esp-image`) are what the installer writes: the selector (FAT32, 36 MiB), built into it, and the system (FAT32; the
slot's last MiB is kept for the manifest of step 3). `tools/slot_image.py` makes the system's image 109 MiB, which both slot sizes have room for,
as long as the system fits in that. A larger system gets one of 255 MiB, with a warning in the build, and a disk with small slots then refuses it
before it asks for the code: nothing is written, and its version goes on working. Its way out is a new installation, which erases Toren and its files. A disk whose conversion was cut off is told to finish that first, with the earlier version on a stick.
`make iso LARGE_SLOT=1` tries that today. Toren still never writes into a FAT:
an image is written whole, except the selector's two files of one sector each, whose places the locator gives.
`tools/system_size.py` stops the build when the system does not fit its image, and warns from 90 % (DOS-277).

**The system's image is a boot file of its own,** `system.image`, in every entry of the boot menu that installs or updates. Until 2027-01-01 it was
built into the installer, which the kernel could then not start above 128 MiB (DOS-338), and which had it in memory twice. The installer reads
it where the boot loader put it. Since the two can now be separated, the installer has the image's length and SHA-256 built in, and checks them
before it writes anything and before `update` shows its code. If the file is missing, is another one, or was read wrongly from the stick, it says so and writes
nothing. That is a check against mistakes, not against an attacker, who could change the installer too: under Secure Boot the boot loader checks both files.
In QEMU an encrypted install works on a computer with 320 MB of memory; less was not tried.

**The start menu** (`user/boot-slots.rs`) says in its first line which slot is the usual one and what the other one holds:
nothing, a new version on trial, or the previous version. The first entry starts the usual one. With only one version
there is no waiting. With two, the menu waits 3 seconds, and with Windows on the disk 5. The menu of the slot's own Limine comes next, as before.

**When a new version counts as working.** The kernel learns from Limine which partition it was read from, and tells
the partition server. If that is the slot on trial, two things must happen: the file service has mounted the disk (so the
password was typed), and the shell has run for 60 seconds without ending, in a desktop boot with the desktop on the screen the whole time. Then the
partition server changes the menu's one sector: the new version becomes the usual one, and the old one the previous.
Nothing else outside the Toren partition is written by a started system, and no program can ask for it.
Starting the previous version from the menu never makes it the usual one again.

## Update from the stick

The boot entry "Update Toren OS" on a
stick with the new version replaces the system on a disk the installer made and keeps the user's
files. In that boot the shell's `update` shows the disk and a code, and `update <code>` writes. The program is the same
`installer`, with the same images, started with `mode=update`.

**What it can reach.** The partition server
runs in `update` mode: it serves the system partitions, and the Toren partition read-only, and only
on a disk with the installer's partitions, today's (also beside others) or exactly those from before the slots. The slot that the menu starts is served read-only
too. The driver lets the partition table be written in this boot, and the partition server does that only to convert
the older layout. Any other disk is refused, and nothing
offers to format it. As in the install boot the installer is the disk's only client.

**Checked before anything is written:** the layout, the built-in images and that they fit, and that this version can use the disk's TFS (format
version, feature bits, key area; no password is needed for that). So a stick with an older version refuses a disk whose
files use something it does not know.

**What is kept:** the TFS partition (files, settings, password, recovery key) and the settings in
`toren/boot.conf`: every `key = "value"` line, not comments.

### On a disk with two slots

Each step is flushed and read back:

1. The menu forgets the version in the other slot.
2. The new system is written into that slot. Its first block is cleared first and written last, so a half-written slot never starts.
3. The menu offers it as "Toren OS, new version (not tried)".

The disk starts the version it had, whenever the power goes. The new one is started by choosing it in the menu. If it hangs or shows nothing,
turn the computer off and on.

### The boot loader in the first partition

Each slot has a Limine of its own, which every update replaces. The one in the first partition shows the first menu, and there is only one of it. A
running Toren never writes it. Since 2027-01-01 `update` from a stick does, when the stick has another one, as its last step (`user/installer/src/loader.rs`).
It is named before the code. Most often the stick has just started this computer with the same program. That is not so for a stick that was started
through BIOS, nor for one signed for Secure Boot, where the disk gets another program than the stick starts with.

The disk starts at every moment: the new file goes into free clusters, then its chain into both allocation tables, and then one sector of the folder is changed to
name the new one. Only after that are the old clusters given back. What a power cut can leave is clusters that nobody uses. If something fails before that sector, the old program
is still there, and the update itself is done. If that sector itself cannot be written, `update` says that the disk may not start and that it must be run again. In a damaged file
system, where the old program shares clusters with something else, nothing is written. The block with the boot sector never is. Host tests cut it at every write. `install-plain` replaces a changed one in QEMU and then starts both versions
from the disk. Not tried on real hardware.

Only a program of the same kind is replaced. On a disk made for Secure Boot it is Toren's own, signed (`boot/selector`), which starts a slot in another way than
Limine. With a plain Limine in its place the version on the disk would lose its language and keyboard at the password, and not start at all with Secure Boot on. So an
update from an unsigned stick leaves a signed one alone, and the other way round.

### On a disk from before the slots

**What the conversion does to the disk.** The old EFI system partition of 256 MiB is divided into the selector and the two slots. The
system in it is replaced. Nothing is written outside it except the partition table's two copies, where the entry of the EFI system partition gets
shorter and two entries are added. The Toren partition is not moved, resized or written, and its entry stays the same byte for byte. The old
version is not kept, since it takes up the place where the slots go. The next update is the first that keeps one.

Each step is flushed and read back:

1. The new system is written into slot B, the last 110 MiB of the old partition. The old system uses about the first 50 MiB, so it still starts.
2. A marker with the boot settings replaces the first 4 KiB block of the EFI system partition, where the FAT boot sector and
   its backup are. From here the firmware does not see a file system there. Then the rest of the selector is written, with slot B as the usual one,
   and slot A is marked as empty.
3. The partition table is converted. One of its two copies is always valid: the backup is written first (a damaged copy, if there is one).
4. The selector's own first block. From here the disk starts the new version.

If the power goes between 2 and 4, the disk does not start. Running `update` from the stick again finds the marker, whichever copy of the
table is damaged, and finishes with the same settings. Files are not affected.

If the menu of a disk with two slots cannot be read, `update` makes the selector again in the same way, without touching the
table. If the old `boot.conf` cannot be read, the language and keyboard
layout of the running boot are used, and the screen says so before the code.

**Tests:** `install-plain` goes on with an update into the free slot (nothing else may change but the menu), starts the version it had, then the new
one, and waits until that has become the usual one. `install-nvme` turns the disk into one from before the slots, with a
setting of its own, and converts it (a system for large slots must be refused before and after that, and a system with one wrong byte before, with nothing written); `install-virtio` the same after a conversion that was cut off while the table was written (there a system for large slots is refused with the advice to finish the conversion from a stick
with the earlier version, since the files are still there). Both then
start from the disk and read the file from before, and the Toren partition and its entry must be unchanged. `install-ahci` goes on with a wrong code and
with a TFS of an unknown version, `update-refused` has a
disk with Windows: nothing may be written. Host tests cut the table's conversion at every write. Not tried on real hardware.

## Update files

Step 3 of [ADR-0058](adr/0058-updates-without-erasing-the-disk.md), built 2026-12-24. In an ordinary boot from a disk with two slots,
the shell's `update` installs the file `toren.update` from the top folder of a USB stick, while everything else goes on.

**The way of the file:**

1. The kernel stops the drivers of USB keyboards and mice, looks for the file on every USB disk (FAT, exFAT and the other file systems
   Toren reads), copies it into memory and starts the drivers again. It is the way of `log save` (ADR-0046), but reading. Two
   sticks with the file are refused, since it would be a guess which one is meant.
2. `updater` starts with four capabilities: that memory (read-only, and no program can change it), the endpoint `block-slot`, the
   console, and a sender to the file service that answers only the lowest security version. It has no files, no USB and no network.
3. It checks both signatures, then the image's length and SHA-384, then that the version may follow the running one: not older (version,
   then commit time), no lower security version, the same processor architecture, and that it reads everything this version may have put
   in TFS. Nothing in the file is used before the signatures are right.
4. It shows both versions and asks for a code of four letters that is new each time. Anything else changes nothing.
5. It writes as `update` from the stick does ("On a disk with two slots"), with the same code (`installer/src/slot.rs`).
   The file's signed head goes into the slot's last MiB, for verified boot later.

**The lowest security version.** The previous version stays on the disk. If the user goes back to it, it must not take in a version with a hole
that a later one closed. So the file service keeps the highest security version (`user/security-version.rs`) that has worked on this computer, in the file
`/config/keys/lowest-security` in TFS, which no program can reach. It writes there when the kernel says that the system, started from its own disk,
has worked for a minute (the same moment as the new version becomes the usual one), or when the disk is unlocked after that. `updater` gets the number and nothing else, and
refuses a file below it. Without an answer (a locked disk, no files on the disk, a damaged number) nothing is installed. "Update Toren OS" from a stick
does not ask: whoever can start the computer from a stick can also write to its disk.

**What it can reach.** The partition server enforces it (`user/block-serve.rs`): `block-slot` is the slot that the running system was *not*
started from, by what the bootloader told the kernel. The request `BEGIN` makes the menu forget that slot, and only after it is a write accepted. `OFFER`
puts the slot in the menu on trial, and ends the writing. The menu's bytes come from the partition server. `BEGIN` is refused while the running version is itself on trial.
A Toren that was started from a stick or a CD has no such slot.

**The file:** a head of 36 KiB with the manifest and its two signatures (`user/toren-update`), then the sparse system image that is also
in the installer. `make update-file` makes it unsigned. The person with the key signs it with
[`tools/sign-update`](../tools/sign-update/README.md) on a computer without a network. The public keys that a Toren trusts
are the files in [`user/updater/keys`](../user/updater/keys/README.md) when it was built: one since 2026-12-30.
An older Toren has none and refuses every file, so the first one with the key is installed from a stick (`update` in the boot entry "Update Toren OS").

**Is there a newer version?** With the setting `updates.check` on, Toren asks by itself once a day beside the desktop, and is
silent when there is none. `update check` in an ordinary boot asks GitHub at once
([ADR-0058](adr/0058-updates-without-erasing-the-disk.md) section 8). `update-check` then has the network and nothing else. It fetches one file of 72 KiB, the same for everybody, and believes it only if the
notice key signed the notice and the main key the version that it names. It follows GitHub's redirection only to GitHub's own servers over HTTPS.
The notice key is in Toren since 2027-01-02 ([`user/updater/notice-keys`](../user/updater/notice-keys/README.md)); a version from before then says that it cannot check. GitHub signs
the first notice when the first release has an update file. Until then no answer comes, and that too is said after 30 days.
Beside the desktop it remembers the newest notice so far and believes no older one; `update check` does not yet.

`update get` asks the same, downloads the newer version's update file into memory, and hands that to the kernel, which gives `updater` a copy that no
program can write. What the shell or `update-check` writes afterwards changes nothing, so what was checked is what is installed. From there it goes the way of a
file from a stick, with the same checks and the same question. It takes twice the file's size in memory while it runs. The QEMU case `usb-net` gives it a right answer with and without a newer
version, one signed with another key, and one with another version's head. `update-file` also downloads an update: nothing is written without the code, it is
installed with it, and a changed file is refused.

**Not there yet:** asking for a new version by itself, and verified boot. With Secure Boot off, a
person who holds the computer can still change either slot from another system (ADR-0058, section 5).

**Tests:** the QEMU case `update-file` (`tests/update_file.py`) starts Toren from a disk with an `updater` that trusts a key made for that run.
Refused, with every byte outside the Toren partition unchanged: no file, another key, either signature wrong, an older version, a
file cut short, two files, and a wrong code. Then QEMU is killed in the middle of the write, and the old version starts and installs the
update again. Only the idle slot and the menu may have changed. The new version is chosen, writes nothing while it is on trial, becomes the usual one and has the files.
That update also changes the key: its `updater` trusts another one. The file signed with that key, which the old version refused, is then installed, and
one signed with the old key is refused. Then the
`updater` that is released refuses the test key. Last, after a start with a later security version, the version before it no longer installs a file that it would have taken. Not tried on real hardware.

## Open questions

* Whether mode A should also write a small "Toren install record" (version, date, disk GUID) to
  the ESP for later updates and support.
* BIOS (non-UEFI) installs for the test machines: not planned for the first step.

## Implemented in 0.5

Mode A (whole disk), from the console (unencrypted until 0.6, encrypted since; see
"Encryption" below). Decided (John, 2026-12-16): one
ISO for everything, no separate installer stick.

* **Boot entry:** "Install Toren OS" in `limine.conf` (never the default; the normal and GUI
  entries never start the installer). Its `install` boot flag makes the kernel start the disk
  driver in install mode and keep the driver's endpoint for `installer`; the file service keeps
  its files in RAM in that boot. In any other boot `installer` gets no disk capability and only
  explains how to reach the install entry (test `install-refused`).
* **Which disk:** the only one, the one whose number is typed ("Several disks" below), or the USB disk ("On a USB disk" below).
* **Confirmation:** `install` lists the disk (model, size, table, partitions), what will be
  destroyed, the new layout and a note that the next question is encrypted or not, and ends with the exact command to
  type: `install <code>`, a four-character code (case and spaces ignored). The kernel makes the
  code from its entropy source on first use, keeps it for the boot and passes it to the
  installer before the typed text (`<code> <typed>`). The typed code is the confirmation;
  anything else writes nothing (test `install-cancel` types a wrong code, image hash
  unchanged). The code guards against a reflexive install, not an attacker.
* **ESP image** (since 2026-12-23 two images, see "Two system slots"): `make esp-image` builds a 256 MiB FAT32 image with mtools (checked with
  `fsck.fat -n`) and packs it sparse (`tools/esp_sparse.py`); it was built into the `installer`
  program until 2027-01-01, and is now a boot file beside it ("Two system slots"). The ESP's `limine.conf` is the ISO's without the install
  entry.
* **Write order:** as in "Mode A" above, each step flushed: erase the table, write the ESP image
  and compare it byte for byte when read back, format TFS (encrypted: open it again with the
  recovery key and with the password; not encrypted: mount it again), write the table
  (backup first, protective MBR last), read it back. The driver serves only the two planned
  partitions, and only after the erase.
* **Every boot from an unencrypted pool** (choice 2, or a 0.5 test install) prints "WARNING
  this disk is NOT encrypted: anyone with the disk can read it". An encrypted pool is locked at boot until `unlock` opens it
  (docs/TFS.md).
* **Tests:** `install-virtio` (blank disk), `install-ahci` (Windows-like disk filling a SATA
  disk) and `install-nvme` (the same disk on NVMe): install, `sgdisk -v`, ESP checked from the host, then two boots from the disk alone with
  OVMF and no ISO (only the system slot's boot line and kernel are changed to run the test); the second must read the
  file the first wrote. Since 0.6 the test answers the questions from the installer's output
  (it reads the 24 words off the screen and types four back; `install-ahci` first types a wrong
  word and two different passwords), each disk boot finds the pool locked and unlocks it with the
  chosen password, and the Toren partition must not contain the test file's text in plain.
  `install-cancel`, `install-refused`, `install-plain`. `install-by-hand` installs from the unchanged ISO with a
  keyboard, and starts the unchanged disk (docs/TESTING.md, "Three kernels"). Not yet: `install-crash`,
  `install-4kn`.

### Beside another system

Mode B (2026-12-30), in the same boot and program. `install` shows the partitions with their names from the partition table, how much space
is free in one piece, and the code. After the code come at most two more questions than before: beside what is there or the whole
disk, and how many GiB Toren gets (2 or more, Enter takes all). Both are asked only when there is something to choose: a free space of the
minimum size, and at least 4 GiB of it. The size is asked in mode A too, so a new disk need not be all Toren's. When any of them
was asked, the whole plan is shown last, with what is created, what is not changed and what is erased, and the same code is typed under
it. Until then nothing is written.

**The size is final.** TFS cannot grow or shrink a pool. Several free spaces are not put together: the largest one is used.

**The partition server decides, not the installer.** `SPACE` finds the space, and `PLACE` takes a part of it that starts where the space
starts, with the checksum of the table that the person saw. From there the server serves the four new ranges and nothing else, and
`TABLE` adds four entries in the free places with the lowest numbers. Every other entry stays byte for byte the same.

**Partition numbers.** Other partitions may have number 1 and the rest, so an installed disk is known by its layout: the start partition, slot A,
slot B and the Toren partition, each of its type, one right after the other. Two places on the disk hold a number, because Limine counts
partitions:

* The start menu names the slots. When they are not 3 and 4 its second line is `# partitions 7 8`. On a disk with
  Windows the next line is `# windows`.
* The menu in each slot names the start partition, for `toren/boot.conf`. The image has it as `boot(001)`, always three digits, and a
  locator in the slot's reserved sector 16 says where that menu lies (`tools/esp_sparse.py`). `install`, `update` and `updater` write the
  number there when it is not 1, before the block that makes the slot startable. So a disk with Toren alone holds the image unchanged. An
  image without the locator, from before this, is refused on a disk where the number is another.

The program for Secure Boot (`boot/selector`) finds the slots by their place instead.

**Which system starts.** The other one, until Toren is first in the computer's list: "Boot entry" above. After that Toren's start menu
comes first, and has Windows in it.

**Tests.** `install-beside` (`tests/install_beside.py`): an 8 GiB disk laid out as Windows leaves it, with 5 GiB free in the middle. A cancelled
plan changes no byte; an installation of 3 GiB leaves every byte outside its own partitions and the table as it was, also after a second
copy that was cut off; a cut between the copies is finished; the disk starts alone; from a list with Windows first, Toren is put first, starts
Windows once from its menu, and itself the time after (Windows is a small program at the place and with the name that Windows has); and an update goes into slot B and becomes the usual one.
Host tests in `user/gpt.rs` cut the table's writing off after every single write, with sectors of 512 and 4096 bytes. Not tried: a real computer, and a real Windows.

### Several disks

With one disk everything is as above. With more, `install` lists them all, each with a number, model, size, transport,
partitions and the names of the volumes on them. `install 2` shows the plan and the code for disk 2, and `install 2 CODE` goes on.

* A code without a number is refused. The code is the same for all disks, so the number is typed each time and decides which one.
* With several disks the finished plan, which names the disk, is always shown and confirmed with the code once more.
* `update` takes the only disk that has Toren. When there are several it lists them and asks for a number.
* No other disk is written to. At the next start the disk that the computer started from is used (docs/STORAGE_DRIVERS.md, "Which disks are
  served").
* USB disks are not in the list. They have their own boot entry, below, which does not start the drivers of the disks inside.

**Tests.** `install-disks` (`tests/install_disks.py`): three disks on two kinds of controller. The names are shown, a wrong or missing number changes
nothing, two installations end up on the disks that were chosen, each starts with its own files, and every byte of the disks that were not
chosen stays the same. Not tried on a real computer.

### Partitions

Before Toren is installed, or without installing it, a person can make partitions in the same boot (`install partitions` lists the commands):

| Command | What it does |
| --- | --- |
| `install new 100 exfat Games` | A partition of 100 GiB (`500m`: MiB, `all`) at the start of the largest free space, with FAT32 or exFAT and a name |
| `install new 200 windows`, `linux` | An empty one, for that system to format: Toren makes neither NTFS nor ext4 |
| `install format 3 exfat Games` | A new file system in a partition for ordinary files |
| `install delete 3` | The partition is taken out of the table |
| `install empty` | A new GPT without partitions, on any disk |
| `install repair` | Makes the table's two copies the same again, after a change that was cut off |

With several disks the number of the disk is first (`install 2 new ...`). `install` shows the free spaces below the partitions.

* **Nothing without the code.** Each command shows a plan that names the disk and the partition, with its size and the volume's name, and says what
  is erased and what is not changed. The code is typed under it.
* **No partition is moved, shrunk or made larger.** To have room beside Windows, make its partition smaller in Windows first.
* **The partition server decides.** `CREATE`, `DELETE` and `PART_DATA` in `user/block-protocol.rs` name the checksum of the table that the person saw, and a table that
  is not the same is refused. A new partition's ends are cleared, so nothing that was there once is taken for its contents.
* **A power cut** leaves the old table or the new one in one of its two copies. While the first one is whole it counts, as in every other system, so the change is
  undone; else it is finished. An empty partition can be left when it happens during formatting: format it again.
* Only an intact GPT is changed. On an MBR disk nothing but `install empty` works.
* TFS is not offered: Toren uses one Toren partition, the one that the installation makes.

**Tests.** `install-partitions` (`tests/install_partitions.py`): refused and cancelled commands write nothing; partitions are made, formatted and deleted, and pass
`sgdisk -v`, `fsck.exfat` and `fsck.fat`; a cut-off change is undone; and Toren is installed in what is left without a byte changed in the others. Not tried: a real computer, or
Windows with a partition that was made here.

### The window

"Install Toren OS" starts the desktop with a window that installs (`apps/install-toren`); "Install Toren OS (text)" is the installer with commands that the
sections above describe. Both use the same installer, `user/installer`, with the same checks and the same order of writing.

* **Steps:** language, keyboard and city; the network; what Toren can do with the computer's devices; the disk; Toren's place and size; programs; the password; the recovery key, of which four words are typed back; and a list of
  everything that is created, erased and left alone, also the disks that are not touched. A line at the foot says that nothing has been written yet.
* **Place:** beside what is there (the largest free space), the whole disk, or a table of the partitions, where they are also created, deleted and formatted. The
  table is a plan (`user/toren-setup/src/plan.rs`): the disk stays as it is until the end. The text installer's commands act one at a time instead.
* **Only change the disk:** the same table of partitions and the same list and code at the end, without installing Toren. The steps about programs, password and recovery key
  are left out. An order without a place for Toren (`Order.area` is `None`) makes the installer do the changes and nothing else, on any disk that has a whole partition
  table or none. Afterwards the window goes back to the disks, so Toren can be installed next.
* **One order.** The window has no way to a disk. It asks the installer over protocol 19 (`user/toren-setup`), which the kernel connects them with, and sends one order with
  all the changes, Toren's place, the password and the code that the person typed. The installer looks at the disk again, compares it with what the
  window was shown (its size and the checksum of its partition table), and refuses anything that does not fit before it writes. The partition server checks every change once
  more.
* **Starting it takes time.** The kernel copies the installer, with the whole system in it, before the window is there: seconds on a slow computer. The
  desktop waits up to 30 seconds for that.
* **The window can be closed** during the installation, which goes on. A new window shows how far it is. There is one installer at a time: while
  the window's runs, `install` in a terminal is refused, and the other way round.
* **The recovery key** stays in the installer, which gives the window the words to show. The window forgets them and the password when the installation begins.
* The language and the keyboard change at once, in RAM: this boot has no disk of its own for settings. They and the time zone are written in the new disk's settings, which the
  desktop follows; `toren/boot.conf` has the first two as well, for the password prompt.
* **How far it is:** the percent of the apps is how much of their bundle is done. How long the other parts take is not known: there something moves as long
  as the installer answers.
* **The last page** has the button "Restart". The kernel gives this installer the capability `power` for it (ABI `installer-power`), and it restarts only after an
  installation that is done. The system runs from memory, so the stick can be out by then.
* **Network:** this boot starts the network service and the driver VM (docs/DRIVER_VM.md), so a cable, a USB adapter and Wi-Fi work as on an installed Toren. The
  other boots that install have no network. Nothing in the installation needs one: the page shows that it works, and that a Wi-Fi password is right. The network that was
  joined goes to the new disk (`/system/secrets/wifi`, [ADR-0048](adr/0048-remembered-wifi-networks.md)), and the installed Toren joins it at its first start. An open network
  is not remembered, as in ADR-0048, and one that hides its name cannot be typed here.
* **A network card that the computer cannot shield fully** ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)) is not used while installing, whatever is chosen: there is no saved answer yet, and the
  disks of the computer are in reach. The page says so. Whether the installed Toren may use it is asked on the last page.
* **Devices:** graphics, sound, network, disks and USB controllers, with what the kernel says about their drivers in this start (`sys_info`, kind 9, the only kind that the window can ask for).
  It tells before the installation that, for example, a RAID controller or a Wi-Fi card has no driver. One whose driver is too large to come with Toren says "Its driver is fetched later"
  ([ADR-0071](adr/0071-graphics-sound-and-other-devices.md), section 3). What is on USB, as Bluetooth and cameras, is not listed.
* **Drivers:** only if a device needs one that is fetched, the page with the programs has a box for that, which is ticked. The answer goes to `/system/drivers/fetch` on the new disk, where the installed Toren's
  service for drivers reads it ([DRIVER_VM.md](DRIVER_VM.md), "Driver packages"). It can be changed in Settings. Nothing is fetched during the installation.
* **Programs:** Proton for Windows games, and Firefox. They are not fetched during the installation, which would take many minutes longer and need a network. The installer
  notes them as files in `/apps/.wanted` on the new disk, with the chosen language in them, and the package service of the installed Toren fetches them when it reaches the server
  ([ADR-0065](adr/0065-an-app-library-with-flathub.md)): the first attempt 15 seconds after the desktop has started, every 15 seconds until there is a network, and with longer pauses, at most 10 minutes, if the server
  does not answer. The list of apps comes first, so that the app library has something to show meanwhile, and Proton, by far the largest, last. Until a program is here, the Apps menu has it with "(being fetched)"
  after its name, and a click opens the app library, which says how far it is. The last page of the installer tells about this, and so does a notice on the desktop, once after each start as long as something waits. What the user installs or removes meanwhile goes first. One that the user stops, or that
  does not exist any more, is not tried again.
* **Updates:** on the same page is a box that is ticked from the start: whether the installed Toren looks for a newer version by itself, once a day (John, 2027-01-01; [ADR-0058](adr/0058-updates-without-erasing-the-disk.md) section 8).
  The installer writes it as `updates.check` with the other settings. An installation by commands does not ask, and leaves it off; Settings has the switch.
* **A USB disk and the stick itself:** "Install Toren OS on a USB disk" and "Set up Toren OS on this stick" open the same window, with one disk to choose and no driver for
  the disks inside the computer (the two sections below). The same entries with "(text)" have the commands. On the stick only the whole of it can be chosen, and the window says that the installer on it is erased.
* Left to do: an account with a name; updating is still text.

**A power cut** between two changes of the plan leaves the ones that were done. Toren's own place is taken last, as before, and what was cut off then can be finished
in the window as well.

**Tests.** Host tests of the plan, the protocol and every page in four languages. `apps/check-install-toren.py` installs with mouse and keyboard from the unchanged boot entry
beside a disk laid out by Windows, with a shared partition: not one byte changes before the button is pressed, only the new partitions and the table
afterwards, and the disk starts alone, in the language, with the keyboard and in the time zone that were chosen, and asks for the program that was chosen. Before that it makes a partition on a second, blank disk with "Only change the disk", and at last it installs on the stick that the computer was started from, beside other disks that stay as they are. The computer is
restarted with the button, after the ISO was taken out. Its ISO has a bundle of 300 MB whose app is missing, which the window has to say at the end. `tests/driver_vm_wifi_install.py` joins an imitated Wi-Fi network in the window, with a wrong password first,
and the installed Toren joins it by itself; the password is not in the clear on the disk or in the log. An encrypted disk in a Surface was installed with the window. Not tried: real Windows, a real Wi-Fi card.

### Disks in the running system

The app Disks (`apps/disks`) shows the computer's disks in the desktop of an installed Toren, and makes, formats and deletes partitions on them. Why it may, and who can do what, is
[ADR-0078](adr/0078-disks-are-changed-from-the-desktop.md).

* **The page** is the installer's own table of partitions, with the same limits: no partition is moved or made smaller, NTFS and ext4 are left to their own systems, and only an intact GPT is
  changed one partition at a time. "Toren runs from it" stands beside what cannot be changed. At most seven changes are asked for at once, or as many as the screen has room for.
* **Allowing it.** "Change the disk" writes nothing. The view behind Ctrl+Alt+Del shows the disk, a line for each change, and a code to type. The desktop gets them from the engine over protocol 20 (`user/toren-ask`),
  which is made for other services with such questions too.
* **The engine** (`user/disk-manager`) speaks protocol 19 with the window, as the installer does. The kernel starts it with the window, and there is one at a time. It
  gives each disk's partition server a copy of the disk's table key with each change (docs/STORAGE_DRIVERS.md, "The table key").
* **After a power cut** during a change the disk's line says that the table's two copies differ, and "Repair the partition table" makes them the same, as `install repair` does. In a change of several steps the
  ones before the cut stay.
* When Toren runs from a USB disk, only that disk is shown.
* **A swap partition for a Toren that has none** is the choice "For Toren’s memory" for a new partition. Any free space on the disk that Toren runs from will do, and the size
  that suits the computer's memory is filled in. Toren uses it at once: `swap-service` waits at the partition server until there is one. The partition server makes only one, and only
  on that disk. Like the installer, the engine offers none on a USB disk or a memory card. It uses at most four times the computer's memory,
  however large the partition is. **Free space has to be there already:** an installation that took the whole disk has none, and nothing makes Toren's own partition smaller. Such a
  computer needs a new installation, or another partition to delete.

**Tests.** `apps/check-disks.py`, on disk images: nothing is written before the code or after a wrong one; every write that QEMU saw went to the table or to the new partition, and the disk has a whole
copy of the table after each of them; two disks that a power cut left half changed are repaired; a disk that somebody else changed or that was pulled out before the code was typed is not
written to; a window that closes takes its question with it; and the engine can die between two changes. In that build the engine also tries what it must not be able to
(`user/disk-manager/src/guard.rs`): without a key, with another disk's key, and with the right one for what Toren runs from, and for a swap partition on another disk or a second one.
A Toren without a swap partition gets one and uses it. Not tried: a real computer.

### On a USB disk

"Install Toren OS on a USB disk" is for trying Toren on a computer whose own disks have something else on them. It is the same
installation, with one more setting: `disk=usb` on the boot line. With it the kernel starts no driver for SATA, NVMe, memory cards or
virtio, so **no program in that start can read or write a disk inside the computer**, and none of them can be chosen by mistake. The
installer writes `disk = "usb"` in the new disk's `toren/boot.conf`, so the installed system leaves the computer's own disks alone too,
at every start.

* **Which disk:** the only USB disk, apart from the stick that the computer was started from. That one is recognized by the GUID in its
  partition table, which Limine gives the kernel. If there are two others, none is used: unplug all but one and restart. `install` shows
  the disk's model and size and asks for the code, as always. A stick that cannot be recognized counts as a disk too,
  so then none is used.
* **At a start from the USB disk** Toren looks for the disk with the partition that the kernel was read from, and takes no other. It waits up to
  25 seconds for it. The firmware's boot menu chooses the USB disk: the installer writes nothing in the computer.
* **"Update Toren OS on a USB disk"** updates it from a newer stick and keeps the files.
* **If the disk is pulled out,** nothing more is read or written, also when it comes back, and what was not saved is lost. The keyboard and
  the desktop go on, but restart.
* **Not possible from a USB disk:** `log save`, and `update` with an update file on a stick. Both have to stop the USB driver.
* **One driver has both the keyboard and the disk** (docs/STORAGE_DRIVERS.md, "USB disks"). A flaw in it could give away the disk's password,
  which a driver for a disk inside the computer never sees. The files themselves are encrypted before they reach it.
* **Test:** `install-by-hand-usb`: the stick, the disk and the keyboard on one USB controller, and three disks inside, of which not one byte
  may change. Two USB disks are refused. The disk inside then has the same system with the same GUIDs, and the files must still come from the
  USB disk. A stick put in later is left alone, and the keyboard works when the disk is pulled out. Not tried on real hardware.

### On the stick itself

"Set up Toren OS on this stick" needs no second disk: the stick that the ISO was written to becomes the USB disk of the section above
(asked for by John, 2026-12-29). When the menu has started Toren, all that the installer needs is in memory, so it can erase the stick that it came
from. After that Toren starts from it with room for apps, files and settings, encrypted or not, as chosen during the installation.

* **Which stick:** the boot line says `disk=stick`, and the kernel asks the USB driver for the disk with the GUID that Limine started from, and
  for no other. Two with the same ISO on them: none is used. A stick without a GUID partition table is refused. The ISO must be written to
  it as an image ("DD image" in Rufus), not as files.
* **The same questions and the same code** as for every installation. Nothing is written before the code is typed.
* **The ISO is gone afterwards.** To install Toren from the stick on another computer, write the ISO to it again. If the
  power goes during the installation the stick does not start, and that is the remedy too.
* **Encryption** is chosen here and cannot be switched later ("Encryption" below). Setting the stick up again erases it.
* **Room:** 1.6 GiB at the least, and about 1.4 GB more for Wine.
* **Test:** `install-by-hand-stick`, with another USB disk and three disks inside that must not change. Not tried on real hardware.

### Apps that come with Toren

Windows programs shall run on a new installation without anything to fetch first (decided, John 2026-12-27). So the ISO brings Wine, its
parts for .NET programs (Mono) and for web pages in programs (Gecko), and the runtime that it needs, and the installer puts them on the disk.

* **They are ordinary installed apps** in `/apps` ([ADR-0065](adr/0065-an-app-library-with-flathub.md)), not part of the system in
  its slots. An update of Toren does not carry them, the app library updates them like any other app, and the user can remove them.
* **The boot module `linux-apps.bundle`** (`user/app-bundle`) holds the files as Flathub sent them: the signed index, the list of
  apps and the packed parts. `tools/app-bundle` makes it by installing the apps into nowhere and keeping what that asked for. The
  installer runs the package service's code with the bundle in the place of the server, so it checks Flathub's signature and
  every checksum itself, and trusts nothing on the way.
* **`make iso` fetches them** when the ones in `vendor/` are more than a day old, so a new ISO has new versions.
  `make iso LINUX_APPS=` leaves them out, and so do the builds on GitHub. With Wine the ISO is about 760 MB instead of 130 MB,
  and the apps take about 1.4 GB on the disk.
* **Only the entries that install load the bundle.** The installer reads it where the boot loader put it, so it takes no more memory than
  that, and the window does not wait for a copy. For this `make iso` fills the file's last page with zeros.
* **It is done last, before the partition table is written.** If it fails, or if there is no room, Toren is installed without the
  apps. The last page says why, and the new Toren fetches them by itself when it has a network, as it does with the programs that were
  chosen (not if the disk is too small for them).
* A disk that is updated from the stick does not get them. They are in the app library.
* The apps are in English, as Wine follows the language of its own accord. What the runtime has in the user's language
  comes with the first update in the app library.
* Flathub's key ends on 2027-06-14. An ISO that is older than that installs its apps only as long as the computer's clock is before it.

### Encryption (0.6)

Decided (John, 2026-12-17, decisions A, C, D, F, G), changed 2026-12-18 (John): the first
question is encrypted or not:

    1  Encrypted (recommended) ...
    2  Not encrypted: quicker, for trying Toren out. Anyone who gets the disk can read every file.
    Type 1 or 2 (Enter: 1):

Enter alone is 1. Choice 2 says once that the disk will not be encrypted and that encrypting it
later means installing again (there is no in-place conversion), then installs without the
questions below; test `install-plain`. A person who only wants to try Toren is not met by 24
words; encrypted stays the default, so the privacy promise holds for anyone who presses Enter.
The steps below are for choice 1. The hardware random number and memory checks run before the
question for both choices (an unencrypted pool still gets random IDs and salt). The questions
live in `user/installer/src/ask.rs` and their rules in `secrets.rs` (host-tested), apart from the
disk writing and from the cryptography in `tfs`, so the installer's look and order can change
later without touching either.

1. **Hardware random numbers or no install.** The recovery key, the master key and the suggested
   password come from the processor's generator (`random_fill` must answer `Hardware`); without it
   the installer stops before writing.
2. **Recovery key:** 24 words (BIP-39 list, `tfs::words`), shown in four numbered columns. The
   person writes them on paper (the installer does not save them to a stick) and presses
   Enter; the screen is cleared and four words at random positions must be typed back (the first
   four letters are enough). A wrong word shows the key again. Toren keeps no other copy.
3. **Password:** a five-word suggestion (letters a-z only, so it types the same on every keyboard
   layout), then the password twice, masked. Fewer than 12 characters is allowed only after a
   warning and typing `weak`. A password with other characters must be typed with the layout the
   computer has at boot (the pool, and with it the saved layout, is still locked then).
4. **Argon2id cost:** the kernel passes `argon2-kib` (half the free RAM, at most 1 GiB) and raises
   the installer's page limit as for `tfs-server`; the password slot uses the largest power of two
   that fits, at most 1 GiB with 3 passes (at least 64 MiB, else the installer stops). On a USB disk or stick it is at most
   256 MiB (John, 2027-01-01): such a disk is moved between computers, and one with less memory could not check the password at
   all. Somebody who has the disk can therefore try passwords about four times faster than on a disk inside a computer with much
   memory, so its password should be a long one, as the five suggested words are.
5. **Console:** the shell lends its console to the installer (launcher op 8, ABI 0.31); the
   kernel puts the shell's binding back when the installer ends. The words and the password are
   wiped from the installer's memory after use; note that on a machine with a serial console
   the words also go out on the serial line, like all console text.
