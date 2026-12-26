# ADR-0064: The user can change system files, after unlocking them

- **Status:** Decided (John, 2026-12-25): changes beside the original, 10 minutes, pictures, themes, fonts and translations first. Being built, see Order
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0025](0025-secure-attention-key-and-display-path.md), [ADR-0038](0038-filesystem-layout-and-volume-names.md) sections 1 and 3, [ADR-0045](0045-the-file-managers-access-to-the-home-folder.md) section 10, [ADR-0058](0058-updates-without-erasing-the-disk.md)
- **Date:** 2026-12-25

## Context

It is the user's computer, so the user may change the system. It must still be hard to do by mistake, impossible for a
program to do alone, and possible to undo. John decided the direction on 2026-12-25:

1. Reading is always allowed and gives no warning (ADR-0045 section 10).
2. Changing needs an unlock: the password, in a dialog that no program can fake, and only for a while.
3. A snapshot is saved first.

What the system looks like today decides how that can be built:

| Fact | What follows |
|---|---|
| There are no system files on the TFS volume. The kernel, programs and pictures are boot modules in a slot, or on the stick | There is nothing to unlock yet |
| A slot is one image, replaced whole. The partition server refuses to write the running one (ADR-0058 section 4) | Writing into the running slot would break a protection that updates rest on |
| On an image made for Secure Boot, Limine checks the hash of the kernel **and of every program and picture** (BOOT.md) | One changed byte in any file stops the start, not only in the kernel |
| Snapshots work in the TFS library, but `tfs-server` had no call for them when this was decided | They must be built first |
| A rollback returns a whole volume, and there is one volume, `home`. TFS snapshots do not cover the slots at all | A rollback today would also undo the user's own documents, and would not restore the system |

The last three rows mean that "take a snapshot, then change the file in place" cannot be built as it sounds.

## Alternatives

- **A. Change the files in the slot.** What people expect. But it breaks Secure Boot and the update's checks, no snapshot
  covers it, and one mistake can leave a computer that does not start.
- **B. Keep the changes beside the original (chosen).** The original is never touched. A changed file lies in a volume of its own and is
  used instead of the original.
- **C. Refuse, and send the user to a build of their own.** Simple and safe, but not what John asked for.

## Decision

### 1. Changes lie beside the original

A new TFS volume, `system-local`, holds only the files that the user has changed or added. A path in `/system` is looked up
there first, then in the image. Files shows both as one folder and marks what is changed.

- "Restore the original" removes the changed file. It always works, also without a snapshot.
- The image keeps its hashes and signatures, so Secure Boot and updates work as before.
- The volume is on the encrypted disk, so nobody can plant a change on a computer that is turned off.

### 2. What can be changed

| Kind | Examples | Changed how |
|---|---|---|
| Data | wallpaper, logo, icons, fonts, themes, translations | After unlocking. The first step |
| Programs that start after the disk is unlocked | the apps that come with Toren | Not now. See Open questions |
| What starts before the disk is unlocked, and what guards the rest | kernel, disk and input drivers, `tfs-server`, compositor, powerbox, updater | Not here. An image of one's own, signed with one's own key (ADR-0058 section 5) |

The last row is a real limit, and the dialog says so. These programs run before `system-local` can be read, or are the ones that
enforce the unlock. With Secure Boot on, a changed one that is not signed does not start. The user is still in
charge of them, through a build of their own.

Settings, saved passwords and the powerbox's records are never opened by this unlock. Other apps' private data is:
John decided on 2026-12-25 that the owner can open it in Files, and the same unlock guards it (ADR-0045 section 10). The
view behind Ctrl+Alt+Del says that it opens this too.

### 3. The unlock

1. In System, Files offers "Change system files...". Files can only ask.
2. The system says "Press Ctrl+Alt+Del to go on". That key never reaches a program (ADR-0025), so a program can draw the same words
   but not what comes after them. The password is typed only in the view that the key opens.
3. The view says who asks, what becomes possible, for how long, and what does not work with Secure Boot. Then the password.
4. `tfs-server` checks the password against the disk's key slots, with the same slow Argon2id as at start. No other
   program than the view and `tfs-server` sees it, and it is not kept. After five wrong tries it waits a minute, longer each time.
5. `tfs-server` takes the snapshot (section 4). If that fails, for example because the disk is full, nothing is unlocked.
6. `tfs-server` opens `/system` for the grant that asked: Files' own right to the home, in that running Files.

