# ADR-0045: The file manager's access to the home folder

- **Status:** Decided (John, 2026-12-22; section 10 John, 2026-12-25)
- **Type:** Architecture
- **Amends:** [ADR-0037](0037-powerbox-file-open-and-save.md) section 6, [ADR-0038](0038-filesystem-layout-and-volume-names.md) section 5
- **Date:** 2026-12-22

## Context

Apps get one file or folder at a time, picked by the user in a trusted dialog (ADR-0037). A file
manager cannot work that way: showing the home folder is all it does. ADR-0038 forbids granting the home
itself, because every app's private data and the user's settings lie in it.

Three ways were considered. John chose the first.

1. **A right of its own, for Files alone.** Opens at once, works everywhere in the home.
2. **The user adds folders one by one.** No new right, but the file manager starts empty.
3. **The trusted powerbox is the file manager.** No app gets the right, but the part of the system that
   must stay small and careful grows by a whole app.

## Decision

1. **A manifest grant `home`.** It gives the user's whole home folder, read-write, without a dialog. It
   replaces `files` for an app that has it.
2. **Only the bundled Files app can have it.** The compositor's build fails if another manifest asks.
   Manifests exist only at build time, so no program on a running system can ask. A package service
   must keep refusing it.
3. **The kernel does not know it.** Like `files`, it hands out no capability at launch. The compositor
   keeps the bit with the app and leaves it out of the launch request; the powerbox reads it from the
   job and mints the capability. The app asks with the GUI operation Home (47, protocol 15).
4. **Settings and app data stay closed.** tfs-server enforces this, not Files: for every folder grant,
   `/user/settings`, `/user/apps`, the trash (section 9) and the system's own directories are left out of `LIST_BELOW` and
   refused by name. None of them can be moved, replaced or removed either. The rule follows the object, so
   renaming around it does not help.
5. **The user can turn it off.** The app's Permissions page has two switches: see the home, and change
   it. Off takes effect at once, also for a running Files.
6. **Operations on paths below the grant.** `LIST_BELOW`, `MKDIR_BELOW`, `REMOVE_BELOW`, `RENAME_BELOW`
   and `COPY_BELOW` (ops 28-32) work on a relative path and leave no grant behind. `OPEN` makes a row per
   folder that lives as long as the app, and an app may have 1024, so a file manager would stop working
   after a while. Rename and copy never replace a file. A copy goes in parts of at most 1 MiB inside the
   server, each a transaction.
