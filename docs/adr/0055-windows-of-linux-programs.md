# ADR-0055: Windows of Linux programs

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture, security policy
- **Supplements:** [ADR-0024](0024-window-decorations.md), [ADR-0051](0051-a-service-for-what-linux-programs-share.md), [ADR-0054](0054-files-in-memory-belong-to-the-programs-service.md)
- **Date:** 2026-12-23

## Context

A graphical Linux program connects to a window server through a socket and speaks the Wayland protocol. It shares memory with its pictures.
The library `linux/wayland` is the server's side of the protocol. Somebody has to run it, and somebody has to be allowed to open
windows on Toren's desktop.

An app gets the endpoint of its one window from the session launcher, before it starts (ADR-0036). A Linux program is started
from a shell, may open several windows or none, and nobody knows before.

The first version never gave a new window the focus. Somebody who has just typed `linux foot` then types on in the wrong window, so
point 5 below was added the same day.

## Decision

1. **The service of the `linux` command is the window server** (ADR-0051). It has the programs' sockets and the memory with their pictures
   already (ADR-0054). A second thread does it, which starts when the first program connects, so that drawing does not hold up the
   programs' other calls, and a program without windows costs nothing.
2. **A new endpoint, `windows`, is the right to ask for windows.** The kernel makes one for each start of the compositor and gives the sending side to the
   shells of terminal windows only. A shell hands it to the service of each `linux` command, and to nothing else that it starts. The programs do not get it:
   they have a socket, and the service decides what it means.
3. **A window is an ordinary connection to the compositor**, as an app's is. The compositor draws the frame, the title and the buttons, and has the same limits for
   its size and its buffers. It needs to know nothing about Wayland.
4. **Pictures are copied once, into memory of the service.** The compositor reads only that. A program can write to its own picture at any time, make the
   file shorter or never let go of it, and none of that reaches the compositor.
5. **A command that the user has just typed gives its windows the focus**, until the user presses a key, clicks or switches window. The compositor itself
   sees the Enter in the terminal window. The shell then asks it, through `windows`, to start a command, and says when it read that Enter. The
   compositor answers with an endpoint for this command alone, which has the command's number as its badge (ADR-0037), and the shell hands that to
   the service instead of its own. This is the one-time token of [ADR-0019](0019-gui-in-user-mode.md): the kernel keeps the number, so nobody can
   guess it, change it or use another command's. When such a window closes while it has the focus, the terminal gets it back.
6. **After that a command's windows pass the focus on among themselves.** A new window gets it if another window of the same command has it, or had
   it when it closed and the user has done nothing since. An installer that asks one question after the other needs that: Enter closes the first
   question, and by point 5 alone the next Enter would go to the terminal. The compositor knows which windows belong together by the command's number
   from point 5. A command gets no keys this way that the user had not already turned to it.

What somebody with `windows` can do at most, which is also the most that a Linux program can do through its service:

| | |
|---|---|
| Number | As many as there is memory for, all commands together ([ADR-0074](0074-the-memory-decides-how-many-windows.md); four before). A dialog of the system always has a place. |
| Memory | For each window what an app has. The service pays for its own copies, within the limit that each process has. |
| Name | The compositor puts "Linux: " before every title, or "Windows: " for a Windows program that Wine runs. The mark of the system's own dialogs (ADR-0037) cannot be had this way. |
| Place | A new window opens beside the one that has the focus, or over it if that is a Linux program's too, below system dialogs and what fills the screen. It does not choose its place. |
| Focus | Only by points 5 and 6, and never from a system dialog. A service cannot start a command itself: only a shell's own endpoint can. Otherwise the user gives it, with a click or a key. |
| Input | Only what is meant for its own window, as for apps. The service does not pass any on to the programs yet. |
| Closing | The program is asked. If it does not close the window, the user can end it with the second try, as with an app. |
| Ctrl+Alt+Del | Unaffected (ADR-0025). While that view is up, requests for windows wait. |
| Everything else | No file dialogs, no clipboard, no pictures of the screen or of other windows. It learns the size and the scale of the screen. |

The startup block had room for 16 capabilities, and the service of a `linux` command needs more. It is 24 now (ABI 0.64). The block with all of
them is 800 bytes and the arguments, and has to fit in a page as before. The kernel's copy of the list in a system call takes 960 bytes of
its stack instead of 640.

## Alternatives considered

- **A process of its own as the window server.** One more process for each command, and it would need the sockets and the memory of the service, message by message.
- **One window server for all Linux programs.** Programs of different commands could then reach each other through it, and a fault in it would take all their windows.
- **Wayland in the compositor.** Then what untrusted programs send would be read in the process that sees everything on the screen and all input.
- **The compositor reads the programs' own memory.** It saves a copy. But a program could change a picture while it is read, and the compositor would depend
  on every program to say when it is done. To be measured again when large windows move.
- **The programs get `windows` themselves.** Nothing would be gained: they do not know Toren's protocol.

- **The first new window after an Enter in a terminal gets the focus**, without a token. A program that has waited in another terminal could take the keys then,
  for example of a password that is asked for next.
- **The focus for the first window only.** A program that shows a splash screen first would lose it when that closes.

## Consequences

- Any program that is started with `linux` in a terminal window can open windows without a question, as on Linux. It cannot from the screen's shell without a desktop.
- When the compositor starts again after a fault, the Linux windows are gone, and terminals that were open can open no new ones.
- A program can open so many windows that no other gets memory for one. The user can still end it, and the system's own views still open (ADR-0074).
- A command gets no focus when its shell reads the Enter more than a second after it was pressed, because the shell was busy with the line before. The window opens
  and waits for a click.
- When Linux programs can be started from the menu, that start can give the focus too, as with apps.
