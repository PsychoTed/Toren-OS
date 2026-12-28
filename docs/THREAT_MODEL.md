# Threat model

Which attackers we try to protect against, what real attacks have taught us, and what lies outside
an operating system's control. The guarantees are stated in [SECURITY_MODEL.md](SECURITY_MODEL.md). How the boot chain
is protected is stated in [BOOT.md](BOOT.md).

Starting point: **intrusions will happen.** The goal is to limit and make visible the consequences, not to
claim that it never happens (principle 7).

## Attackers

| Attacker | Example | Within reach? |
|---|---|---|
| Remote attacker via network | Worm, exploit in the network stack | Yes |
| Malicious or hijacked program | Downloaded file, hijacked browser | Yes: capabilities limit what it reaches |
| Buggy or malicious driver | BYOVD, CrowdStrike | Yes, with microkernel and IOMMU |
| Malicious script | Rhai script eating CPU or memory | Yes: resource limits and capabilities |
| Theft of computer | Lost laptop | Yes, with disk encryption (when powered off or locked) |
| "Evil maid" (brief physical access) | Tampered bootloader, restored old disk image | Partially: detect yes, prevent depends on the hardware |
| Firmware and supply chain | UEFI rootkit, backdoor in dependency | Firmware: mostly **outside**. Dependencies: partially (auditing, few dependencies) |
| State with hardware implants or lab | Modified chips, eavesdropping | **Outside** |

## Lessons from real attacks

| Event | What happened | Lesson for us |
|---|---|---|
| Kernel rootkits and BYOVD (ongoing) | Attackers install a *legitimately signed* but vulnerable driver and use it to disable antivirus from ring 0. [1] | A signature does not mean the code is safe. Drivers do not belong in the kernel (K2). |
| CrowdStrike, July 2024 | A faulty content update to a kernel driver crashed approx. 8.5 million Windows computers. [2] | Third-party code in ring 0 = one bug brings down the entire machine. Staged rollout and automatic rollback. |
| BlackLotus, 2023 | UEFI bootkit that bypassed Secure Boot on fully patched Windows 11 by loading an *old, vulnerable, yet still signed* bootloader. [3] | Revocation and anti-rollback from day one. |
| LogoFAIL, 2023 | Image parsers in UEFI firmware could be exploited and bypassed Secure Boot. [4] | Never parse untrusted data in privileged mode. Firmware is an attack surface we do not control. |
| PKfail, 2024 | Many manufacturers shipped firmware with test keys ("DO NOT TRUST") as Secure Boot root. | Secure Boot is never better than the manufacturer's key management. |
| CosmicStrand, MoonBounce, 2022 | Rootkits in the motherboard's SPI flash that survive reinstallation and disk replacement. | An OS cannot protect firmware that is already hijacked. Measured boot can sometimes *detect* it. |
| xz-utils, 2024 (CVE-2024-3094) | Backdoor planted over several years by a "helpful" contributor. | Few dependencies, reproducible builds, `cargo vet`/`cargo audit`, review of contributions. |
| Spectre/Meltdown, 2018– | The CPU leaks data between processes. | Partially outside our control. Microcode and known mitigations: page table isolation against Meltdown, IBPB and VERW ([ARCHITECTURE.md](ARCHITECTURE.md#x86-64-speculation-barriers)). |
| Thunderbolt DMA (Thunderspy, etc.) | Physical device reads memory via DMA. | IOMMU on from the start, no DMA before the driver has been granted permission. |
| Ransomware | Encrypts or deletes data and backups. | Protected snapshots (D4) and external backup. |
| Indexers and previews | File parsers that open all files automatically are a classic attack surface. | Parsers run sandboxed, with capability only to the file they parse. |

## Remaining risks we accept (right now)

- **Hobby project with one developer:** no independent security audit yet. AI-generated code makes it
  cheap to write code but not to trust it. Therefore TESTING.md.
- **Weak randomness without RDRAND:** the kernel falls back to TSC for KASLR if RDRAND is missing. That is weak
  and is displayed by `security`.
- **Pi 5:** no TPM, limited IOMMU, RSA-2048 in the boot chain.

## Outside an OS's control

- Firmware, BIOS and UEFI bugs and firmware rootkits (we can sometimes detect, not prevent).
- Write protection of firmware flash (set by firmware before the OS starts).
- The manufacturer's keys for Secure Boot (PKfail).
- Raspberry Pi's boot chain and its RSA-2048 key.
- CPU bugs and microcode.
- Closed firmware in GPU, Wi-Fi, SSD controllers and Intel ME/AMD PSP.
- Physical lab attacks and hardware implants.
- Disks that lie about data having been written (flush).
- The user giving away their recovery key.

## Physical access and driver guests

Firmware in the platform, including Intel ME and AMD PSP, and firmware in
peripherals run outside Toren's control. A measured boot can detect changes
covered by its measurements.

Disk encryption leaves live keys and data in RAM while a volume is unlocked.
Without active hardware memory encryption, cold-boot recovery of residual
RAM is in scope for an attacker with physical access. On x86, `security`
reports CPU support for Intel TME or AMD SME. Platform support alone does
not report that encryption is active. The intended deployment enables and
verifies the effective mode before claiming cold-boot protection.

For Linux guests, use one VM per trust domain. Network cards and sound already have one each.
Treat virtio-gpu as the highest-risk guest interface under evaluation
because it exposes a large graphics command surface. Device assignment
requires DMA isolation as described in [MEMORY.md](MEMORY.md).

## Sources

1. Symantec/Security.com on BYOVD, https://www.security.com/blog-post/byovd-vulnerable-drivers
2. Microsoft on the CrowdStrike outage (July 2024), https://blogs.microsoft.com/blog/2024/07/20/helping-our-customers-through-the-crowdstrike-outage/
3. ESET, BlackLotus (March 2023), https://www.welivesecurity.com/2023/03/01/blacklotus-uefi-bootkit-myth-confirmed/ , NSA's mitigation guide: https://media.defense.gov/2023/Jun/22/2003245723/-1/-1/0/CSI_BlackLotus_Mitigation_Guide.PDF
4. LogoFAIL, The Hacker News (Dec 2023), https://thehackernews.com/2023/12/logofail-uefi-vulnerabilities-expose.html , overview of UEFI attacks: https://ar5iv.labs.arxiv.org/html/2311.03809
