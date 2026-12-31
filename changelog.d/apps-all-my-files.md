### Apps: all my files

- An installed app that asks for the whole home, and every Windows program, has a switch "May use all your files" on its permissions page and in the list of all apps. It is off at first, takes effect at once in an app that runs, and stays after a restart.
- The app then finds the user's files in `/user`, with links to Documents, Music, Pictures, Videos and Desktop in its home, and a Windows program on the drive `U:`. Settings, saved passwords, the trash and what other apps keep are never there.
- `tfs-server` serves the home as a tree that can be closed and opened while programs use it (`TREE_OF_HOME`, `OPEN_HOME`), and serves up to 31 trees instead of 24.
- The worker for installed apps and the powerbox know the new right (protocol 14 version 12, protocol 7 version 6).
