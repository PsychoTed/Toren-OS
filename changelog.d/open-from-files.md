### Files opens a file in the app for its type

- A double click or Enter on a picture in Files opens it in Pictures (issue #759). The system chooses the
  app by the file's type, and the app may read that one file and nothing else.
- A file is never run this way, whatever its name says. When no app opens the type, Files says so.
- Apps list their types with `opens` in `app.conf`. GUI protocol 18.
