### Linux: what browsers ask for

- A program hears who sent a message to its socket (`SO_PASSCRED`, `SCM_CREDENTIALS`), which Chromium uses between its
  processes.
- Programs can write to a mapped file while others have large files mapped only for reading. Before, the readers could take
  all the room that the file service has for that, and the writer got an error.
