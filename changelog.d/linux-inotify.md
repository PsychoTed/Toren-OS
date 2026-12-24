### Linux programs hear when files change

- `inotify` works, with the same events as on Linux, for what the Linux programs of one `linux` command do with their files. GTK, file managers and `tail -f` use it. What Toren's own programs change is not noticed yet (`docs/COMPATIBILITY.md`, "Watching files"). No kernel change.
- `bind` on a socket that has a name already answers `EADDRINUSE` instead of `EINVAL` if the new name is taken, as on Linux.
