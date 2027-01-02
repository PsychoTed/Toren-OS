# TFS: Toren File System

TFS was called DFS ("Disruption File System") before the project was renamed to Toren OS. Review
findings DFS-001–012 keep their IDs; decided ADRs written before the rename (e.g. ADR-0010) still say DFS.

Status: the library in `tfs/` implements the format specified byte for byte in
[TFS\_FORMAT.md](TFS_FORMAT.md) (draft, not frozen): CoW transactions, files and directories, volumes,
snapshots, quotas, BLAKE3 checksums, block encryption and key slots, tested with simulated power losses
(TESTING.md). Parts of this document are still target state (see "Build order" and "Open questions").
**TFS is developed as a separate library** (own crate, `no\_std` + `alloc`, with a `std` mode) and is
tested on Linux first. In Toren OS it runs in the user-mode `tfs-server` (0.5), on a RAM pool or a GPT
partition through the storage drivers ([STORAGE\_DRIVERS.md](STORAGE_DRIVERS.md)). Disks installed as
encrypted are encrypted there too. Then millions of operations, corrupted blocks, full disks and
power losses can be simulated without simultaneously debugging the kernel itself, and TFS can become useful as its own
open-source project. Cryptography is stated in [CRYPTO.md](CRYPTO.md).

## Why own filesystem

|Filesystem|License|Strengths|Why not directly|
|-|-|-|-|
|ZFS (OpenZFS)|CDDL|Most proven: checksums, snapshots, encryption, send/receive|Huge and written in C for Unix kernels. Hard to shrink the pool. Encryption reveals volume names and sizes unencrypted|
|btrfs|GPL-2.0|Subvolumes, snapshots|GPL cannot be copied into MIT/Apache code. RAID5/6 is still discouraged \[1]|
|bcachefs|GPL-2.0|Modern design, built-in encryption|GPL. Removed from Linux 6.18, lives as external module \[2]|
|ReFS|Proprietary|Checksums, block cloning|Not open source, no complete specification \[3]\[4]|
|APFS|Proprietary|Containers with shared space|Closed. Precedent for the pool model|
|ext4 / XFS|GPL|Fast, stable|Not CoW, no snapshots|
|RedoxFS|MIT, Rust|CoW, checksums, encryption, written for a microkernel|Less proven, snapshots and pools missing. Study material and possible code source \[5]|

TFS borrows ideas (not GPL code) from ZFS, bcachefs and APFS, and may borrow code from RedoxFS (MIT).

**Honestly about the scope:** CoW, pools, snapshots, authenticated encryption, encrypted metadata,
shrinking, re-encryption, compression, intent log, asynchronous I/O, send/receive and recovery after
power loss are together a project on the order of magnitude of an own kernel. Therefore it is built in steps
(see below), and therefore the format is fixed from the first writable version.

## Pool and volumes instead of partitions

