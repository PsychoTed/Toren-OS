### Theme import: the import worker

- New program `theme-importer`: it takes one read-only file the user picked, lets the isolated reader
  parse it and saves the checked values as a new theme. It never applies a theme, replaces one or opens
  a file by name, and a file that never answers cannot hold it for more than four seconds. The kernel
  does not start it yet (#670).
