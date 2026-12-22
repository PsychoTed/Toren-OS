### Toolkit: open and save files the user picks (ADR-0037 step 5, toolkit part)

- `Task::OpenFile`, `Task::SaveFile` and `App::file_picked`: a toolkit app with the manifest grant `files`
  asks for the system's file dialog and gets exactly the one file the user chose, never a path.
- `PickedFile::read(max)` refuses a larger file; `replace` swaps the whole contents in one step.
- A cancelled pick, a folder, a second file or a lost desktop closes the file and gives the app nothing.
