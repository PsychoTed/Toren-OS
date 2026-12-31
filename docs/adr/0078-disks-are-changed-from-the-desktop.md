# ADR-0078: Disks are changed from the desktop, with a key that is lent for one change at a time

- **Status:** Decided (John, 2026-12-31)
- **Type:** Security boundary, architecture
- **Date:** 2026-12-31
- **Builds on:** ADR-0025 (the view behind Ctrl+Alt+Del), ADR-0026 (what a driver may reach), ADR-0036 (rights of apps), docs/INSTALLER.md ("Partitions", "The window")

## Why

A person with an installed Toren wants to see the computer's disks, and to make, format and delete partitions on them. Until now only the starts that install could do it.

In a normal start the disk driver refuses every write to the partition table, and the partition server every write outside Toren's own partition and the ones that were lent out.
That is what keeps a fault, or a program that has broken out, away from Windows' files and from the table. A disk manager in the running system needs a hole in that wall, and
this is about making it as small as it can be.

## Decision

1. **Four programs, each with a part of it.**

   | Program | Has | Has not |
   | --- | --- | --- |
   | The window (`apps/disks`) | A list of the disks, and a way to ask for a change | Any way to a disk, or to the code |
   | The engine (`user/disk-manager`) | The disks' partition servers and the keys to their tables | A way past the partition servers' checks on what Toren runs from |
   | The desktop | The view behind Ctrl+Alt+Del, where the plan and its code are shown and typed | Any way to a disk |
   | The partition server | Its own disk, without the table | The key, except during one change |

2. **The person allows each plan** behind Ctrl+Alt+Del, by typing a code that is shown only there. No program can draw or read that view. What is shown comes from the engine, which has read the
   disk itself, and not from the window. A question that nobody answers within five minutes is gone, and so is one whose window was closed.
3. **The table key.** The driver writes the table's sectors only for a caller with a key for that disk. The kernel makes the keys and gives them to the engine alone. With every single change
   the engine lends the partition server a copy, and the partition server closes it before it answers. It first makes the driver prove that the key is its own disk's.
4. **What Toren runs from cannot be changed:** its files, its start partition, both copies of the system, and the partition that the kernel was read from. The partition server refuses it, whoever asks
   and with whatever key. Neither can a disk with one of them be emptied.
5. **What was shown is what is written.** Before the first change the engine reads the disk again and compares it with what the lines were made from. The partition server compares the
   table before every change.
6. **The other disks are only started for this.** The drivers of the disks that Toren does not use start when the window opens and end with it. When Toren runs from a USB disk, the disks inside the
   computer are left alone, as everywhere else, and only its own disk is shown.
7. A change that has begun is finished also when the window or the desktop has gone. A power cut leaves one whole copy of the table. The window then offers to make the other one like it.

## The alternative: a start of its own

The first proposal was a restart into the installer's window for every change. It needs no hole in the wall, and no program of the user runs then. It was turned down because it
costs a restart, and closing everything that is open, for each change. Its strongest point, that a fault in a running system costs somebody their files, is what the key, the code and the partition
server's own checks are for.

## Costs

- The engine has keys to the tables of all disks while the window is open. A fault in it can damage another system's disk, though not Toren's own partitions. It is therefore a program of its
  own, which reads no file, has no network and does nothing else.
- One more kind of question in the most trusted view of the system. It shows only plain text in fixed sentences, and nothing at all when a line is not understood or does not fit on the screen.
- A partition that a program reads or writes is taken away from that program, which gets errors from then on.

## Open

- An encrypted partition of another system looks like any other, apart from its name, so the person has to know what is in it.
- NTFS and ext4 are left to the systems that own them (docs/INSTALLER.md, "Partitions").