7. **What a double click does.** A folder opens in place. A file opens in the app for its type, and that
   app gets that one file and nothing else, as if the user had picked it in the dialog. The content decides
   nothing: a file is never run because of its name or its bytes. Files sends only the path. The
   compositor picks the app from the manifests (`opens`), by the last extension of the name, so Files can
   neither name an app nor pass it anything. The powerbox grants the file to that app, read only, and
   refuses the apps' data and the trash. A name can lie, so the app checks the content itself and says when
   it is something else. Without an app for the type, Files says so (GUI-172, issue #759).
   - **Windows programs** (John, 2026-12-27) open documents too. They have no manifest, so the user is the one who
     says which: "Open with…" in the menu of a file, or a double click on a type that no app is known for, has the
     desktop ask in the Apps menu, and the answer is remembered for the type. Toren's own app for the type is among
     the answers. The compositor asks, so Files still only sends the path, and hears nothing of the choice.
   - Such a program gets that one file as if the user had picked it in its own dialog, until it has ended, and it may
     change it: a document that cannot be saved is no use in an editor. If the user turned changing files off for the
     program or for Files, it can only read. What the choice is remembered in (`/user/apps/windows/.opens`) no program can reach.
   - **Installed Linux apps** do the same, if their desktop file says that they open files. An app that runs already hears of
     the file on its own bus, and if it does not take it, the desktop says so.
8. **Starting a program from Files.** An installed app starts from the Apps menu, not from here. A Linux program
   that is not installed starts locked in: no network and none of the user's files, except those the user
   picks for it in the dialog (which Linux programs cannot do yet). The sandbox is the protection. A question before such
   a program starts is a trial, and goes if it annoys people (John, 2026-12-22). Built for GUI-173 (issue #760, John,
   2026-12-26), after this [design](../research/start-a-program-from-files.md):
   - "Start locked in…" is a command in the menu of a file. A double click never starts anything.
   - Files sends the path (GUI operation StartFile, 55, protocol 21) and hears nothing of the answer. The powerbox asks in
     its own window, every time, and Enter alone does not start it. After a yes it grants that file, read only, not to Files
     but to the desktop's worker for installed apps (ADR-0065). Nobody else can have it, and the next start takes it back.
   - The worker copies the file into memory and starts it. The program gets an empty folder, which is emptied before the next
     start, no network, and an installed app's runtime to read if it needs libraries. The desktop writes "Unknown Linux
     program" in the title of each of its windows.
   - **An exception: Windows programs** (files whose names end in `.exe` or `.msi`). A double click asks the powerbox's
     question too, because that is how everyone starts them, and the command is called "Start…". It still starts nothing without a
     yes. The name decides only which question is asked and that Wine gets the file. Without Wine the desktop says that it is
     in the app library.
   - **Each Windows program has a `C:` of its own** (John, 2026-12-27; [ADR-0038](0038-filesystem-layout-and-volume-names.md)
     section 4a), in `/user/apps/windows/<id>/`. It reaches that and the internet, and none of the user's files or of what other
     programs keep. The question says so. The file is copied into its `C:`, and the same file opens the same `C:` the next
     time, known by its SHA-256 and not by its name.
   - Wine makes the first `C:`, and a new program takes it as its own. The next one is made ahead of time, when no Windows program
     runs any more, so only the first program ever waits for it. (Every program began with a copy at first. On a USB stick that took nine
     minutes.) A `C:` has links to the files that are the same as Wine's own, which are read-only, so it takes about 100 MB instead of 340.
   - What an installer puts in the Start menu comes in the Apps menu, with its icon.
9. **The trash can.** Delete in Files moves to the trash without a question; Shift+Delete asks and then
   deletes for good (John, 2026-12-22). The trash is `/user/.trash`: one folder per removed thing, with the
   thing itself and the path it had. `tfs-server` makes both in one transaction, and puts things back the
   same way (ops 33-36). It is closed like the apps' data: no folder grant and no dialog shows it, so an app
   cannot read what the user removed. Only the grant on the home itself, with the right to change, can
   list, restore and empty it. An app that has the removed file open keeps it, because a grant follows
   its file; that ends with the app. Nothing leaves the trash by itself: it grows until the user empties
   it. What other programs and the shell remove does not go there.
10. **The rest of the system, to look at.** The user may browse the whole system in Files, not only the
   home (John, 2026-12-25). The place System starts at the root folder `/`. Files asks for it with the
   GUI operation System (52, protocol 19) when somebody goes there the first time, and the powerbox gives
   a grant on `/` with the right to read and nothing more. `tfs-server` refuses every change through it.
   - It is part of the grant `home`: no other app can have it, and the switch "see the home" turns off both.
   - What section 4 closes stays closed here, and so do saved passwords (ADR-0048), the powerbox's records
     and the trash. The user is not warned for looking, since looking changes nothing.
     **Changed for the apps' private data** (John, 2026-12-25: "it is the user's system, and the user owns what is
     in it"): the owner can open it in Files, after the same unlock as for system files (ADR-0064). It can
     hold passwords and cookies, so whoever only gets hold of Files must not reach it. It has a place of its own,
     App data, and the home still does not list it. While it is unlocked, Files can list, copy, move and remove
     there through its grant on the home. It cannot open a file there for an app or keep a grant on it: that
     would last longer than the unlock. The user copies a file out first. Settings, saved passwords and the
     powerbox's records stay closed.
   - The home inside it (`/user`) opens as the home, where the user can change things.
   - A file opens in its app as in section 7. Its path then starts with `/`, and the app gets that one
     file to read.
   - `/system/assets` shows the logo and the wallpaper of the running system. They are not on the volume:
     `tfs-server` shows its own copy of the logo and the wallpaper's boot module, read only for everybody.
   - Copying from the system to the home is not possible yet: a copy works inside one grant (section 6).
   - Changing system files is left out on purpose. John decided the direction on 2026-12-25: the user may do
     it after unlocking with the password in a trusted dialog, for a limited time, and after a snapshot. That
     needs a design of its own.

## Consequences

- Files is trusted with everything the user has in the home. A bug in how it handles a file name could
  lose files, so it shows names as text only and never opens contents itself.
- Symbolic links are shown and can be moved or removed, never followed: a link cannot lead out of the
  home.
- "Show app data" (ADR-0038) is not possible under this right alone. It needs the user's own choice: the unlock
  in section 10.
- Turning off changing takes the running app's grant away, as with every other grant. Files then asks
  again and gets a read-only home.