The grant ends after **10 minutes**, when the user presses "Lock now", when the screen is locked, when Files closes, and at restart.
`tfs-server` ends it by its own clock, so a hung powerbox cannot keep it open. While it lasts, the panel shows an open lock in
place of the shield, drawn by the desktop itself. An ordinary window cannot cover it; a full-screen one hides the whole panel. A save that is under way when the time ends either finishes whole or changes nothing.

Every unlock, and every changed file by name, is written to the system log.

**With the recovery key alone.** On an encrypted disk that has no password, the view asks for the 24 recovery words instead
(John, 2026-12-26). They open the whole disk already. They show as they are typed, four letters of each are
enough, and a mistake costs no wait: nobody guesses a key of 256 bits. On a disk with a password the words do not
unlock the system; they are for the day when the password is lost.

**Without a password.** Toren run from a stick has no encrypted disk and so no password. There the changes lie in memory and
are gone at restart. The same view asks for a yes instead of a password, and there is no snapshot.

### 4. The snapshot

- It is of `system-local` only. The user's files are never rolled back with it.
- One is taken at each unlock, unless nothing has changed since the last one. The latest ten are kept, and the oldest goes first. They hold only what has changed, so they are small.
- "Undo changes..." in Files lists them, and last the system as it came. Going back is itself a change, so it needs the
  unlock too. The newer snapshots are gone afterwards, and the question says so. The system as it came keeps them all.

### 5. When a change breaks something

The boot menu gets "Toren OS without my changes", which ignores `system-local` for that start. After two starts in a
row in which the desktop has not run for 60 seconds, Toren ignores the changes by itself and says so. Nothing is deleted.

`tfs-server` counts on the disk, before the desktop gets a file of the user's; the desktop asks for the wallpaper first at every
start, and that start counts if any file is changed. The desktop says when it has run for a minute, and also when the user turns
the computer off sooner than that, as the terminal does before `shutdown` and `reboot`; then the count is gone. The third start
is without the changes, and so is every later one until the user changes something or presses "Use them again" in Files. Known
limit: a power cut within the first minute counts as a start that failed.

### 6. Updates

An update never touches `system-local`. If the new version has another original for a changed file, the change is set aside and the new
original is used, until the user has chosen. Otherwise an old copy of a file could keep a hole open that the update closed.

## Order

1. `/system/assets` shows the wallpaper and the logo, read only (follows ADR-0045 section 10).
2. Snapshots in `tfs-server`: take, list, go back, remove. Built, for `system-local` alone: going back returns a whole volume.
   The first snapshot makes the volume.
3. Files in `system-local` and the lookup, with "Restore the original" and the boot menu entry. Built in
   `tfs-server`: change, restore, list and setting aside after an update. The word
   `original` on the boot line leaves the changes out. The boot menu has the entry. The desktop uses a changed wallpaper from its next start: PNG, at
   most 16 MiB and as many pixels as 3840 x 2160, without the logo that belongs to the system's. A changed logo is
   drawn on a wallpaper of the user's: PNG, at most 4 MiB and 2048 x 2048. On the system's it would be a second one, since that
   picture has the logo painted in it. If the wallpaper cannot be read, the system's is shown. `tfs-client` copies the file for `image-decoder`, which still has no way to the file service. Two
   failed starts leave the changes out (section 5).
4. The unlock, for data files. Built in `tfs-server`: the question, the password, the waits, the snapshot and the ten
   minutes. The view behind Ctrl+Alt+Del, the commands in Files, "Undo changes...", the open lock in the panel and
   the names of changed files in the system log are built.

Nothing can be changed before step 4, and step 4 does not come before 2 and 3.

## Consequences

- The user can change how the system looks without being able to lock themself out.
- Two layers make "which file is used?" a real question. Files must always show the answer.
- Whoever knows the password can change the system. The password already opens all files, so this gives nobody a new way in,
  but it does make a stolen password able to leave something behind.
- A program can still persuade a user to unlock and change a file by hand. The view's text is the only protection against that.
- The password is checked in a running system by a function of its own in the TFS library, with a copy of the key slots and
  without the pool. Files can be used while it runs.

## Open questions

1. **Programs too?** Decided after the first kind has been used. A changed app would have the rights of the original, for example
   Files' right to the whole home folder.
2. **A disk without a password?** Decided: its 24 recovery words (section 3).
3. **The terminal too?** Files alone at first. The desktop's terminal runs whatever is typed or pasted into it.
