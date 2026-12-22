### File service: what a file manager needs (ADR-0045)

- A new right, `home`, gives the bundled Files app the user's home folder without a dialog. No other app can ask for it, settings and other apps' data stay closed, and the app's Permissions page turns it off.
- `tfs-server` lists a folder with dates, and makes, moves, copies and removes below a granted folder (ops 28-32). Moving and copying never replace a file. Copies have no size limit.
- A folder with a symbolic link in it opens in the file dialog again; the link is not shown.
- GUI protocol 15: `Home` (op 47).
