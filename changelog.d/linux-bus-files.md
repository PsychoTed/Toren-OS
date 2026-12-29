### Firefox stays open when its download folder is opened

- Firefox ended when the user opened its download folder. It wants to tell the desktop which folder that is with an open file,
  and the app's own bus said that it takes none. The library behind it (GLib) then ends the whole program. The bus takes them
  now. A message with a file for another program gets an error instead.
- Nothing opens yet: Toren has no answer to "show this folder" for Linux programs.
- Linux programs that ask for a limit on the disk (`quotactl`) hear that there is none.
