# Design: starting a program from Files (GUI-173, issue #760)

Written 2026-12-25 and built since: ADR-0045 section 8 says how it became, also for Windows programs. The powerbox asks at every start, which is
simpler than to remember files. It fills in ADR-0045 section 8, which John decided on 2026-12-22. It
is based on the worker that PR 977 uses for the Apps menu, read at `42a3a80`.

## Short answer

- **No kernel change is needed.** The worker for installed apps already has every capability that starting a
  Linux program takes.
- **One new grant is needed:** the worker must be able to read the one file that the user chose. Today it reaches
  only `/apps` and the installed apps' own folders. So this waits for a yes.
- **Files gets no wider right.** It sends a path, as when it opens a picture. It cannot start anything itself, pass
  arguments, or choose what the program may reach.

## Two cases

**Installed apps.** They need no new right: the desktop would look the id up in the list that the Apps menu has. But
nothing in the user's home stands for an installed app, only folders under `/apps/linux`. The Apps menu already does this
better. Proposal: do not build it. If shortcuts on the desktop or in folders come later, they use this way.

**A program that is not installed,** such as one the user downloaded. This is what is missing, and the rest is about it.

## How a start goes

1. Files sends the path with a new operation in the GUI protocol, next to the one that opens a file in its app. Only an app
   with the grant `home` can use it, which is Files alone.
2. The desktop shows the question (below) in a window of the system's own, not of Files.
3. After a yes the powerbox grants **that file, read only**, checked as when Files opens a file: no app data, no trash. The
   grant goes to the desktop, which passes it to the worker with a new request `StartFile`.
4. The worker copies the file into memory, gives the grant back, and looks whether it is a Linux program for this
   processor. Then it starts it with the same code as an installed app.

What decides is the user's choice, never the file's name or its bytes alone (ADR-0045 section 7). A double click on an
unknown file still says that no app can open it. "Start locked in..." is a command in the entry's menu.

## What the program gets

| | An installed app | A program from a file |
|---|---|---|
| Its own file | Yes | Yes, a copy |
| The user's files | No | No |
| Network | If it asks for it | **Never** |
| A folder to write in | Its own, kept | An empty one, emptied at the next start |
| Windows | Its own | Its own, with "unknown program" in the title, which the desktop writes |
| Clipboard | Only between its own programs | The same |
| Starts new processes | Yes, locked in as itself | The same |

It counts against the same limit of four Linux programs at a time, and ends with the desktop.

## What will not work, said plainly

- **Most downloaded Linux programs need libraries that are not in the file.** Alone, only static ones start. If a runtime from
  Flathub is installed, it can be lent read only as `/usr`, which should make many more start. Which ones is not tested.
- **AppImages do not work.** They mount themselves with FUSE, which Toren does not have.
- **Programs that only write text show nothing,** because there is no terminal. The desktop can say that the program ended
  without a window. A terminal for them would be a step of its own.
- **Picking files for it is not possible yet.** ADR-0045 allows it, but Linux programs cannot use Toren's file dialog yet
  (ADR-0065, step 8).
- **Windows programs and programs made for Toren** are not part of this.

So the first version is safe, but few programs will be useful in it. The app library covers most of what a user wants.

## What changes

| Part | Change |
|---|---|
| `gui/proto` | One operation for Files, one request for the worker |
| `user/gui-control-server` | Passes the file on, shows the outcome, and marks the window. PR 977 touches the same files |
| `apps/powerbox` | The question, and the grant on one file |
| `user/shell` (the worker) | `StartFile` |
| `user/tfs-server` | The worker's endpoint may empty the one folder for such programs |
| `apps/files` | The command in the menu |
| `kernel/` | Nothing |

About three small pull requests: the worker with a test, the question with the grant, and then Files.

## Risks

- A hostile program is then one click away. It meets the same walls as any Linux program on Toren, but it runs native code,
  and a hole in the kernel or in `tfs-server` is reachable from it.
- The worker holds the start of every installed app. A crash while it reads a hostile file would end them all. The file's header
  is read by code that already reads strangers' files from Flathub, and that code should be fuzzed first.
- A program can draw a window that looks like the system's. The mark in the title and Ctrl+Alt+Del are the answer, as for apps.

## To decide

1. **May the worker get a grant on one file at a time?** Recommended: yes, with the powerbox handing it out.
2. **When?** Recommended: after step 7 of the app library (its window) and the fuzzing. Before that there are few programs that start.
3. **A question at every start of such a program?** ADR-0045 calls the question a trial. Recommended: the first time for each file.
