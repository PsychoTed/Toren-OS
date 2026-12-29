# ADR-0073: TFS keeps a map of the free space on the disk

- **Status:** Decided (John, 2026-12-29): steps 1 and 2 before the first release, the map after it
- **Type:** Architecture (disk format)
- **Supplements:** [ADR-0010](0010-dfs-separate-library.md), [ADR-0058](0058-updates-without-erasing-the-disk.md)
- **Date:** 2026-12-29

John asked for this on 2026-12-29: free space should be found faster, and it must be certain that the information is kept up to date.
Nothing here is built. The numbers come from a trial copy of `tfs/` that is not part of Toren (see "Measured").

## Context

TFS does not store which blocks are free. When a disk is unlocked, it reads every node of every tree and concludes that the rest is
free. That can never disagree with the files, but the time grows with what is stored. `tfs-server` stores files in chunks of 16 KiB, so
there is one node of 4 KiB for each 432 KB of a large file, and more for small files:

| Pool | Reads at unlock | SATA SSD, 0.1 ms each | Hard drive, 10 ms each |
|---|---|---|---|
| 32 GiB, about 20 GB in 200,000 small and 15 large files | 121,000 (measured) | 12 s | 20 min |
| 1 TB of large files | 2.3 million (calculated) | 4 min | over 6 h |

The times are calculated from an assumed time for each read. They have not been measured on a real disk.

What a map can break is worse than what it improves. If it says that a used block is free, TFS writes over a file. So most of
this document is about how a wrong map is avoided, noticed and replaced.

Two things that the walk does today are easy to overlook:

- **It checks every node.** If the newest transaction is damaged, the mount goes back to an older one.
- **It is the only check there is.** `Tree::scrub` exists, but nothing in Toren calls it.

## Decision

### 1. The trees decide, the map is a shortcut

A block is used when a tree of the newest transaction reaches it. The map stores the same answer. Whenever something about the map is
missing, damaged or does not add up, it is thrown away and the mount walks the trees as today. That code stays for good, and it is never
an error for the user.

### 2. Each superblock lists what its transaction changed

A superblock is a block of 4 KiB that every commit writes anyway, and 3,800 bytes of it are unused. There TFS writes the blocks
that the transaction took and the ones that it let go, as ranges.

- **It cannot get out of step with the data.** The superblock is what makes a transaction valid. The list lies in the same block, under the same
  checksum. After a power cut both are there or neither is.
- **It costs no extra write.** The list was 8 to 748 bytes in ordinary use, and 3.1 KB when a file of 1 GB was removed.
- **A list that does not fit** goes to blocks of its own, at most 1 MiB, that the superblock points to. If that is not enough either, the
  transaction says that it has no list, and rule 1 applies until 32 new transactions have one.

Each superblock also has the number of used blocks, and the first transaction since which no list is missing.

### 3. Every 16th transaction gathers the lists

The ring holds 32 superblocks, so a list is overwritten after 32 commits. Before that, the lists of the last 16 transactions are
joined into one **part**, usually a single block, stored in the pool's own tree. When the parts together are half as large as the
**base**, which describes the whole disk, the changed pieces of the base are written anew and the parts go. A small base waits for 256 KiB of parts.

- **The map's own blocks need no special case.** Storing the map takes blocks and changes the map, which other file systems solve with several
  passes. Here, transaction F stores the state as it was after F − 1. Everything that F does itself, the map's new blocks included, is in F's own list.
- **Base:** one value for each 2 GiB of disk, ranges or bits, whichever is smaller. Each says which transaction it describes. It is at most
  32 MiB for each TiB, and 0.37 MiB on the measured pool of 32 GiB.
- **One copy is enough,** since the map can always be made again from the trees.

### 4. Blocks that wait

A block that was let go may be written over only after 32 more transactions, so that every superblock in the ring can still be used. The map does not
store what is waiting: it is what the lists of the last 32 superblocks let go. So the map is used only when all of them are there.

Snapshots need nothing of their own. TFS already lets a block go only when no snapshot has it, and the map only says "used by somebody".

### 5. What a mount does

1. Read the ring. The newest superblock must have a list, and so must the 31 before it (all, in a younger pool).
2. **Read the nodes that the last 32 transactions wrote,** and check them. A node is always written after everything below it, so
   older parts of the tree can be skipped. This keeps what the full walk is most needed for: a disk that claimed to have written something and had not.
