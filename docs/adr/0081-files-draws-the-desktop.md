# ADR-0081: Files draws the desktop's icons, in a window below all others

- **Status:** Proposal
- **Type:** Architecture, protocol
- **Date:** 2027-01-01
- **Builds on:** [ADR-0031](0031-desktop-shell-layout-glass-and-workspaces.md) (the desktop's parts), [ADR-0037](0037-powerbox-file-open-and-save.md) (picked files),
  [ADR-0045](0045-the-file-managers-access-to-the-home-folder.md) (Files)

## Why

The user wants what other systems have: files and folders on the desktop, and a menu with "New folder", "New text document", "Cut", "Copy" and "Paste" when the right
button is pressed there.

What this needs exists already, in Files: the right to the user's home, the clipboard for files, the trash, the question for a name, and "Open with". The compositor has
none of it, and must not get it. It draws the whole screen and hears every key, so it should know as little as possible about files.

## Decision

1. **The desktop shows the folder `Desktop` in the user's home.** There is no other list of what is on it. A program that may write there puts something on the desktop, and the
   shell, Files and the desktop always agree.
2. **Files draws it**, in a process and a window of its own. The compositor starts it with the desktop, and again if it ends. After several short runs in a row it stays away, and
   the desktop works without icons.
3. **The window has a state of its own, `Desktop`.** It lies below all others, fills the area between the two rows, and has no frame. It is not in the dock, not among the
   windows that Alt+Tab goes through, and cannot be moved, closed or minimized. Only the compositor gives a window this state, and it gives it only to the Files that it started
   itself. A program that asks for it is refused.
4. **The background shows through.** In this state, and no other, the fourth byte of each pixel says how much the pixel covers, and the colours are premultiplied with it. The
   compositor mixes them with the background. In all other windows the byte still means nothing, so no program can make a window that looks like a part of another.
5. **The desktop stays in its folder.** A folder on it opens in an ordinary window of Files. `ShowFolder`, which installed apps have for their folder in Downloads, takes a path below the home
   when Files asks. The new window gets its own right to the home, as always.
6. **The menus are those of Files.** A command is written once, and is in the window and on the desktop.

## What was not chosen

- **The compositor draws the icons.** It would need the user's home, and all that Files can do with it a second time.
- **A new program.** It would be Files without its window, with the same rights.
- **See-through windows for all programs.** Nobody needs them for this, and a window that shows what is below it can trick the user.

## What it costs

- **Memory.** One more process, and a window as large as the screen: four bytes per pixel in each of the program's pictures, and in the compositor's copy. One picture is 8 MiB at 1920x1080 and
  32 MiB at 3840x2160. Measured in QEMU with nothing else open, all ordinary programs together (the compositor with its wallpaper, the powerbox and Files) used 32 MiB at 1280x800 and 113 MiB at 3840x2160.
- **Time.** When the background is drawn again, the pixels of the desktop are mixed with it where no window covers them. A pixel that covers nothing costs one comparison.
- **Every three seconds** the desktop looks at its folder, since the file service does not tell when something changes in it.

## Limits

- Icons stand in columns in the order of Files. They cannot be put just anywhere.
- What does not fit is behind a last entry that says how many there are, and opens the folder.
- The clipboard for files belongs to each Files. What is cut on the desktop cannot be pasted in a window of Files yet. (It can since [ADR-0084](0084-one-clipboard-for-files.md).)
