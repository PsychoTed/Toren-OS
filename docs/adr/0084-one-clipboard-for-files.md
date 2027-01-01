# ADR-0084: The windows of Files share what the user cuts and copies, through the compositor

- **Status:** Proposal
- **Type:** Security boundary, protocol
- **Date:** 2027-01-01
- **Builds on:** [ADR-0081](0081-files-draws-the-desktop.md) (Files draws the desktop), [ADR-0019](0019-gui-in-user-mode.md) (the clipboard goes through the compositor)

## Why

The desktop and each window of Files are programs of their own, and each kept for itself what the user had cut or copied. So a file that was cut on the desktop could not be pasted in a window.

## Decision

1. **Files tells the compositor** (`Clip`) what the user has cut or copied: the path, and whether it was cut. Only an app with the grant `home` may, which is Files, and only after a key or a button.
   That there is nothing any more, because it was pasted or removed, needs no press.
2. **The compositor keeps the last one, in memory**, and hands it to every other window of an app with that grant, also to one that opens later. It does not read the path, write it to a log or to the disk.
3. **It is a path and not a capability.** Every window that gets it has the user's home already, so it opens nothing for anybody. Whoever pastes uses its own right to the home, and the file service checks the path as any other.
4. **The windows are told at once**, and not when the user pastes, so that "Paste" is only there when there is something. ADR-0019 wants a clipboard to be read only on a paste, so that no app learns what another
   has copied. Here the reader has the right to see the file anyway.

## What was not chosen

- **A file in the home with the path.** It would stay after a new start, be in the snapshots, and every program with the home could write it.
- **The clipboard for texts and pictures between all apps.** It needs the one-time capability of ADR-0019 and is not built. This is only for Files.

## Limits

- One file or folder at a time, as before. A link can only be pasted in the window where it was cut, and so can something whose name is no text.