3. Read base and parts, and apply the lists. Every range that is taken must be free, every range that is let go must be used, and the number of used
   blocks must be right.
4. If anything is wrong in 1 to 3, or if the mount has to go back to an older transaction: the full walk, and a new map.

A damaged node that is older than 32 transactions is then found when it is read or by the check below, and no longer at unlock. That is a real
loss, and the reason why the check below is part of the decision and not an extra.

### 6. A check in the background

When the computer has little to do, `tfs-server` walks the trees as a mount does today and compares the result with the map.

- **How often:** after every unlock at first. Once a week when it has been in use without a fault for a while.
- While it runs, no block that is let go is used again, so that the tree it reads stays whole. If that takes more than an eighth of the free space, it stops
  and tries again later.
- **A used block that the map calls free** is marked as used at once, the map is made anew and the log says so. **A free block that the map calls used**
  is only lost room and is given back.
- It also finds damaged nodes and repairs them from their second copy.

### 7. Encryption

In an encrypted pool the lists, parts and base are sealed with the pool's key like other metadata. The superblock is not authenticated today, so its list
gets a tag of its own. Someone who removes a list only causes a full walk. A key generation counts as in use while a list in the ring is sealed with it.

The map can be read with the pool's key alone. That is what a volume that stays locked while the others are open needs (Vault Lock), an open
question in TFS.md.

### 8. Disks that already exist, and older versions of Toren

**No disk has to be installed again.** The map is announced by a `compat` feature bit. An older pool is walked as usual, and gets
its map from what that walk found. John's Surface and all others need nothing.

**But one small change must come first.** Today's code takes a superblock with anything in the unused bytes for damaged, whatever its
feature bits say. A trial showed what follows: it goes back to the transaction before, mounts for writing, and the last file is gone, without a word. That applies
to every way of using these bytes later. So a version of Toren must be out that ignores them when the bit is set (step 1, TFS-030).

After that a version without the map can read and write such a disk. It leaves the list empty, and the next version with the map sees that and walks
once. So going back to the previous system (ADR-0058) works in both directions.

### 9. Small pools have none

Below 1 GiB the walk is quick and the map would take a noticeable share. The pool in memory is never mounted again. Neither gets a map.

## Removing a very large file (TFS-029, #1106)

This needs no change of the format, unlike what the issue supposes. `tfs-server` already has a hidden folder for files that lost
their name while a program had them open, and empties it after a restart. A large file moves there in the first
transaction, which is what the user sees. Then it is shortened from the end, 64 MB in each transaction, until it is gone. After a power cut the rest
is removed at the next start. For 1 GB the largest list went from 3.1 KB to 218 bytes, and the memory for one step no longer depends on the file.

Emptying the folder after a restart must take the same steps, since it is one transaction today. Removing a large **snapshot** has the same
weakness and is not solved by this. Toren only makes snapshots of a small volume so far.

## Measured

Extra blocks written for each commit, in a pool of 32 GiB with 200,000 small files that had been changed at random:

| Change | Written today | List, median | Extra for the map |
|---|---|---|---|
| Overwrite a file of 2 KB | 19.8 | 27 bytes | 0.07 |
| The same, 64 in one transaction | 629 | 712 bytes | 0.37 |
| Append 100 bytes | 18.2 | 10 bytes | 0.06 |
| New file of 2 KB | 37.0 | 16 bytes | 0.06 |
| 4 KB at random in a file of 1 GB | 28.6 | 24 bytes | 0.07 |
| 1 MB in sequence | 288 | 14 bytes | 0.06 |

The trial did not count the nodes that point to the parts: at most about 4 blocks in every 16th commit, 0.25 for each. So the map costs **at most about 2 %
more writing** when every small change is a transaction of its own, and far below 1 % otherwise.

By calculation a mount of that pool would read 300 to 400 blocks instead of 121,000: the ring, base and parts, and the nodes of the last 32 transactions. Those nodes
were counted in a pool of 8 GiB: 100 of the 20,900 in the tree.

The existing budgets for write amplification use pools below 1 GiB and are not touched. The map gets a budget of its own, 2 %, which is John's to change.

## How it is built

| Step | What | Changes the disk | Size |
|---|---|---|---|
| 1 | Superblocks with the new bit are read and their extra bytes ignored | No | Small |
| 2 | Large files are removed in steps (TFS-029) | No | Small |
| 3 | The map is written. **Every mount still walks, and compares** | Yes, bit set | Large |
| 4 | The check in the background | No | Medium |
| 5 | The mount trusts the map | No | Small |

