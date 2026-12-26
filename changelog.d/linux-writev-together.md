### Linux: what is written together arrives together

- `writev` writes its parts in one go, as Linux does. Before, the reader of a pipe could get the first part alone, and if it ended
  just then, the writer was told that half was written. Wine's programs printed `wine client error` for that when they ended.
  It also takes one message to the other program instead of one for each part.
