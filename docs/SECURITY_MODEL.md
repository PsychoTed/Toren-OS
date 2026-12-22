# Security model: guarantees and their limits

This document is not about *which techniques* we use, but about *which guarantees* the system shall
give. Every invariant has an ID. Every implementation must satisfy them, and every invariant shall have
automated tests (see [TESTING.md](TESTING.md)). The threat model is stated in [THREAT\_MODEL.md](THREAT_MODEL.md).

**Status (`main`, toward 0.5):** programs, drivers and services run in user mode with capabilities,
and I1–I6 and I8 are tested for what exists (capability, IPC and syscall self-tests, [TESTING.md](TESTING.md)).
They do not hold for the system as a whole yet: the shell still runs in the kernel, and I7 needs IOMMU
isolation that does not exist (every machine is Basic, see below). D1–D4 apply to the TFS library's
design and tests, but the running system writes unencrypted TFS until 0.6. The K-invariants apply as
the table below says.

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
|K2|No loadable modules in ring 0. All code in ring 0 is part of the signed kernel image.|✅ (there is no module loader)|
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

I7 driver isolation is not yet implemented, so every machine is Basic for
now. `security` and `hwinfo` report the tier and its reason (no IOMMU, or
an IOMMU that Toren does not enforce yet). Listing DMAR or IVRS is hardware discovery. It does not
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

**Status:** the image decoder accepts only PNG and follows rule 2. It is not fuzzed yet
([GUI-162](https://github.com/PsychoTed/Toren-OS/issues/638)). Other parsers of foreign data have not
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

* Side channels in the CPU (Spectre, etc.). Known mitigations are used, but no guarantee is given.
* Physical lab attacks (cooling of memory, bus sniffing, fault injection).
* Firmware and closed firmware in devices.
* Users who voluntarily give away their recovery key or approve malicious programs.

## Open questions

* How is I5 (revocation) formalized when a capability resides in an IPC message that has not yet
been delivered? Proposal in [CAPABILITIES.md](CAPABILITIES.md).
* Should the invariants be modeled formally (TLA+ or Lean) for the capability system? Worth trying on a
small scale when 0.5 is designed.

