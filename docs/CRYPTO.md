# Cryptography

Status: decision and design. Built and used by the installer and the file service: block encryption with
AES-256-GCM-SIV, BLAKE3 checksums, key slots with Argon2id, the master key and the 24-word recovery key
([TFS.md](TFS.md), [INSTALLER.md](INSTALLER.md)). TLS for programs is built with
AES-GCM and X25519MLKEM768 ([ADR-0059](adr/0059-tls-for-programs.md)). Update files are signed with SLH-DSA-SHA2-256s and
ML-DSA-87, and `updater` checks both (`user/toren-update`, RustCrypto's `slh-dsa` and `ml-dsa`, [INSTALLER.md](INSTALLER.md) "Update files").
Nothing of the boot part is built. The disk format that uses this is stated in [TFS.md](TFS.md),
the boot chain in [BOOT.md](BOOT.md). The decision on algorithms has its own ADR:
[ADR-0009](adr/0009-post-quantum-cryptography.md).

## Status December 2026 (fact check)

* **NSA, December 2, 2026:** advises owners of national security systems to transition to quantum-safe
cryptography *immediately*. The reasons are "harvest now, decrypt later" and that leading AI companies have
informed the US government of discoveries affecting the security of "certain cryptographic systems
used today", a threat NSA distinguishes from the known quantum threat. NSA prioritizes quantum-safe
firmware signatures, hardware roots and crypto agility. \[1]
* **What we do not know:** NSA does not say which systems are affected. The public material is Anthropic's
papers from November 30, 2026: a quantum algorithm against structured lattices (the mathematics behind ML-KEM
and ML-DSA) that is "galactic", meaning far more expensive than known attacks. No key in use becomes
weaker, but 21 cryptographers (CIRG) expect the attack to improve. \[2]\[3]
* **RSA and ECC:** vulnerable to a sufficiently large quantum computer since 1994 (Shor). The estimate for
RSA-2048 is now under one million noisy qubits for roughly a week (Google, May 2025). Today's machines
have roughly 100 to 1,000. \[4]
* **NIST IR 8547** (final October 27, 2026): RSA, ECDSA, EdDSA, ECDH, etc. deprecated after 2030,
disallowed after 2035. \[5]
* A preprint (Luo, 2026) claiming to break ML-KEM has serious flaws according to reviewers. \[6]
* **Implementation bugs are the most concrete risk:** KyberSlash (2024) required patches in most
ML-KEM libraries. \[7]
* The external review (Dec 2026) did not verify the sources above. They are verified here against
the links in the source list, but the 2026 details are fresh and may become nuanced.

**Conclusion:** the answer to unknown weaknesses is not to guess the right algorithm, but to **mix families**
(hash + lattice + classical where cheap) and to **be able to switch quickly**.

## CNSA 2.0: reference, not dogma

CNSA 2.0 is NSA's requirements for national security systems. It is the strictest public profile and
a good reference, but Toren OS is a general-purpose system for an individual owner, with a different threat model
and an entirely different operational organization. We follow CNSA 2.0 where it costs nothing, and deviate
openly where there are reasons. \[8]\[9]

|Purpose|CNSA 2.0|Our choice|Deviation?|
|-|-|-|-|
|Symmetric encryption|AES-256|AES-256-GCM-SIV or AES-256-GCM (see TFS.md), XChaCha20-Poly1305 without AES hardware|No (ChaCha only as fallback)|
|Hash|SHA-384/512|SHA-384/512 for security-critical uses and trust anchors (TFS label and superblock, key material). BLAKE3 for TFS block checksums, where authenticity rests on the AEAD tag (John, 2026-12-11)|Yes, for block checksums: speed (3-12 times SHA-384 per core)|
|Key exchange|ML-KEM-1024|ML-KEM-1024 + X25519 in own protocols. TLS: X25519MLKEM768 as floor, SecP384r1MLKEM1024 where possible (RFC 10024) \[10]|Hybrid, see below|
|Signatures|ML-DSA-87. LMS/XMSS for firmware and software|**SLH-DSA-SHA2-256s + ML-DSA-87** (both must verify)|Yes: SLH-DSA is not approved in CNSA 2.0, see next section|
|Hybrid|Not required, viewed as intermediate step \[9]|Hybrid everywhere|Yes: intentional|

## LMS or SLH-DSA for root and boot

Rev. 2 of the architecture chose LMS for the boot chain, since CNSA 2.0 approves LMS and not SLH-DSA.
The review questioned that, rightly so.

||LMS (SP 800-208)|SLH-DSA (FIPS 205)|
|-|-|-|
|Security rests on|Only the hash function|Only the hash function|
|State|**Stateful.** Each one-time key may be used exactly once. Reuse = the key can be forged|**Stateless**|
|Signature size|Small (a few KB or less)|Large: 7,856 bytes (128s), 16,224 (192s), 29,792 (256s)|
|Signing|Fast|Slow for the s-variants (fractions of a second to seconds). Does not matter for rare signatures|
|Verification|Fast|Fast enough for boot (milliseconds)|
|CNSA 2.0|Approved|Not approved|
|Operational risk|Signing machine breaks, a backup is restored, two developers sign from the same key, a crash mid-signing: all can lead to reused one-time key|No state risks|

**Decision:** SLH-DSA. The mathematically most efficient solution is not the safest in practical operation, and
a hobby project without HSM and state management routines must not carry LMS's operational risk. Size
does not matter for a kernel image or an update manifest. LMS retains an `alg\_id` in the format
and can be used later if the project gets an HSM with a secure counter.

**Combination:** SLH-DSA-SHA2-256s + ML-DSA-87, both must verify. SLH-DSA protects if lattices fall,
ML-DSA-87 protects against a bug in the SLH-DSA implementation and is CNSA-approved. The same combination
is used for root key, boot components and updates, so there is a single signature format to
audit. Total signature size approximately 34 KB per signed object.

## Key hierarchy (shared across DESIGN, TFS and BOOT)

```
 Password ──Argon2id──► KEK\_pass ────┐
                                     ├─(wraps, separately)──► Master key (random, 256 bit)
 Recovery key (24 words) ────────────┤                          │
   ──HKDF-SHA-384──► KEK\_recov       │                          ├─► Volume key A (gen 1, 2, ...)
                                     │                          ├─► Volume key B
 (optional) TPM + PIN ─► KEK\_tpm ────┘                          └─► Volume key C
```

* **The master key is generated randomly** and is never derived from password or recovery key.
The password and recovery key protect separate encrypted copies of it.
* Changing password = re-wrapping the master key, no re-encryption of the disk.
* A new master key (built in TFS: `rotate_master`) gives new volume key generations for everything
written afterwards; data written before stays under its old keys until rewritten. Re-encryption
(built in TFS: `Fs::reencrypt`) rewrites it in bounded, committed steps and then retires the old
generations; snapshots keep theirs until removed.
* The recovery key suffices alone, without the old password.
* 24 words BIP-39 style = 256 bits of entropy + checksum (built: `tfs::words`, BIP-39's English
list and encoding; the words are the key itself, nothing is derived from them as a wallet does). Since entropy is already full, no
Argon2id is needed for it, HKDF suffices.
* Volume keys are random and have **generations** (`key\_gen`) for key rotation.
TFS keeps them in a key table sealed with a key derived from the master key, next to the key slots
outside the tree (TFS.md "Key slots", format in TFS\_FORMAT.md "Key area").
* Each user has their own master key. The system's own configuration lies under System Owner
(see [IDENTITY.md](IDENTITY.md)).
* The key packages and their format are openly documented, so that `tfs-recovery` can read them (principle 1).
* At installation, the user must save the recovery key and confirm it before anything is encrypted.
The installer shows it as 24 words and asks for four of them, at random positions, before it writes
anything (INSTALLER.md, "Encryption"). Keys are made only from the hardware random generator.

### Key slots and portability

Each wrapped copy of the master key resides in a **key slot**. Slots are independent of
each other, and any one of them suffices.

* **The recovery key (256 bits, 24 words) is hardware-independent and always exists.** It works on
any computer and in `tfs-recovery`, without TPM, without Secure Boot and without Toren OS.
* **TPM + PIN is a convenience, never the only way in.** Nothing needed to unlock or
verify the disk may be bound to the first computer's TPM, so that the disk can be moved.
* A portable key (key file on USB or FIDO2 `hmac-secret`) can become an additional slot later.
* Each key slot is AEAD-encrypted with the slot's metadata (type, `alg\_id`, Argon2id parameters,
volume UUID) as associated data. Whoever modifies the parameters on disk gets a failed unlock,
not a weaker one.
* The password and recovery slots are already quantum-safe (Argon2id, HKDF, AES-256). Asymmetric
crypto (ML-KEM) is needed only where someone must be able to encrypt without having the secret.