* The disk has one partition (plus EFI/boot). Inside is a **pool**.
* The pool contains **volumes** (system, home, programs, user X). They have quota (max) and reservation
(min), no fixed size. Resizing = changing a number.
* Creating and deleting volumes is immediate.
* The pool can grow and shall **be able to shrink and evacuate a disk** (ZFS's weak point). This requires indirection
in block addresses from the start.
* Each volume has its own key, its own snapshots and its own settings, including
**filename policy**.
* **Quota counts the volume and its snapshots** (John, 2026-12-10): it caps how much of the disk a
volume can take, old snapshots included; the volume's space entry keeps the count exact per
transaction. The sum of quotas may exceed the pool (overbooking, as in ZFS); a **reservation** is
what guarantees a volume its space. The pool keeps a **reserve** (1/32 of the data region, at least
64 blocks) that only removals may use, because a copy-on-write removal writes new nodes before the
old ones are freed and freed blocks wait 32 transactions: without it a full pool could not even
delete. When at least 16 MiB wait, and more than a quarter of what is free, `tfs-server` makes those
transactions itself as soon as nothing else is to be saved, so that a removed app gives its room back
within seconds and not after 32 later changes. The older states can then no longer be mounted, as after
any 32 saves.
* **Snapshot policy** (John, 2026-12-10; policy layer above the format, not built yet): no fixed
number of snapshots in the format. Default retention 24 hourly, 7 daily and 4 weekly; when space
is tight the oldest automatic snapshots are removed first. The user can change all of it.
Restoring single files from an older snapshot is a later step (today: read through a snapshot
handle, or roll back to the latest).

## Filename policy per volume

The policy is a property of the volume, set when the volume is created and stored in the volume's metadata:

|Volume|Default policy|
|-|-|
|Home volume|Preserve case, compare case-insensitively (Unicode default case folding, language-independent), normalize to NFC|
|Linux compatibility|Case-sensitive, no normalizations (byte-exact, like Linux)|
|System volume|Decided by the system (proposal: case-sensitive, NFC, valid UTF-8 only)|
|Development volume|Selectable when created|

The volume stores **which Unicode version and which rules** the comparison uses. A system update
with newer Unicode must never silently change which existing names count as the same. Upgrading a
volume's Unicode version is an explicit action that first checks that no new collisions arise.

## Requirements on the disk format from the first writable version

Even when encryption is disabled during development (`alg = none`), the format shall have all fields, so that
the filesystem does not need to be rebuilt when encryption is turned on.

**Superblock** (multiple copies in a ring, like ZFS uberblocks):
format version, feature flags in three classes (compatible, read-only compatible, incompatible, like
ext4), the pool's UUID, latest committed transaction (txg), pointer to the root tree, checksum.

**Authentication of superblocks and metadata: symmetric, not signatures.** TFS metadata changes constantly
and is written only by whoever holds the keys, so it is authenticated symmetrically: AEAD tags in
the Merkle tree, AEAD-protected key slots and a MAC (HMAC-SHA-384) over the superblock with a key from
the key hierarchy. Before unlocking, a checksum (SHA-384) protects against corruption. An asymmetrically
signed superblock is not introduced without a concrete justified need:

* A signature whose public key resides on the same disk proves nothing, since an attacker replaces both.
* If the key is anchored in TPM, the disk cannot be moved to another computer.
* Signing on every write of the superblock requires the private key to be available all
the time, and SLH-DSA-256s is slow to sign.

SLH-DSA-SHA2-256s + ML-DSA-87 is used for **signed system artifacts**: kernel image, the system volume's
root hash, updates and crypto policy (BOOT.md, CRYPTO.md). The key slot area still receives plenty of
room (proposal: 64 KiB per copy), so that more slots and larger PQ objects fit without a new format.

**Block pointer** (each pointer to a block):

|Field|Purpose|
|-|-|
|Physical address (via indirection table)|Enables shrinking and relocation|
|Logical and physical size|Compression|
|`birth\_txg`|Transaction in which the block was written|
|`alg\_id` for encryption, compression and checksum|Crypto agility|
|`key\_gen`|Which generation of the volume key|
|`salt` (192 bits)|Fresh random number per transaction, see the nonce rule|
|`nonce` (96 bits)|Counter within the transaction|
|`tag` (128 bits)|AEAD tag, or checksum when encryption is off|

The tags in parent pointers form a **Merkle tree**: every manipulation or swap of blocks
is detected on read.

**Transactions:** all changes are collected in transaction groups (txg). A txg is committed only once
the superblock pointing to it is written and flushed. Write order: data → metadata → flush →
superblock → flush.

Others need not wait for the two flushes: `start_commit` writes the transaction and starts the first, and `continue_commit`
takes the next step once the disk is done. What is changed meanwhile belongs to the next transaction, which starts no sooner than
the last one is durable. The order on the disk is the same, and blocks that a transaction frees count as freed by it only when
it is durable. `commit` does all of it at once.

## The nonce rule (formal)

Invariant D2 in [SECURITY\_MODEL.md](SECURITY_MODEL.md): *a (key, nonce) pair never encrypts two
different plaintexts.* The problem the review pointed out is real: a counter saved on disk
goes backward when a snapshot is restored, a volume is cloned or the entire disk image is restored from
backup. Then nonces are reused, and with AES-GCM that is catastrophic (authentication can be forged and
plaintext can leak).

**Construction:**

1. Every time a transaction group is opened, a new `salt` of 192 bits is drawn from the system's
cryptographic random number generator. **The salt is never read from disk and is never derived from anything on disk.**
2. The transaction's subkey is `K\_t = HKDF-SHA-384(volume\_key\[key\_gen], salt, "TFS-block-v1" ‖ volume-UUID)`.
3. Within the transaction, nonce is a counter in RAM starting at 0 and incremented for each encrypted block.
It is saved in the block pointer but is never read back to choose the next nonce.
4. Associated data (AAD) for each block: pool UUID and the pointer's `birth\_txg`, sizes, `key\_gen`,
algorithms, type and level (exact layout in TFS\_FORMAT.md, "Encryption"). The block's place (object,
position, volume) is bound by its parent instead: every pointer, with its tag, sits inside an
authenticated parent block up to the root, so a block moved to another place is never read through
a pointer that authenticates it. Keys are per owner: a volume's blocks use its own key, so a block
moved to another volume does not open either.

**Why it holds:** two encryptions with the same (key, nonce) require the same subkey, hence the same
salt. Salt is drawn fresh at every opening of a transaction, regardless of what the disk contains, so restored
snapshots, clones and restored disk images get new salts for all new writes. With 192-bit
salt and at most 2^40 transactions during a volume's lifetime, the probability of a collision is
roughly 2^80 / 2^193 ≈ 2^-113. Within a transaction, the counter is unique by construction.

**Preconditions (stated explicitly, not hidden):**

* The random number generator must be good: hardware RNG (RDRAND/RDSEED on x86, built-in RNG on Pi 5) mixed with
other entropy. **If sufficient entropy is lacking, TFS refuses to write encrypted** rather than using weak
salts. v0.2's TSC fallback for KASLR is not enough here.
* **Virtual machines:** if a VM is restored from a snapshot of RAM, the random number generator's state may
also be copied. The random number generator shall therefore receive fresh entropy from hardware at every new txg, not
only at boot.
* **Full-disk replay:** an attacker who puts back an old, genuine disk image gets a
genuine old state. That is not detected by encryption, nor by a future superblock MAC, which proves a
superblock genuine but not that it is the latest. **Requirement (external review, 2026-12-11):** if the
threat model covers tampering with the disk, detecting rollback needs trusted state outside the disk
image (for example a TPM NV counter) that is compared at unlock. It does not exist on Pi 5.

## AES-GCM or AES-GCM-SIV

||AES-256-GCM|AES-256-GCM-SIV (RFC 8452)|
|-|-|-|
|If nonce is reused|Catastrophic: forgery possible, plaintext can leak|Leaks only that the same plaintext was written twice with the same nonce|
|Write|One pass|Two passes over the data (slower write, to be measured)|
|Read|One pass|One pass + check|
|Hardware support|AES-NI/ARMv8 Crypto + PCLMUL/PMULL|Same|
|Rust|`aes-gcm` (RustCrypto, aws-lc-rs)|`aes-gcm-siv` (RustCrypto)|