One pull request each, about 2,000 lines with tests by estimate, most of it in step 3. No change in the kernel is needed.

**Between 3 and 5 there should be some weeks of use on real computers.** The map is then written and compared at every unlock, but a fault in it can do no
harm. That time, and not the code, is what this costs most.

### Before or after the first release

It was meant to be in before the first release, so that nobody would have to install again. That reason falls away with the feature bit. **What must be in the
first release is step 1.** Then the map can come with an ordinary update. Waiting for all five steps would delay the release by the weeks above.
John decided on 2026-12-29: steps 1 and 2 now, 3 to 5 after the release.

### Tests that decide whether it is right

- Every test that mounts, does it twice: with the map and by walking. The two must give the same free, used and waiting blocks. That covers the existing
  tests that cut the power at every single write, the model tests with snapshots and the fuzz targets.
- The power is cut at every write while parts and base are written, with lost and reordered writes.
- Every byte of list, part and base is damaged in turn: the mount must fall back and give the same files.
- A disk goes back and forth between code with and without the map.
- A full disk: a commit never fails because of the map. If there is no room for it, the map is left out.
- Faults put into the code on purpose, such as a forgotten range, must be caught by the comparison and by the background check.

## Alternatives considered

- **Leave it as it is.** Safest, and good enough for a few GB. With games and video on a hard drive the unlock takes many minutes or hours.
- **Read the nodes faster** (many at a time, or larger chunks for large files). Worth doing anyway, since the background check gains too. The
  time still grows with what is stored.
- **A map stored when the computer is shut down, thrown away after a crash.** Simple. But then every power cut is followed by the slow unlock, and
  laptops run out of power.
- **A tree of free space changed in every commit,** as btrfs has. The changes lie all over the disk, so many nodes would be written again. It also has to
  handle its own blocks. ZFS moved away from scattered updates for the same reason, to one log for the whole pool.
- **Lists in blocks of their own instead of the superblock.** At least one more block in each commit, 3 to 6 % for small changes, and one more
  thing that can be missing.
- **Root pointers of the volumes in the superblock's unused bytes** (an idea in TFS-013). It would need the same room. By measurement it saves 10 to 18 % at one change for
  each transaction, but it limits the number of volumes and snapshots. The map has the better use for the bytes.

## What others learned

- **btrfs** kept its first map as files outside the normal protection. It was slow on large disks, and a second design, a tree, replaced it. In September 2026
  patches were sent to remove the first one altogether [1, 2]. Tools that changed the disk without knowing about the tree also damaged it, so
  btrfs has a bit that says whether the tree can be trusted [3]. Here the first transaction without a missing list does that.
- **ZFS** writes one log of changes for each transaction and gathers it later [4], which is the model for points 2 and 3. When its map
  does not add up, the system can stop at every start [5], and the setting for going on anyway is described as a last resort that "typically results in leaked space, or worse" [6]. Hence point 1.

## Consequences and accepted drawbacks

- More code in the part of TFS where a fault costs most.
- Old damage in the metadata is found later than today: by the background check instead of at unlock.
- Up to about 2 % more writing for small changes.
- The background check reads the whole tree, which can be heard on a hard drive and takes some power.
- The unused room in the superblock is taken. What needs it later must go elsewhere.

## Sources

1. btrfs(5), `space_cache`, https://manpages.ubuntu.com/manpages/noble/man5/btrfs.5.html
2. LWN, "btrfs: remove the v1 space cache" (13 September 2026), https://lwn.net/Articles/1094246/
3. Linux, `include/uapi/linux/btrfs.h` (`FREE_SPACE_TREE_VALID`), https://github.com/torvalds/linux/blob/master/include/uapi/linux/btrfs.h
4. OpenZFS, `module/zfs/spa_log_spacemap.c`, https://github.com/openzfs/zfs/blob/master/module/zfs/spa_log_spacemap.c
5. Proxmox forum, "Kernel Panic on reboot from ZFS", https://forum.proxmox.com/threads/kernel-panic-on-reboot-from-zfs.183992/ (one user's case; the cause was not confirmed)
6. OpenZFS, zfs(4), `zfs_recover`, https://github.com/openzfs/zfs/blob/master/man/man4/zfs.4
