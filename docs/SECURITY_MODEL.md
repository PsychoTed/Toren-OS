# Security model: guarantees and their limits

This document is not about *which techniques* we use, but about *which guarantees* the system shall
give. Every invariant has an ID. Every implementation must satisfy them, and every invariant shall have
automated tests (see [TESTING.md](TESTING.md)). The threat model is stated in [THREAT\_MODEL.md](THREAT_MODEL.md).

**Status (`main`, toward 0.5):** programs, drivers, services and the shell run in user mode with
capabilities, and I1–I6 and I8 are tested for what exists (capability, IPC and syscall self-tests,
[TESTING.md](TESTING.md)). They do not hold for the system as a whole: I7 needs IOMMU isolation, which not every
computer has, and whose attack tests have only run in QEMU (every machine is Basic, see below). D1 and D2 hold for a disk installed as encrypted. The K-invariants
apply as the table below says. What this gives the user today is listed in the next section.

## Protections: what exists today

Checked against the code on 2026-12-22 (`main` at b76ac40), and the rows about apps, Linux programs, the IOMMU and the virtual machines again on 2026-12-29. A row changes in the same pull request as the code it describes.

* **Works**: in the ordinary system, with the limits named in the row.
* **Partly**: some of it is there, and the row says what is missing.
* **Planned**: not in the running system. A design or a tested library is not a protection yet.

### Between programs