**Decision (John, 2026-12-11): AES-256-GCM-SIV**, for its tolerance of nonce reuse given snapshots,
rollback and power loss. Measured with RustCrypto `aes-gcm-siv` 0.12.1 and `aes-gcm` 0.11.1 on an x86
cloud machine with AES-NI/VAES: sealing 4 KiB blocks 1,952 MiB/s (GCM 2,339), 128 KiB blocks 2,836
MiB/s (GCM 2,703), opening at the same level. The SHA-384 checksum runs at about 490 MiB/s, so it,
not the AEAD, sets the write speed. Without AES hardware both run at 80-90 MiB/s. Toren uses the hardware in
`tfs-server` since [ADR-0060](adr/0060-programs-that-use-sse-and-aes.md). Pi 5 is not measured yet.
Built in format v0.10.

**Earlier reasoning (kept):** the nonce rule above is what provides the guarantee, regardless of algorithm. GCM-SIV gives an
extra safety margin if something in that chain goes wrong (bug, bad randomness). Therefore: **AES-256-GCM-SIV
is the first choice**, provided that measurements in the TFS prototype show that write performance is
acceptable on the target hardware (Pi 5 and a regular x86). Otherwise AES-256-GCM. Where AES hardware is missing:
XChaCha20-Poly1305 (192-bit nonce). The choice resides in `alg\_id`, so it can be changed without a new format.

## Other security

