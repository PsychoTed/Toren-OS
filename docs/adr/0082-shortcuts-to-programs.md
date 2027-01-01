# ADR-0082: A shortcut is a file with a program's id, which only the desktop can start

- **Status:** Proposal
- **Type:** Architecture, security boundary, protocol
- **Date:** 2027-01-01
- **Builds on:** [ADR-0081](0081-files-draws-the-desktop.md) (the desktop's icons), [ADR-0065](0065-an-app-library-with-flathub.md) (installed programs)

## Why

The user wants programs on the desktop, by "New shortcut" there and by the right button on a program in the Apps menu. Files draws the desktop and may write in the user's home. It does
not know which programs there are and cannot start one. The compositor knows and can, and must not get anything of the home.

## Decision

1. **A shortcut is a file**, `<name>.shortcut`, with the id of a program and a picture of 64 by 64 pixels (`gui/proto/src/shortcut.rs`). It can be renamed, moved, copied and deleted as any other file.
2. **It says which program, and nothing else.** There is no command, no argument, no file to open and no right in it. Whoever can write a file on the desktop can at most have the user start
   something that the user has installed, in the way in which the menu starts it.
3. **The compositor makes it**, since it has the names and the pictures. It writes the bytes of the file to a memory object and gives that to the desktop's own window, as `FileChosen` with the kind
   `Shortcut`. Files writes them to the disk under the program's name and never over another file.
4. **"New shortcut" asks in the Apps menu** (`ChooseProgram`). Files does not get to see the list of programs, only the one that the user chooses.
5. **Files asks the compositor to start it** (`StartProgram`, with the id). Only an app with the grant `home`, which is Files, may ask, only after a key or a button, and one press starts one program. The
   compositor looks for the id among the programs in the menu. If it is not there, the desktop says so.
6. **An arrow lies on the picture** of every shortcut, drawn by Files and not part of the file.

## What was not chosen

- **Only the id in the file, and the picture from the compositor each time.** Files would have to ask for each one, and could then ask for the picture of any program.
- **Linux' `.desktop` files and Windows' `.lnk`.** Both hold commands. A file that came from somewhere else would then start what its writer wants.
- **A list of shortcuts in the compositor.** The desktop would have two sources, and deleting, renaming and copying would have to be written again.

## Limits

- Somebody who can write on the desktop can give a shortcut to one installed program the name and the picture of another. The program that starts is still one that the user has, with its own rights, and
  its window has its own name.
- The picture is the one that the program had when the shortcut was made.
- A shortcut stays when its program is removed.