### Locking: future design concept

**Not decided, not built and no security guarantee.** The idea (John, 2026-12-09): the user shall
control not only *who* may read data (capabilities), but also *when* the data is cryptographically
accessible at all. Three concepts to investigate ahead of TFS integration:

|Concept|What happens|Precedent|
|-|-|-|
|**Standard Lock**|The screen is locked. Keys for the user's normal domains remain in RAM, so background work can continue|Standard screen lock, Apple class C \[13]|
|**Vault Lock**|Keys for selected encryption domains (e.g. a volume with documents) are zeroed on lock. Unlocking requires a key slot again|Apple class A, which discards the class key shortly after locking \[13]|
|**Secure Logout**|All user keys are zeroed, user processes are terminated and the filesystem cache is flushed. Same state as before login|Android Before First Unlock (BFU) \[14], GrapheneOS automatic reboot \[15]|

Requirements if the concept is built:

* **Independent encryption domains shall be lockable without any remaining key being able to open them again.**
If the master key (or any other key wrapping the domain's key) remains in RAM, locking
is pointless: whoever reads RAM simply unwraps the domain key again. The master key must therefore not remain
in RAM after login, or lockable domains must be wrapped by a key that is itself zeroed.
* Locking shall be a sequence in user mode (session service, key service, TFS), not logic in the kernel.
The kernel contributes freezing of processes and revocation of capabilities (microkernel, ADR-0003).
* Zeroing must survive the compiler (`zeroize`) and include copies, e.g. expanded
AES round keys. This shall be tested, not assumed.

Limitations, which shall be stated in the interface:

* **Process freezing and key erasure do not remove data that is already decrypted.** What a program
has read remains in the program's memory, in shared memory and in the graphics card's VRAM (textures, framebuffers)
until the program terminates and the memory is overwritten. Same limit as for capability revocation
(CAPABILITIES.md).
* Protection against DMA attacks presupposes IOMMU (MEMORY.md). Protection against cold boot attacks presupposes
memory encryption (SME/TME), which does not exist yet.
* While the screen is unlocked, none of this protects against code running as the user.
* Programs and network sessions may behave unexpectedly when frozen.

No backdoors and no weakening of locking because it can be abused (principle 1 in DESIGN.md).

## Signature storage

An SLH-DSA-SHA2-256s signature is 29,792 bytes and an ML-DSA-87 signature
is 4,627 bytes. The verifier must read them from mapped memory or use a
streaming implementation. A combined signature does not fit on the
16 KiB kernel stack. Prefer a userspace verifier where the boot stage permits it.

## Boot and update trust boundaries

The target design separates repository metadata, verified boot, measured
boot, and DMA isolation. Repository metadata authenticates releases for
installation. If Toren adopts TUF, its key roles and thresholds apply to
repository metadata. The boot chain still verifies the selected system
volume under the owner's boot trust policy, and the local security-version
floor still governs boot and recovery. TPM measurements can bind automatic
unlock to the expected boot state.

Disk encryption and signatures do not restrict device access to plaintext
in RAM. That requires an active IOMMU with enforced device mappings.
Toren currently discovers x86 IOMMU tables. The DMA isolation design for
userspace drivers is described in [MEMORY.md](MEMORY.md), and boot and
update verification are described in [BOOT.md](BOOT.md).

## Requirements from day one

1. The first thing Toren OS ever signs uses the signature format above. There is never a
version that trusts RSA/ECC alone.
2. **Never write own primitives.** Audited libraries (RustCrypto, aws-lc-rs), constant-time code,
test vectors from NIST.
3. Disk encryption is symmetric and needs no quantum crypto (Grover at best halves
the security level, 256 bits suffice).

## Crypto agility (requirement)

* **Algorithm ID + version** first in every encrypted block, key package, signature and manifest.
* **Room for large PQ objects:** ML-DSA-87 public key 2,592 bytes, signature 4,627 bytes. ML-KEM-1024
ciphertext 1,568 bytes. SLH-DSA-256s signature 29,792 bytes. Fields for signatures are sized for
at least 64 KiB.
* **Multiple signatures per object** (list), so that a transition can be done with overlap.
* **Key rotation and re-encryption in the background** (TFS `key\_gen`).
* **Revocation:** an update of the crypto policy (see below) can forbid an algorithm or key.
The system then refuses to trust anything signed solely with it.
* **Inventory: `crypto status`** (and `--json`) lists every algorithm and key used for disk,
boot, updates and network.

## Signed crypto policy (open item, requirement for 0.8)

An algorithm ID is not enough. If the verifier accepts "any listed algorithm", an
attacker can choose the weakest one, and flexibility becomes a downgrade attack. Therefore the system shall have
a **crypto policy**: a small document, signed with the root key, stating:

* which **combinations** are mandatory per usage (e.g. boot: SLH-DSA-SHA2-256s *and*
ML-DSA-87), not just which algorithms exist,
* which algorithms are **deprecated** (old data may still be read and verified, but nothing new
is signed or encrypted with them),
* which are **forbidden** (nothing resting solely on them is accepted),
* a **policy version number** that may only increase (same anti-rollback mechanism as M in BOOT.md).

Rules that shall apply:

1. The verifier requires the combination the policy specifies for the usage. The object's own `alg\_id` can
never choose a weaker path.
2. **Transition between policies:** a new policy must be signed according to the *old* policy's requirements (and
the new one's), so that an attacker cannot introduce their own policy.
3. A policy with a lower version than the most recently accepted one is rejected.
4. The policy's hash is included in what is measured at boot, and `crypto status` displays active policy and version.

Exact format and where the policy is stored are determined ahead of 0.8.

## Hardware roots, outside our control

Pi 5's built-in secure boot uses RSA-2048 in OTP \[11], and x86 computers' UEFI Secure Boot relies on
RSA-2048 keys from vendors and Microsoft. Our chain takes over as early as possible and verifies
everything thereafter with our own format. The firmware's RSA step is the weak link, and this is stated in
`security` and in [BOOT.md](BOOT.md).

## Open questions

* Does SLH-DSA-SHA2-192s suffice for boot components (half as large signatures), with 256s only for the root key?
* Should network identities (TLS client certificates, SSH) follow the same combination or the standards'?
* HQC (selected by NIST March 2025, FIPS underway \[12]) as a second key exchange family once the standard exists.
* Locking (above): should Vault Lock apply to volumes or directories? Is fast unlock (biometrics, short PIN)
without TPM possible without weakening the requirement for independent domains? Probably not.

## Sources

1. NSA, "NSA Advises Immediate Transition to Post-Quantum Cryptography to Protect Nation" (2 Dec 2026), https://www.nsa.gov/Press-Room/Press-Releases-Statements/Press-Release-View/Article/4662430/nsa-advises-immediate-transition-to-post-quantum-cryptography-to-protect-nation/
2. PostQuantum.com on Anthropic's lattice papers (1 Dec 2026), https://postquantum.com/post-quantum/anthropic-lattice-attack-ml-kem/
3. The Hacker News (Dec 2026), https://thehackernews.com/2026/12/anthropics-ai-discovers-new-attack-on.html
4. Google Security Blog (May 2025), https://blog.google/security/tracking-cost-of-quantum-factori/ , Gidney, https://arxiv.org/abs/2505.15917
5. CSA on NIST IR 8547 (Oct 2026), https://labs.cloudsecurityalliance.org/research/csa-research-note-nist-ir8547-pqc-transition-20261030-csa-st/
6. PostQuantum.com on Luo's preprint (May 2026), https://postquantum.com/security-pqc/luo-ml-kem-quantum-attack-analysis/
7. KyberSlash, TCHES 2025, https://tches.iacr.org/index.php/TCHES/article/view/12046 , Bernstein on hybrids, https://blog.cr.yp.to/20260630-risk.html
8. NSA, CNSA 2.0 FAQ, https://media.defense.gov/2022/Sep/07/2003071836/-1/-1/0/CSI\_CNSA\_2.0\_FAQ\_.PDF
9. Entrust on CNSA 2.0 and NSA's view on hybrid (May 2024), https://www.entrust.com/blog/2024/05/nsa-announces-update-to-commercial-national-security-algorithm-suite-2-0-and-quantum-computing-faq
10. RFC 10024 (Aug 2026), https://datatracker.ietf.org/doc/rfc10024/
11. Raspberry Pi, Security architecture, https://www.raspberrypi.com/documentation/security/security-architecture.html
12. NIST, HQC, https://csrc.nist.gov/News/2025/hqc-announced-as-a-4th-round-selection
13. Apple Platform Security, Data Protection classes, https://support.apple.com/guide/security/secb010e978a/web
14. Android, File-based encryption, https://source.android.com/docs/security/features/encryption/file-based
15. GrapheneOS automatic reboot (secondary source), https://dev.to/onsen/grapheneos-protecting-your-locked-device-from-data-extraction-1bj1

