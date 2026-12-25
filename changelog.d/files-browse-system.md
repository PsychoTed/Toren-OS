### Files and shell: look around in the whole system

- Files has a new place, System. It shows everything on the volume from the root folder, to look at and not to change. Files open in their app from there too, read only. Settings, saved passwords, other apps' private data and the trash are never shown. No other app gets this right, and the switch in the app's permissions turns it off together with the home (ADR-0045 section 10, GUI protocol 19).
- The shell has `cd` and `pwd`, also in the desktop's terminal. The prompt shows the folder. `ls`, `cat`, `write`, `mkdir`, `rm`, `foreign copy`, `rhai` and `linux` take paths from there, with `.` and `..`. `cd` alone goes to the home folder.
