### Linux programs find their threads in `/proc`

- `/proc/<number>/task` has a folder for each thread, with its name and state. Each program of Chromium counts its threads there, and ended if it could not. The limits of `inotify` are in `/proc/sys/fs/inotify`. No kernel change.
