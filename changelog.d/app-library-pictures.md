### App library

- Linux apps whose runtime reads pictures in a locked-in helper program now find what they need for that (ADR-0065, step 10). Mousepad from Flathub opens its window; before, it ended at once. The helper has no files, no network and no way to reach other programs. Letters inside SVG pictures are drawn as boxes, because the helper cannot open fonts.

### Linux programs

- `/usr/bin/bwrap` is served by Toren's Linux layer for programs that lock a helper in, and `PR_SET_PDEATHSIG` ends a program with its parent.
- `readlink` on `/proc/self/fd/<number>` gives the path of a file, folder or device that the program opened by name, with ` (deleted)` when that name is gone. GTK's picture loader asks for it. A file that came from another program still has no name here.
