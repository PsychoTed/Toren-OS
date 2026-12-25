### App library: a worker that starts installed apps for the desktop

- The desktop can ask which Linux programs are installed and start one, without a terminal. A worker of its own does it, by the
  code of `apps run`. The Apps menu does not use it yet.
- **It has only what that takes.** Of the files it reaches the installed programs, to read, and the apps' own folders, through an
  endpoint of its own in the file service. Only the desktop can ask it, and the apps end with the desktop.
