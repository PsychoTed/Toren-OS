# ADR-0074: The computer's memory decides how many windows can be open

- **Status:** Decided in its goal (John, 2026-12-29: no limit on how many windows a user has open; it is up to the user and their system). How it is
  built is a proposal until its pull request is merged.
- **Type:** Architecture, security boundary
- **Date:** 2026-12-29
- **Builds on:** ADR-0019 (the compositor), ADR-0037 (system dialogs), ADR-0039 (the memory decides, not a number), ADR-0055 (windows of Linux programs)

## Context

The compositor had eight places for windows, of which programs of Linux and Windows could have four, and the session launcher started at most four apps.
Those numbers also protected something: one program could not take the memory or the places that the system's own dialogs and the Ctrl+Alt+Del view need.

A larger number would only move the wall. So the numbers go, and what they protected is kept in another way.

## Decision

1. **No fixed number.** Every table in the compositor grows when a window opens. This is the same for Toren's apps, for Linux programs and for
   Windows programs. The session launcher starts any number of apps.
2. **When there is no memory for a window, that window does not open,** and the user is told so. Nothing that is open is closed for it, and the desktop
   goes on. The table for a new window is made before anything is changed, so a failure half way leaves the desktop as it was.
3. **The pixels of programs' windows are in the memory for ordinary programs,** not in the compositor's own. The kernel has a flag for `mem_map` for this
   (ABI `memory-for-windows`).
4. **The compositor's own memory stays for the system.** From it come the system's dialogs, the view after Ctrl+Alt+Del and the compositor's tables.

## Who may use the flag, and what bounds it

Memory for ordinary programs that one of Toren's own programs takes is on the border between the two, so the rule is narrow.

| | |
|---|---|
| Who | A program must meet both conditions: it is in the kernel's fixed list `programs::TRUSTED`, which is part of the kernel's image and cannot be changed while Toren runs, **and** it is the one that has the screen now. That is the compositor and nothing else. Any other gets `CAP_DENIED`. |
| What it gets | New, zeroed pages, to read and write, never to execute. It gets no other program's memory and sees nothing of what the pages held before. |
| How much | 16 MiB in one call. Nothing when ordinary programs have less than a sixteenth of the machine's memory left. |
| What it cannot take | The reserve for Toren's own programs and the kernel. The pages are counted as ordinary programs' memory, so they stop where those stop. |
| Afterwards | The pages go back when the window closes or the compositor ends. |

The self-test `for_apps` checks the bounds in the kernel. The test program `elftest`, an ordinary program, asks for the flag and must be refused.

## What a program that opens windows without end can do

It can fill the memory for ordinary programs. It could do that before too, by asking for the memory itself. Then no other program gets a window until it is ended.
What still works:

- **The windows that are open.** Drawing one takes no new memory as long as its size stays: the buffer that frames are checked in is always as large as the largest window. A window that
  grows when there is no memory keeps its old picture until there is.
- **Ctrl+Alt+Del** and the views behind it. They draw on the screen itself and need no memory for a window.
- **The system's dialogs.** They are drawn in the compositor's own memory. Before the tables grow for a program's window, the compositor checks that a dialog that
  fills the screen would still have room, and refuses the window otherwise. One free place is kept for a dialog as well.
- **Ending the program,** with its close button or from the views above.

None of this is a number that a user meets. The place and the memory are kept for the system whatever number of windows is open.

## The dock

When the windows no longer fit in the dock, even at the narrowest, each program gets one button for all of its windows, with three short lines on it. A click goes to the next
of them. Alt+Tab goes through all windows as before.

## What still ends somewhere

- A handle can name 65535 capabilities. That is enough for about 8000 windows, and the memory ends long before: one window of 800 × 500 takes 1.5 MiB
  for each copy of its picture.
- The system has a thread for each MiB of memory, 512 to 8,192 (512 when this was decided), of which 64 are kept for Toren's own. Every app has a process with a thread or more, so somewhat over 400 separately started programs can run on the smallest computer. The next one does not start. One program can
  have any number of windows. That is a limit of the kernel's scheduler and stacks (docs/MEMORY.md), and not changed here.
- Installed Linux and Windows apps had a limit of their own, four at a time. It is gone (2026-12-31): the desktop's worker that starts them, its spawner in
  the kernel and the file service take as many as there is memory for. The file service serves 1,024 folders, and an app has at most six.

## Alternatives considered

- **A larger number, such as 64.** Somebody meets it one day, and memory for the most windows would be set aside for everybody.
- **All pixels in the compositor's own budget, raised.** The budget protects the rest of Toren from a fault in the compositor. If it covers all windows it protects nothing, and a
  program with many windows would take the room of the system's dialogs.
- **A limit for each program.** It hits programs with many windows, such as editors for pictures, and does not stop somebody who starts the program twice.
- **Each program pays for the compositor's copy itself.** That is more exact, but the kernel would have to know which program a window belongs to. It can come
  later without a change that users see.