* **Metadata is encrypted too:** filenames, sizes, volume names.
* **Encryption off per volume (John, 2026-12-11; format v0.12).** A volume (cache, scratch, game
images) may be written unencrypted, as long as it stays simple. Never the system volume: otherwise
system files could be changed offline. What it means: no confidentiality for that volume's names and
contents; integrity remains, since its blocks hang off the authenticated pool tree by full 256-bit
BLAKE3 checksums, so an offline change is found as damage, never returned. Its name and policy stay
in the encrypted volume record, with a flag that keeps it so after every remount (format v0.14);
the record of the system volume can never carry that flag. The gain is small on hardware with AES instructions (the checksum,
not the cipher, sets the speed), larger without them (about 80-90 MB/s per core for AES in software).
* **Key hierarchy:** see [CRYPTO.md](CRYPTO.md). Changing password re-wraps a key, not the disk.
* **Key slots (format v0.13, layout in TFS\_FORMAT.md "Key area").** The key area sits outside the
tree, in both key slot regions, so every key is available before the first tree block is read
(mounting walks every subtree). Up to 8 slots each wrap the random master key: the 256-bit
recovery key (always at least one slot; the last one cannot be removed), key files (256-bit keys kept
off the disk) and passwords through Argon2id. The master key seals the key table, which holds a
random key per generation for the pool tree and for each volume; the master key never seals a
block. A pool with a key area counts as encrypted whatever its superblocks say, since they carry
no MAC yet; so formatting an unencrypted pool zeroes both key areas, or a key area left by an
earlier encrypted pool on the same blocks would lock the new one. Argon2id default 1 GiB, 3 passes, 4 lanes (cryptsetup's LUKS2 memory; about 3.3 s on one
2.1 GHz core, measured 2026-12-11); floor 64 MiB and 3 passes (RFC 9106's second recommendation)
for small devices. Password unlock defaults to a per-slot ceiling of 1 GiB and 3 passes.
Callers can choose different ceilings with `open_sealed_with_limits`, within the on-disk
format bounds. `Pool::has_key_area` says whether a pool is encrypted without
handing over the device, and `Fs::try_unlock` gives the device back after a wrong secret (or any
other key area error), so a disk behind a one-client driver can be tried again
(`tfs-server`'s locked state, user/README.md). At boot, the `unlock` program asks for the
password or the recovery words on the text console before the shell or desktop starts
(user/README.md); the installer creates every disk pool encrypted, with a recovery slot and a
password slot (INSTALLER.md, "Encryption"). A slot above either ceiling is skipped before running Argon2id. Slots for TPM + PIN, FIDO2 and ML-KEM come later; each slot has room for an
ML-KEM-1024 ciphertext.
* **Password policy: the user chooses (John, 2026-12-11).** Like GrapheneOS, the user decides how
strong the protection is, and the system is honest about what each choice gives. The default at
installation is a strong passphrase (the installer suggests 5 random words). A weaker password (fewer
than 12 characters) is allowed, but only after a clear warning that a stolen disk can then be
cracked and typing `weak`. A key file or TPM +
PIN can be added. The recovery key is always 256 bits. What this means, precisely: protection of a
stolen disk equals the weakest slot the user kept, and only the default gives strong protection.
The library does not judge password strength; the installer and the settings program carry the
default and the warning. `tfs::words` gives them the pieces: the recovery key as 24 words (BIP-39's
encoding of 256 bits plus an 8-bit checksum; the words are the key, never a wallet seed; typing
four letters per word is enough), and passphrase suggestions drawn uniformly from the same 2,048
words (11 bits per word: 5 words = 55 bits, 4 words = 44 bits).
* **Old key areas still open.** Removing a slot or changing a password rewrites both copies, but an
earlier disk image, a backup of the area, or flash cells the drive has not yet erased still open with
the old secret. A suspected leak of a password therefore calls for a new master key, not only a new
slot.
* **Password change and a new master key.** `replace_slot` puts a new secret in a slot in place
(a password change; the last recovery slot only takes another recovery key). `rotate_master` draws
a new master key, empties every slot except a new recovery key (other slots must be added again,
since the old master key cannot be re-wrapped without their secrets), and gives the pool and every
encrypted volume a new key generation; volumes with encryption off stay so. What it protects,
precisely: everything written after the change uses keys the old master key never wrapped, so an
old secret together with an old copy of the key area cannot read it. Blocks written before keep
their old generation until they are rewritten, and an old copy of the area still opens them with the
old secret until re-encryption has rewritten them and the old generations have left the table.
* **Re-encryption** (built: `Fs::reencrypt`, `Tree::reseal`, `Tree::retire_key_gens`). New
`key\_gen`s apply to all new writes (CoW makes that natural); re-encryption rewrites the rest. It
walks every encrypted volume and then the pool's own tree in key order, a bounded step at a time
(about `budget` bytes of nodes and data held in memory, at least one value), and commits after each
step, so it can run in the background between other work and the space it rewrites is freed as it
goes. Volumes with encryption off are not rewritten. Then it commits once per remaining superblock
ring slot, so no transaction a mount could still choose uses an old generation (rewinding to a state
before the re-encryption is no longer possible, which is the point), and retires every generation
no block of those transactions uses. Each owner's and the pool's newest generation always stays.
After that an old secret with an old copy of the key area opens nothing in the current pool.
**Limits:** snapshots are not rewritten, since rewriting them would break the blocks they share
with the live volume; their old generations stay until the snapshot is removed (retention prunes
them), and a later call retires them. An old disk image or flash cells not yet erased still hold
the old blocks and the old key area; re-encryption cannot reach copies outside the pool. Each step
needs free space for what it rewrites; a block a snapshot still shares stays allocated beside its
rewritten copy until the snapshot is removed, and that growth is not held to the volume's quota
(re-encryption adds no data of the user's). Today
the walk is a library call; scheduling it (idle time, I/O priority) belongs to the system.
* **Crypto-erasure:** destroying a volume's keys renders data unreadable, **provided no copies of
the keys remain** (old key packages, backups, memory dumps).
* **Ransomware:** snapshots can be deleted only with a dedicated capability, with a delay (proposal:
7 days) and confirmation via a secure path (D4).
* **Snapshots are not backup.** Built-in encrypted `send/receive` to external disk or another machine.

## Redundancy

**Core principle: critical metadata is always redundant.** Authenticated encryption and checksums make
TFS refuse to hand out a block where even a single bit has changed (bad sector, bit rot). That is right, but without
an extra copy the block is lost, and if a metadata block is lost an entire tree can be lost. Therefore:

* Superblocks, key slots and tree metadata always exist in at least two copies in distinct locations on
disk, regardless of other settings (compare ZFS ditto blocks \[7]).
* On read error the next copy is read, and the broken one is repaired. Scrubbing does the same for everything.
* When no copy exists, the error shall state which file and which region is damaged, so that the file can
be retrieved from a snapshot or backup.
* RAM errors before encryption are not detected: the data is authenticated as it looks in memory.

**Future options** (not in the first version): extra copies of data on the same disk, mirroring to
another disk, parity (e.g. Reed-Solomon). Copies on the same disk do not protect against the disk failing,
and none of them is backup.

## Recovery without Toren OS

Principle 1 requires that the user can read their data even if the project dies:

* **The format and key hierarchy are openly documented** (this document becomes a complete
format specification when the format is frozen for v1).
* **`tfs-recovery`:** standalone program (Rust, `std`) for Linux, Windows and macOS. Reads a volume
(read-only) with the recovery key or password and copies out files to a regular directory.
Shall be finished and tested **before** any encrypted user data is created (before v0.8).
* Test vectors in the repo: small TFS images with known key and known content, which `tfs-recovery` must
be able to read in every version.

## Wear on flash and hard drives (trade-offs)

Goal: TFS shall work well on both SSD/NVMe/SD cards and regular hard drives, without wearing out flash
unnecessarily. Honestly about what CoW costs:

* **The wandering tree.** CoW never overwrites a block. If a block is modified it gets a new location,
so the parent gets a new pointer and must also be rewritten, all the way up to the root. A single
4 KiB change in a four-level tree can, if committed alone, result in one data block plus four
metadata blocks in two copies: roughly nine times as much written as the user wrote. That is the
biggest risk of write amplification in a CoW design.
* **Countermeasures:**

  1. Transaction groups collect many changes over a few seconds. Shared paths in the tree are written
once per transaction, not once per change.
  2. The intent log (below) means `fsync` does not force an entire transaction.
  3. Large nodes and contiguous extents, aligned to the block size.
  4. **TRIM/discard** for blocks no longer in use. Delayed until no valid superblock in
the ring points to them, since older transactions are needed for recovery after interruption.
  5. Double copies of metadata (Redundancy) double metadata writes. That is a deliberate
cost in order not to lose entire trees on a bad sector.
* **Measured, not promised.** The test disk counts bytes to the device per byte of user data
(write amplification), and the tests have a budget for it, in the same way as the kernel's size.
Measured in the B-tree (December 2026), random changes of 72 bytes (key + value) in a tree with
5,000 entries: **1 change per transaction ≈ 455x, 10 ≈ 218x, 100 ≈ 108x, 1,000 ≈ 25x** (with
17-byte keys since step 7a; with 8 bytes it was 210x, 102x and 22x). That is the
worst case: tiny entries scattered across the entire tree, each modified node 4 KiB in two copies,
plus 8 KiB superblocks per transaction. The numbers show why transaction groups and
the intent log are crucial, and that small random writes (databases) should go to a file where
CoW can be disabled. File data in large blocks gets much lower amplification: 128 KiB values in
dedicated data blocks gave 1.18x with one value per transaction and 1.005x with 64 (step 7a).
* **Comparison:** ext4 writes metadata twice (journal and in-place). F2FS is built for flash and
writes the least on small random writes, and TFS will not beat it there. For databases and
VM images, CoW can be disabled per file (below).
* **Order of magnitude:** a Samsung 990 Pro 1 TB is rated for 600 TB written (TBW) \[8], roughly
20 GB a day for 80 years. Wear is real and shall be kept down, but it is not the case that a
CoW filesystem wears out a modern SSD prematurely in normal use. SD cards endure considerably less.
* **Hard drives:** there fragmentation is the problem, not wear. CoW scatters modified blocks, and every
jump costs a seek (milliseconds). The allocator shall therefore write each transaction
sequentially, keep a file's blocks close together and coalesce fragmented files in the background.
Defragmentation rewrites data, so it is done only on rotational devices, never on flash.
The device type (rotational or flash) selects the allocation policy and can be set manually.

## Disk-backed pools (0.6): media-aware design notes

Design notes and open questions for when TFS moves from the RAM pool to real disks (John's HDD/NVMe
notes, 2026-12-15). **Nothing here is a guarantee or an invariant yet**: each point becomes one only
when it is implemented and tested.

* **Write amplification from whole chunks.** A file is stored in fixed chunks (`chunk_log2`, default
128 KiB), and copy-on-write rewrites a changed chunk whole. A 3000-byte append with one commit
each therefore rewrites up to 128 KiB. tfs-server uses 16 KiB chunks since PR 265; on the 8 MiB RAM
pool that raised the share of the pool small appends can fill from 48 % to 76 %. Fixed chunks suit
hard drives (predictable, sequential); on flash they should not be larger than needed for small
files. Possible next step, like ZFS: a file smaller than the record size is stored as one block of
its own size, and only larger files use full chunks. Keep a minimum allocation unit of 4 KiB
(`BLOCK_SIZE`, like ZFS `ashift=12`) so no write is smaller than a flash page or a 4K sector, which
would force the device into its own read-modify-write.
* **Small files inline (checked in code).** A chunk whose stored length (trailing zeros dropped) is at
most `MAX_VALUE` = 1024 bytes is already stored inline in the B-tree leaf, not in a data block of
its own (`View::store_chunk`). A tiny file therefore costs no extra block or extra read on any medium.
B-tree nodes are 4 KiB (`BLOCK_SIZE`) and an inline value is at most a quarter of that, so a node
always holds several entries. Like Btrfs inline extents, the data then shares a leaf with the file's
other keys (often its inode). Whether the threshold should be tuned against the node size (larger
nodes would allow larger inline files) is open. ZFS goes further with `embedded_data` (up to 112
bytes inside the block pointer); not planned.
* **Ditto copies.** Today the second copy of every node is allocated from a separate cursor that
starts in the middle of the data region, far from the first copy. On a hard drive that means a seek
between the copies on every commit: keep the copy in the same zone (a few MB away) instead. On flash,
distinct logical addresses give **no** guarantee of distinct NAND dies (the controller's mapping is
not visible); a second copy protects against a bad page or block, not against losing the
controller or the device. Since an extra metadata block costs little on flash, one placement
strategy for all media (the hard-drive one, or allocation groups to keep the code simple) is
acceptable.
* **TRIM after the deferral.** Already in place: with `trim` on, blocks freed by a commit go to a TRIM
queue once the deferral has passed, and are discarded before they are reused
(`Allocator::take_trim`, `Tree::commit`). **Open question:** TFS defers frees for 32 commits (the
whole superblock ring, so every transaction in the ring stays mountable). OpenZFS defers for
`TXG_DEFER_SIZE` = 2 transaction groups \[9], so rewinding further back there is best effort. On the
8 MiB RAM pool, frees waiting out the 32 commits held up to 45 % of the pool. Either justify 32
(recovery depth) or lower it: candidates are 4-8 commits, or a deferral that adapts to free space.
On flash, earlier TRIM also gives the controller more spare area, which lowers its internal write
amplification.
* **Media detection without Linux.** TFS cannot read Linux's `rotational` flag. Candidates: an NVMe
device is flash; for SATA, IDENTIFY DEVICE word 217 (nominal media rotation rate) is 1 for a
non-rotating device \[10]; SCSI, SAS and many USB bridges report it in VPD page 0xB1 (Block Device
Characteristics), bytes 4-5, where 1 means non-rotating \[12]. SD cards, eMMC, virtio and anything
unknown get the flash policy by default, with TRIM only when the device supports discard. A manual
setting always wins.
* **Commit interval per medium.** Longer transaction groups collect more changes (fewer seeks on a
hard drive), shorter ones lose less on a crash. It should be a tunable with a per-medium default,
not a hard-coded value (OpenZFS: `zfs_txg_timeout`, default 5 s \[11]).

## Removing a large file

A transaction remembers every block that it frees until it is committed. So removing a file in one transaction took memory that grew with
the file: 54 MiB for one of 2 GiB (TFS-029). `tfs-server` takes away at most 64 MiB of content in one transaction, with 1.8 MiB of memory for any size of file:

* **Removed or replaced:** the first transaction moves a file of more than 64 MiB to the hidden folder `/config/unlinked`. For
  everybody it is gone then. The rest goes in the background, one transaction for each 64 MiB, with pauses as long as the steps, so that
  other requests get their turn. After a crash or a restart it goes on where it was. The room comes back as the steps are done.
* **Made smaller** (`truncate`, or writing the file anew): in the same steps from the end, but before the request is answered.
  A crash in between leaves the file with a size between the old and the new.
* **Many files at once:** files up to 64 MiB count towards the limit together.

Nothing in the format is needed for this. Two things still take one transaction whatever their size: removing a snapshot, and replacing
the content of a document through the powerbox (`REPLACE_COMMIT`), which must happen wholly or not at all.

## Memory at mount

The disk has no map of its free space yet, so a mount reads every node of the tree and learns from that which blocks are used.
What it remembers are sets of blocks (`tfs/src/blockset.rs`): lists of ranges, and bits where the ranges are many. One set takes
at most 32 MiB for each TiB of disk, however many files there are and however they are spread, and a mount has at most four of
them. So a disk can never be filled until it no longer opens. (Until TFS-028 it could: every extent was in a list, and a pool with
about 2.5 GB of data needed more than the file service's whole heap.)

| Pool | Peak before | Peak now |
|---|---|---|
| Wine, Proton and their runtime, 3 GB in 35,000 files | 21.7 MiB | 0.8 MiB |
| 30 files of 1 GB | 22.0 MiB | 1.4 MiB |
| 60,000 files of 5 kB, every other one removed | 8.3 MiB | 0.5 MiB |
| 300,000 files of 5 kB with 30 snapshots, every seventh file removed afterwards | not measured | 2.1 MiB |

The worst that there can be is 128 MiB for each TiB, when every other block is a file of its own. The heap of `tfs-server` grows
when it is needed. The kernel lets it have 64 MiB and what a password may cost (half of the free memory, at most 1 GiB). That is
enough for the worst on 8 TiB in a computer with 4 GB of memory or more, and on 4 TiB with 2 GB. A usual disk needs a hundredth of it.

What still grows with the data:

* **Time.** Every node is read: one for each 432 KB of a large file with the 16 KiB chunks of `tfs-server` (3.5 MB with 128 KiB chunks), and more for small
  files. [ADR-0073](adr/0073-a-map-of-the-free-space-on-the-disk.md) proposes a map of the free space on the disk that removes that.
* **Removing a large file** is one transaction, which remembers all its extents: 54 MiB for a file of 20 GB. ADR-0073 proposes to do it in steps.

## Speed

* **Requirement before kernel integration (John, 2026-12-11): the block path scales across
cores.** A Gen5 NVMe drive reads about 14 GB/s. Sealing (AES-256-GCM-SIV) plus the BLAKE3 checksum
runs at about 1.2 GB/s for 4 KiB blocks and 1.8 GB/s for 128 KiB blocks per core on the measured
x86 machine, so filling such a drive takes about 8-12 cores before any other cost is counted. Every block is sealed, opened and checksummed
independently; the read and write paths must not serialize that work (no global lock around it,
no single-threaded commit pipeline). Today the library does it on one thread.
* **Checksum choice (John, 2026-12-11).** SHA-384 ran at about 0.46 GB/s per core and made sealing +
checksum 0.34-0.37 GB/s. Block checksums are now BLAKE3, a cryptographic hash. An unencrypted
block keeps all 256 bits in its pointer (`cksum` plus the otherwise unused `tag` field, so no extra
bytes): there the checksum is the block's only integrity and identity, and 128 bits would give only
about 64-bit collision resistance, too little for a signed root or a future deduplication index. An
encrypted block keeps 128 bits; its 128-bit AEAD tag authenticates it, and identical encrypted blocks
cannot be deduplicated anyway (each has its own nonce). Trust
anchors keep SHA-384: the label and superblock (full 384 bits), and key material when key slots
come. What the change preserves, precisely: on encrypted blocks a copy is accepted
only after its AES-256-GCM-SIV tag verifies, so authenticity is unchanged; the 128-bit checksum in
their pointer is as long as the truncated SHA-384 checksum it replaces. Unencrypted blocks get the
full 256-bit BLAKE3, which finds damage and gives full collision resistance, but it is no protection
against offline modification: whoever can change the disk can recompute it.
* CoW fragments on random writes (databases, VM images): CoW can be disabled per file or
volume (then snapshots do not apply fully to that file, and that shall be visible).
* **Intent log** (like ZFS ZIL) for fast `fsync`. The log is encrypted with the same nonce rule.
* **Compression** (LZ4 default, zstd optional) often makes writes faster.
* **Asynchronous I/O** via shared queues (see [IPC.md](IPC.md)), built for NVMe's many queues.
* **Tree nodes in memory:** `tfs-server` keeps the 1024 nodes (4 MiB) of the file tree that it used last, checked
and opened. Without them each lookup reads its way from the root through the disk driver again.
  * A node is found by its whole pointer, with address, transaction, nonce and checksum, never by the address
  alone. A freed block that is used again has another pointer, and so has a changed node, so a discarded
  transaction and a snapshot need no special care.
  * A block gets there only after everything in the node was checked. So a lookup searches those bytes directly
  and decodes only the entry that it finds. To decode all of it each time took 80 % of a lookup's time. The full decoder
  stays the reference: tests and the fuzz target `node_decode` compare the two.
  * Mounting and scrubbing always read the disk. Other reads do not notice that a node on the disk was damaged
  after it was read, until it has left the memory.
  * The nodes of an encrypted pool are in plain text there: names, sizes, times and the contents of files up to
  1024 bytes. A node is overwritten when another takes its place, and all are when the key ring is
  replaced or the tree is dropped. An opened pool cannot be locked again before the next boot yet, so a node
  can stay until then, like the keys themselves.
  * If the memory cannot be had, the server works without it.
* **Reading ahead:** a file's chunks of 16 KiB lie mostly side by side, and each was a request to the disk of its own. When a read
starts where the last one ended, `tfs-server` asks for 64 KiB, and answers the next reads from that
(`user/tfs-server/src/ahead.rs`).
  * If something of it was used, the next read of a file elsewhere asks for as much. If not, for what is wanted only. So programs
  that are loaded 64 KiB here and there gain, and small reads all over a database do not pay.
  * When the reads go on after that, each request is twice as long as the one before, up to what the disk takes at once (448 KiB for AHCI, NVMe and
  virtio, 64 KiB for USB disks and SD cards). The next one is started at the same time and goes on behind (`behind.rs`, `hand.rs`), so that the disk reads while TFS checks and decrypts.
  * What is kept is as it was on the disk, and TFS checks it as always. Each block is given out once, so a second try after damage reads the disk.
  * A write or a discard that touches it makes the server forget it. If the longer read fails, the one that was wanted is tried alone.
* **Writing together:** TFS writes chunks of 16 KiB and nodes of 4 KiB, nearly all side by side, and each was a request to the disk of its own.
`tfs-server` and the installer put those that follow each other into one of up to what the disk takes at once (`user/tfs-server/src/together.rs`). On a USB stick
each request is a command, its data and a status, one at a time, and many sticks are slow at small writes.
  * What waits is written before a `flush`, before a read or a discard that touches it, and when a write goes on somewhere else. So the order of writes and
  flushes is the same as before, and so is what a power cut can leave.
  * In `tfs-server` such a write goes on behind, while TFS makes the next. Another can then pass it, if it is for other blocks, but none passes a `flush`.
  * A write that fails can be noticed later. From then on everything fails, `flush` too, so no superblock is written after it.
  * Measured 2026-12-29 on a disk in memory, requests and flushes for each MiB of files. The longer transaction (4 MiB, before 1) is in it:

  |Installed|Before|After|
  |-|-|-|
  |4,000 files of 12 KB|277 requests, 4.7 flushes|26 requests, 1.2 flushes|
  |2 files of 24 MiB|102 requests, 4.0 flushes|19 requests, 1.0 flushes|

  Not measured: a real USB stick.
* **Saving in the background:** the changes of Linux programs are saved after at most a second, and `tfs-server` answers others while the disk
  flushes. Only who asks for its changes to be on the disk (`TREE_SYNC`, from `fsync`) waits. The thread that reads and writes behind does the
  flush, and nothing is read ahead meanwhile. A disk that takes one request at a time still lets a read wait for the flush, but not what is
  kept in memory.
* **File contents in memory:** `tfs-server` keeps parts of 64 KiB of the files that Linux programs map or read, and gives them to the next one that asks
([ADR-0066](adr/0066-linux-programs-share-the-file-pages-that-they-read.md)). Native programs do not have this yet.

## Indexing

1. **Filesystem lookup** (path → file) goes via B-trees and needs no extra index.
2. **Search index** (content, tags) is a service in user mode:

   * The filesystem maintains a **change journal** so that the indexer never needs to rescan.
   * **The index for an encrypted volume is stored in the same volume**, otherwise the index leaks.
   * **File parsers run sandboxed** with capability only to the file they parse.
   * The index sees only what the user has given it capability to.

## Other

* **Power loss:** the filesystem is after reboot in the latest committed transaction, *provided* that
the disk respects flush/FUA and the write order. Tested with simulated interruptions (see
[TESTING.md](TESTING.md)).
* **Scrubbing:** read and verify everything periodically, repair from a redundant copy if available.
* **TRIM** on encrypted disk reveals which blocks are free. Accepted leakage, documented.
* **SD cards on Pi 5** are slow and wear out. Recommend NVMe.

## Build order for the TFS library

1. Format v0 with all fields above, `alg = none`, CoW, transactions, checksums. Simulation of
power loss from day one.
2. Volumes, quotas, snapshots.
3. Encryption (nonce rule, key hierarchy), `tfs-recovery`.
4. Compression, intent log, change journal.
5. Send/receive, pool shrinking.

## Open questions

* ~~Should the block pointer carry the entire salt or a reference to a per-txg salt table?~~ Answered in
format v0: the entire salt resides in the pointer (see [TFS\_FORMAT.md](TFS_FORMAT.md)).
* Mirroring/RAID: when mirroring and parity arrive, mirroring only at first? (Proposal: yes. RAID5/6 is where
btrfs has had the most trouble.)
* Is the format frozen to v1 when TFS is integrated (v0.8) or later?
* **TFS-013 (open, John 2026-12-10): write amplification from volumes.** Since format v0.7 every
commit also rewrites the pool tree's leaf that points to a changed volume (two copies, 8 KiB per
transaction; 1.03x → 1.04x sequential, 4.8x → 4.9x for random 4 KiB writes). The budget was
raised to land volumes, but the extra flash wear should be removed if possible. Ideas to measure:
volume root pointers directly in the superblock's reserved area (it is written every commit
anyway; room for about 29 pointers), and fewer, larger transactions. Decide before the format is
frozen.
  Measured 2026-12-26 (4 KiB blocks per change in a volume of 3,000 files, `blocks_written_per_small_change`):

  |Change|1 per transaction|8|64|
  |-|-|-|-|
  |Overwrite a file of 2 KB|11.1|5.6|3.8|
  |Append 100 bytes|12.3|1.6|0.2|
  |New file of 2 KB|20.4|5.0|1.9|

  Pointers in the superblock can save at most 2 of these per transaction (10 to 18 %), and cost a format change and a limit on
  volumes and snapshots. Sharing a transaction saves 50 to 87 % already at 8 changes, without a new format, and tfs-server does
  that for Linux programs and for apps that are installed (at most a second or 4 MiB, with 4 KiB counted for each request; what the package service does in `/apps` may wait for 10 seconds or 16 MiB, for what is left of an app that was not installed to its end is removed anyway). Not measured: a real SSD. John 2026-12-26: a change of
  the format waits; decide before it is frozen.
* **TFS-017 (fixed): bounded reads.** `Fs::read_into` fills a buffer the caller provides and
returns the count; `Fs::read` is a wrapper that allocates only up to the end of the file. Stored
chunks are found by a range query, one lookup per stored chunk, so holes cost no lookups. Memory
per call is the caller's buffer plus one stored chunk. tfs-server still uses `Fs::read`; moving
it to `read_into` is a follow-up.
* **TFS-020 (fixed): temporary HKDF/HMAC buffers.** `src/kdf.rs` derives the keys with its own HKDF-SHA-384 on
  top of `sha2`, and wipes the extracted key, the HMAC pads and the output block. The `hkdf` crate has no such option;
  it is only what the tests compare with. The derived keys are the same, so the format is unchanged. What the
  compiler or a CPU register keeps for a moment is outside of this.
* **TFS-024 (fixed): unused volume keys.** An interruption between the key-area flush and the
  superblock leaves a key without a volume, and a removed volume leaves its key.
  `Tree::retire_key_gens` removes a generation when no block of any transaction in the superblock
  ring uses it, snapshots included, and it is not the newest one of the pool or of an owner that has a
  subtree in one of them. In doubt it stays: nothing is removed after a read error, or while a copy of
  a superblock is damaged or unreadable. It runs after re-encryption, and when a new volume finds the
  key table full. The format is unchanged.
* **Encryption, what step 1 (format v0.10) leaves open.** (a) Mounting needs every key the pool
uses, because the allocator is rebuilt by walking all trees and their child pointers sit in sealed
nodes. A volume that stays locked while the pool is mounted (Vault Lock, CRYPTO.md) therefore needs
its used blocks recorded somewhere readable with the pool key alone (for example a per-volume
extent list) before it can be built. (b) Where keys come from: key slots, the master key and the
key table exist since format v0.13 ("Other security", "Key slots"), and `Fs` uses them since
v0.14 (a key generation per volume, the system volume never unencrypted). Requirement (John, 2026-12-11): no classical asymmetric
cryptography (RSA, ECC) protects a key slot; any asymmetric wrapping (TPM, network unlock, backup)
uses ML-KEM (CNSA 2.0); password slots use a memory-hard KDF (Argon2id). **Requirement (external
review, 2026-12-11):** a disk image bypasses login lockouts and delays, and Argon2id only makes each
guess dearer: a weak password stays guessable. For strong protection of a stolen disk alone, the
requirement applies to **every** unlock and recovery path, not only the normal one: each must rest on
a strong secret (such as the 256-bit recovery key) or on a separate key that is absent from the disk
image (TPM, FIDO2, key file). The reason: resistance to offline guessing equals that of the weakest
slot. A strong normal unlock does not help if the same volume key can also be unlocked with a
weaker recovery secret; an attacker simply attacks that slot. Since mounting walks every
subtree, volume keys must be available before the pool tree is read: solved in v0.13 by keeping
them in the key table outside the tree. (c) Superblock MAC (`mac\_alg`, HMAC-SHA-384): today a forged or
downgraded superblock is never used by a reader with keys, but the code that decides whether a pool
is encrypted must not rely on the superblock's feature bits alone. Since v0.13 the key area says
so: a pool with one is locked even if its superblocks claim otherwise.
* Snapshot removal cost (format v0.8): removing a snapshot reads every node of it and of the next
newer tree that is newer than the previous snapshot, because nothing on disk records which blocks a
snapshot alone holds. ZFS keeps per-snapshot dead lists for this. Measure with large volumes before
deciding whether a dead list (a format change) is worth it.

## Sources

1. btrfs status, https://btrfs.readthedocs.io/en/latest/Status.html
2. The Register on bcachefs as DKMS (Sep 2025), https://www.theregister.com/2025/09/25/bcachefs\_dkms\_modules/ , https://linuxiac.com/linux-kernel-6-18-to-ship-without-bcachefs/
3. Wikipedia, ReFS, https://en.wikipedia.org/wiki/ReFS
4. Microsoft, "Announcing ReFS Boot for Windows Server Insiders" (Feb 2026), https://techcommunity.microsoft.com/blog/WindowsServerNewsandBestPractices/announcing-refs-boot-for-windows-server-insiders/4496592
5. RedoxFS, https://docs.rs/crate/redoxfs/latest
6. RFC 8452, AES-GCM-SIV, https://www.rfc-editor.org/rfc/rfc8452
7. OpenZFS, `zfsprops(7)`, `copies` and `redundant\_metadata`, https://man.freebsd.org/zfsprops
8. Samsung, 990 PRO datasheet (TBW per capacity), https://download.semiconductor.samsung.com/resources/data-sheet/Samsung\_NVMe\_SSD\_990\_PRO\_Datasheet\_Rev.1.0\_10129514072296.pdf
9. OpenZFS, `include/sys/txg.h` (`TXG_DEFER_SIZE`), https://github.com/openzfs/zfs/blob/master/include/sys/txg.h
10. Linux, `include/linux/ata.h` (`ATA_ID_ROT_SPEED` = 217, `ata_id_is_ssd`), https://github.com/torvalds/linux/blob/master/include/linux/ata.h
11. OpenZFS, `module/zfs/txg.c` (`zfs_txg_timeout`), https://github.com/openzfs/zfs/blob/master/module/zfs/txg.c
12. Linux, `drivers/scsi/sd.c` (`sd_read_block_characteristics`, VPD page 0xB1), https://github.com/torvalds/linux/blob/master/drivers/scsi/sd.c