|Protection|State|What it does, and its limits|
|-|-|-|
|No access by default (capabilities)|Works|A program starts with only the capabilities it is given, and each can be made smaller, passed on or revoked ([CAPABILITIES.md](CAPABILITIES.md)). The shell itself is trusted with all files and with starting programs.|
|Sandboxed desktop apps|Partly|An app gets a window, its settings to read and a private data folder, nothing else unless its manifest asks. It cannot list files or see other windows. The manifests of Toren's own kind of apps come only from the system image: other people's cannot be installed yet, but Linux apps can (next rows, [ADR-0036](adr/0036-app-manifests-and-the-apps-menu.md)), and parts of the full policy are not built ([ADR-0027](adr/0027-app-sandboxing-policy.md)).|
|The file dialog is the permission (powerbox)|Works|A system program shows the dialog, and the app gets the chosen file or folder and nothing around it. The Permissions page lists and removes grants ([ADR-0037](adr/0037-powerbox-file-open-and-save.md)). Removing a grant does not take back what was already read.|
|The user takes rights from an app|Partly|An installed Linux or Windows program has switches for the internet, the home network, sound and all of the user's files (off at first, and never the settings, saved passwords or what other apps keep) on its Permissions page, and the user is asked before one reaches the home network for the first time. Off ends its connections at once, and the choice stays after a restart. On a computer that lends its graphics card, only Proton has it until the user says so for another app. A list from the Apps menu shows what every app may do, by app and by right. Tried in QEMU. Toren's own apps have the same switches: Weather for the internet and Music for sound ([ADR-0065](adr/0065-an-app-library-with-flathub.md#what-an-app-may-do)).|
|Linux programs in ring 3|Partly|Translation runs inside the program's own process, without a Linux kernel. The program gets the folder `/linux`, or as an installed app folders of its own ([ADR-0065](adr/0065-an-app-library-with-flathub.md)), its terminal, and no more rights than a native program. What programs share after `fork` is in a service that checks what each process has (ADR-0051). All programs of one `linux` command have the same rights, until one locks itself in, with `chroot` to an empty folder as Chromium does or with a filter for system calls (`seccomp`) that lets it open no files as Firefox does ([ADR-0063](adr/0063-confining-chromiums-processes.md), all six steps): then its process gives up the capabilities for its folders, the keyboard and the terminal, gives up the kernel calls it no longer needs (`give_up_syscalls`, so that even its own runtime cannot make them), and the services answer it only about what it holds. A filter by itself is not counted as protection, since it runs in the program's own process: what it stops beyond files, names, input, terminal, other programs and network, such as making new processes, holds only until the program is taken over. Chromium and Firefox run with the lock as apps with folders of their own, in QEMU. A hostile test program that goes past the library and calls the kernel and the services directly fails to get out (step 5), in the locked process and in a copy it starts. Of the namespaces that a program can ask for, those for users protect nothing, those for numbers keep it from sending signals to programs outside, and those for the network take the network away. Only x86-64 programs ([COMPATIBILITY.md](COMPATIBILITY.md#on-toren)).|
|Scripts (Rhai)|Works|A script runs in a process of its own with no access to files or devices, and with limits on time, memory and depth ([ADR-0040](adr/0040-rhai-script-runner.md)).|
|Images and theme files read in isolation|Partly|Each is parsed in a process that has only its input and output. The image decoder is fuzzed in CI. See "Parsing untrusted data" below.|

### What the user can trust on the screen

|Protection|State|What it does, and its limits|
|-|-|-|
|Window frame drawn by the system|Partly|The compositor draws the border outside the app's pixels, and the title bar of every window whose app does not draw its own ([ADR-0070](adr/0070-apps-draw-their-own-header-the-system-is-gold.md)), so an app can neither draw nor hide the border. A title bar is no sign of trust. System dialogs always have the system's title bar and carry the word "System" there, and themes cannot change that ([ADR-0024](adr/0024-window-decorations.md), [ADR-0043](adr/0043-themes-change-looks-never-trust.md)). An app can still paint a copy *inside* its window: only the outer edge counts. The border does not show an app's sandbox or volume yet.|
|Full-screen notice|Partly|Shown for three seconds, and an app cannot cover it. It cannot be called back yet, and does not name the app ([#644](https://github.com/PsychoTed/Toren-OS/issues/644)).|
|Secure attention key|Works|Ctrl+Alt+Del or Super+Esc always opens the system's own view, and no app receives the keys ([ADR-0025](adr/0025-secure-attention-key-and-display-path.md)). It protects against apps, not against a compromised compositor, input driver or kernel.|
|Less protection needs the user|Works|The page Security in Settings shows which protections cost speed or a network card. Any program that may ask can add protection, but taking some away waits until the user types the password behind Ctrl+Alt+Del ([ADR-0028](adr/0028-settings-storage-and-themes.md) section 8). The choices are how the threads of a core are shared, the barrier between programs, the kernel's protection against Spectre v2, and the network cards. It does not protect against a compromised compositor or file service, nor against somebody with the disk in hand: the file with the choices is not encrypted.|
|Late clicks on system dialogs|Works|A system dialog ignores clicks and keys until it has been in front for half a second, so an app cannot trick a double click into it.|

### Memory and the kernel

|Protection|State|What it does, and its limits|
|-|-|-|
|Drivers and file systems outside the kernel|Partly|USB, disk, touchpad, partition and file system code run as ordinary processes, and the kernel loads no modules. If one crashes, the kernel goes on, and what it served is gone. The PS/2 keyboard is still in the kernel, and without IOMMU use a driver that does DMA is trusted. The IOMMU is used with Intel VT-d and AMD-Vi.|
|Never writable and executable (W^X)|Works|For the kernel and for programs, also through other mappings of the same kernel page. Pointer tables become read-only after start. A native program runs only the code in its own file. A Linux program can also turn its data into code, as on Linux, but no CPU can write to a page while another can run it ([ADR-0047](adr/0047-code-made-while-a-program-runs.md), [ADR-0061](adr/0061-files-are-loaded-when-a-program-touches-them.md)).|
|Random memory layout (KASLR, ASLR)|Works|The kernel gets a new address at each boot, about 19 bits. A program's code, stack and own mappings get new ones at each start, about 31–34 bits. Programs linked at a fixed address keep it, which includes many static Linux programs.|
|The kernel cannot run or read program memory by mistake (SMEP, SMAP, UMIP)|Works|Where the CPU has them. The bits are pinned and checked. `security` shows the state.|
|Guard pages, zeroed memory, overflow checks|Works|Below stacks and before the heap, for every new owner, and in release builds.|
|Barriers against CPU leaks|Partly|IBPB between programs, unless the user turns it off for speed, and buffer clearing (`VERW`) on affected CPUs. AMD's Zen 1 is told to leave nothing of a program's divisions for the next (not tried on such a computer). On Intel CPUs open to Meltdown a program runs without the kernel in its page tables ([ARCHITECTURE.md](ARCHITECTURE.md#page-table-isolation-meltdown-dos-247)); no attack has been run against it. Meltdown can still reveal where the kernel is. Web pages in a browser that locks in its processes, and virtual machines, never share a core with anything else at the same time; ordinary programs do, unless the user chooses otherwise ([ADR-0075](adr/0075-the-threads-of-a-core.md)), and can then spy on each other. Chromium locks in its web pages. Firefox does not on Toren, so its pages have neither a core for themselves nor a sandbox (DOS-306, [#1144](https://github.com/PsychoTed/Toren-OS/issues/1144)). A program can run beside the kernel unless the user has chosen one thread per core, and on Intel processors with L1TF, MDS, TAA or MMIO Stale Data it can then read what the kernel handles. The kernel is protected against Spectre v2 from Linux and Windows programs and virtual machines where the processor has IBRS. Toren itself marks those programs, and they cannot undo it ([ADR-0076](adr/0076-foreign-code-is-marked-by-toren.md)). It is not protected from Toren's own programs on processors that need it at each entry: only the level Locked covers those. On AMD Zen 1 and Zen 2 a barrier at each way in does it instead, and closes Retbleed too (DOS-315, [#1178](https://github.com/PsychoTed/Toren-OS/issues/1178); DOS-324, [#1198](https://github.com/PsychoTed/Toren-OS/issues/1198)). Older AMD processors without IBRS are open to both. AMD's Zen 3 to Zen 5 are open to TSA until the computer's firmware has new enough microcode; `security` says so ([ARCHITECTURE.md](ARCHITECTURE.md#x86-64-speculation-barriers)).|
|Device isolation (IOMMU)|Partly|Intel VT-d and AMD-Vi: a device reaches only the memory that its driver was given ([ADR-0062](adr/0062-devices-reach-only-their-drivers-memory.md)). It sends only the interrupt that the kernel gave it, if the unit can check that; `security` says so. Devices that can reach each other past the unit are named in the log and not protected from each other. Integrated graphics that has a unit of its own is left out; no program is given it. From when the boot loader hands over until Toren turns the units on, a device can reach memory. AMD's units let system management interrupts (SMI) through unless the firmware has set up a filter for them. On real computers it has been on while Wi-Fi and sound worked, with Intel's and with AMD's. The attack tests have only run in QEMU.|
|Drivers from Linux in a virtual machine|Partly|Linux gets USB devices for the network, over Toren's own USB driver, and never sees an address of Toren's memory. It also gets the network cards on PCI. A second Linux, without any network, gets the built-in sound controller, only behind an IOMMU ([SOUND.md](SOUND.md)). **On a computer without an IOMMU such a card reaches all memory,** so there the virtual machine does not stop someone who has taken over Linux or the card. The installer says so and lets the user turn the card off ([ADR-0067](adr/0067-lending-a-network-card-to-the-driver-vm.md)). Runs on the ordinary image, on CPUs with VT-x or AMD-V. The kernel that runs the guest is trusted, the guest is not ([DRIVER_VM.md](DRIVER_VM.md)). This is something else than running Linux programs, which needs no virtual machine.|

### Data and cryptography

|Protection|State|What it does, and its limits|
|-|-|-|
|Encrypted disk|Works|AES-256-GCM-SIV, which also detects changed blocks. The installer suggests it, and unencrypted is a choice after a warning. It protects a computer that is off: keys stay in RAM while it runs, and there is no lock screen yet. The start partition is not encrypted ([CRYPTO.md](CRYPTO.md), [INSTALLER.md](INSTALLER.md)).|
|Saved Wi-Fi passwords|Works|Only the service that joins networks reaches them, and nothing shows one. On an encrypted disk they are protected with everything else. On one that is not, they are in an encrypted file whose key lies on the same disk: that hides them from a search, not from someone who takes the disk ([ADR-0048](adr/0048-remembered-wifi-networks.md)).|
|Password and 24-word recovery key|Works|Argon2id makes guessing the password slow. The recovery key is 256 random bits, and there is no back door: lose both and the data is gone.|
|Read the disk without Toren|Works|[`tfs-recovery`](../tfs-recovery/README.md) reads it on Linux, Windows and macOS. A real disk has been tried on Linux only ([#650](https://github.com/PsychoTed/Toren-OS/issues/650)).|
|Post-quantum: stored data|Works|The disk encryption uses only symmetric keys and hashes, with 256-bit keys. No known quantum attack breaks those, and there is no RSA or elliptic curve in it.|
|Post-quantum: signatures and network|Partly|Update files need both an SLH-DSA and an ML-DSA signature ([INSTALLER.md](INSTALLER.md) "Update files"). ML-KEM with X25519 for connections ([ADR-0009](adr/0009-post-quantum-cryptography.md), [ADR-0059](adr/0059-tls-for-programs.md)). No independent audit of the libraries.|
|Random numbers|Works|ChaCha20, seeded from the CPU's generator and timing. Without a hardware source, no keys are made.|
|Snapshots to roll back to|Planned|Built and tested in the TFS library. No command or schedule in Toren uses them yet.|
|Disks left alone|Works|On real computers, a disk without Toren is only read in a normal boot (a blank virtio disk in a virtual machine is formatted). Two things write to one: the installer, after a code shown on the screen is typed, and the shell's `foreign put`, `mkdir` and `rm`.|
|Logs without private data|Works|Only the shell can read the logs. They never hold what programs show or what is typed, nor keys or disk serial numbers, and a crash gives the place in the program, not in memory. The system log can name disks, USB devices and the network address ([ADR-0046](adr/0046-logs-for-crashes-the-system-and-the-hardware.md)).|
|Verified boot, signed updates|Partly|A running Toren installs only signed update files ([INSTALLER.md](INSTALLER.md) "Update files"). Verified boot is for 0.8 ([BOOT.md](BOOT.md)). Until then, someone with the computer in hand can replace the kernel, and Secure Boot must be off.|

## No security marketing

Toren OS does not promise more than it can keep. Every claim in the documentation shall state its
preconditions. Formulations such as "cannot", "always" and "truly" are used only when
the preconditions stand alongside them.

## Invariants for capabilities and processes

|ID|Invariant|
|-|-|
|I1|A process never gains access to an object without a valid capability to the object.|
|I2|A process cannot expand its own permissions. The only way to gain new ones is for someone who has them to grant them.|
|I3|Delegation never gives the recipient greater permissions than the sender has (only equal or fewer).|
|I4|A capability marked as non-transferable cannot be transferred, neither directly nor via an intermediary.|
|I5|When a capability is revoked, all capabilities derived from it lose their effect before the revoke call returns.|
|I6|A process cannot read or write another process's memory without an explicit capability to shared memory.|
|I7|A driver cannot read or write memory outside its assigned regions, neither via the CPU nor via DMA (presupposes IOMMU, see below).|
|I8|Malformed syscalls and IPC messages cannot crash the kernel. They return an error code.|
|I9|No program gets more permissions simply because the user who started it has them (no ambient authority).|

## Invariants for the kernel

|ID|Invariant|Status|
|-|-|-|
|K1|No page is simultaneously writable and executable in the kernel's address space (virtual W^X), and no executable physical page in the kernel is writable via any alias, e.g. HHDM (physical W^X, ADR-0015).|✅ checked by `audit()` and `selftest` (physical W^X since the fix after 0.2)|
|K2|No loadable modules in ring 0. All code in ring 0 is part of the signed kernel image.|partially: there is no module loader, but the image is not signed yet (0.8)|
|K3|Memory is zeroed before being handed out to a new owner.|✅ for pages and heap|
|K4|The kernel never reads or executes user memory by mistake (SMEP/SMAP on x86, PAN/PXN on ARM).|partially: on if the CPU supports it|
|K5|`unsafe` exists only in modules that are listed and audited (see TESTING.md).|plan|

## Invariants for data

|ID|Invariant|
|-|-|
|D1|User data at rest is encrypted with authenticated encryption. Tampered blocks are detected on read.|
|D2|A (key, nonce) pair never encrypts two different plaintexts, even after restoring snapshots, cloning or restoring the entire disk image. See [TFS.md](TFS.md).|
|D3|With the recovery key, data can be read without Toren OS (`tfs-recovery`, open format).|
|D4|Snapshots can be deleted only via a capability that ordinary programs never get.|

## Promises and their preconditions

The first version of the architecture documents was too categorical in several places. Here are the corrections.

|Earlier formulation|What actually applies|Preconditions and exceptions|
|-|-|-|
|"Intrusions do not survive reboot"|Malicious code cannot remain in the **system volume** after reboot, since it is verified.|Malicious code can remain in writable user data, configuration, autostart settings or in firmware.|
|"You can always roll back"|You can roll back to a snapshot that remains and is intact.|Presupposes that the disk works, that the snapshots have not been deleted by someone with permission to delete them, and that the attacker has not had System Owner permissions. Snapshots are not backup.|
|"CoW always gives a consistent state"|After a power loss, the filesystem is in an earlier committed state.|Presupposes correct write order, that `flush`/FUA is respected by the disk, and working hardware. Disks that lie about flush can destroy any filesystem.|
|"Hijacked firmware gives wrong TPM measurement"|Changes in the parts measured *after* the root of the measurement chain give a wrong measurement.|If the root of measurement (e.g. the earliest part of firmware or Boot Guard) is compromised, measurements can be forged.|
|"Destroying the volume key truly erases the volume"|Data becomes unreadable to anyone lacking a copy of the key.|Presupposes that no copies of the key remain: not in old key packages, backups, memory dumps or with an attacker who has already read it.|
|"If a driver crashes, the machine lives on"|The kernel and unrelated programs live on.|The function the driver provided may be gone. If the disk driver crashes, unsaved data may be lost.|
|"Your data is yours even after intrusion"|Integrity and availability can be restored from snapshots.|**Confidentiality cannot be restored.** Code running as the user while the volume is unlocked can read what the user can read. Capabilities and separately locked volumes limit how much.|
|"Drivers cannot own the machine"|A user-mode driver cannot access memory outside its capabilities (I7).|Requires enforced DMA isolation and interrupt remapping for Full. Pi 5 has limited IOMMU support. Hardware bugs in the device itself are outside the model.|

## Hardware security tiers

The owner selected two tiers on 2026-12-13. Their driver-side design is
defined in [ADR-0026](adr/0026-user-space-driver-abi.md).

* **Full** requires active DMA remapping with enforced device isolation
  (VT-d or AMD-Vi), active interrupt remapping, TPM 2.0 and enabled
  Secure Boot. I7 applies to CPU access and DMA once the driver isolation
  design is implemented and its preconditions hold. Enable the
  IOMMU early and maintain firmware pre-boot DMA protection when declared.
* **Basic** supports installation and normal operation. DMA-capable
  drivers and devices are treated as part of the trusted computing base.
  The system starts only needed DMA drivers, disables bus mastering and
  hotplug on unused ports at boot, and uses AMD SME where available. These measures leave the DMA part of I7 unenforced on
  hardware without effective IOMMU isolation.

TPM and Secure Boot are not used yet, so every machine is Basic for
now. `security` and `hwinfo` report the tier and its reason (no IOMMU, one that
is off, one that is on for some devices or does not check interrupts, or what else is missing), and `security` how many accesses
and interrupts the IOMMU has stopped, at least: a unit that has no room for another report stops the access without one.
Listing DMAR or IVRS is hardware discovery. It does not
demonstrate active isolation or qualify a system for Full. Tier selection
does not block installation.

## Parsing untrusted data

These are design rules for code that parses data from outside the system: images, fonts, PDF, audio,
archives and later web content. They limit what a parser bug can reach; they do not promise that
parsers have no bugs. File systems follow the same idea in [FOREIGN_FS.md](FOREIGN_FS.md).

The example behind them is FORCEDENTRY (2021), a zero-click iMessage exploit. A PDF named `.gif` was
passed to an image library that guessed the format from the content and supported far more formats
than the caller needed. An integer overflow in its JBIG2 code was then exploited, in a process outside
the BlastDoor sandbox
([Project Zero](https://projectzero.google/2021/12/a-deep-dive-into-nso-zero-click.html)).

1. **Only listed formats.** The caller states which formats it accepts. The content must match one of
   them; the file name or extension never selects or approves a parser. Anything else is rejected
   before a parser runs. Detecting the format from the content is not enough without the list. A format embedded
   in another one (such as JBIG2 in PDF) is a format of its own and must also be listed.
2. **One process per parser, with minimal capabilities.** It gets read access to its input and write
   access to its output, and nothing else: no files, network, input, display or IPC endpoints. The
   receiver treats the output as untrusted and validates sizes and bounds again. `user/image-decoder` is the
   reference ([ADR-0028](adr/0028-settings-storage-and-themes.md), section 6).
3. **Checked arithmetic and fuzzing.** Lengths, offsets and counts from the data use `checked_*` and
   return an error. `overflow-checks` in the release profiles is a backstop that stops the process.
   Every such parser has a fuzz target that runs in CI ([TESTING.md](TESTING.md), "Fuzzing").

**Status:** the image decoder accepts only PNG and follows rule 2. CI fuzzes it
(rule 3, [#638](https://github.com/PsychoTed/Toren-OS/issues/638)). Other parsers of foreign data have not
been audited against these rules.

### Private theme snapshots (GUI-165)

The in-process exception covers only snapshots generated by the settings service
in its private directory. General clients supply validated IDs and typed settings.
They cannot put bytes in the directory. The parser forbids unsafe Rust, allocates
no heap memory, bounds the input at 64 KiB and accepts a fixed schema. The service
applies only validated style keys. CI fuzzes the same parser and checks round trips.

This is a trust assumption, not process isolation. A parser panic could still stop
the settings service. Public files, pasted text, editable files and any new writer
invalidate the exception. Before enabling those inputs, run the parser in a
separate process with only input and output buffers, validate its typed result
again in the receiver and save a freshly serialized snapshot. Never copy foreign
bytes into the private directory for later parsing.

### Isolated theme reader

`user/theme-reader` runs the same strict theme parser in a fresh process for
each request. Its only startup grants are a read-only input object (1–65,536
bytes of data) and one zeroed result page. Neither grant is transferable. The
child checks the grant count and rights. Its only argument is the byte count.
Only the theme schema is accepted. The caller captures and
discards debug output. A two-second deadline and kill-on-close bound the run.

After a clean exit the receiver copies an 80-byte record and the theme's own
ID into private memory. It checks that the ID is a valid theme ID, then the
version, reserved bytes and optional panel height (24–64). It
decodes 18 fixed numeric slots through the settings schema and recomputes
contrast and security colour checks. A failed exit, timeout or malformed
record yields no candidate. The reader API has no persistence operation.

The synchronous reader call belongs in a separate import worker. Never call it
from the compositor main loop. CI checks the compositor dependency tree for
the blocking client. Only the typed outcome should cross back to the UI.

Nonzero exits never authorize reading the result page. Exit codes 2–7 denote
syntax, contrast, reserved colour, file size, string length and integer overflow
respectively. These codes are untrusted hints for localized feedback. Setup
failures, unexpected exits, panic and timeout remain separate from file errors.

Future import and export must use the Powerbox file dialog for user folders.
Keep folder authority out of `settings-server`. Pass only validated settings
through the typed service interface and serialize a new private snapshot.

## What the model does not cover

* Side channels in the CPU (Spectre, etc.). Some known mitigations are used (see "Protections" above for what is missing), and no guarantee is given.
* Physical lab attacks (cooling of memory, bus sniffing, fault injection).
* Firmware and closed firmware in devices.
* Users who voluntarily give away their recovery key or approve malicious programs.

## Open questions

* How is I5 (revocation) formalized when a capability resides in an IPC message that has not yet
been delivered? Proposal in [CAPABILITIES.md](CAPABILITIES.md).
* Should the invariants be modeled formally (TLA+ or Lean) for the capability system? Worth trying on a
small scale when 0.5 is designed.

