### Apps: a private data folder for every app (GUI-115, ADR-0038 section 5)

- GUI protocol 13 pick kind `AppData` (op 44): no dialog, no manifest grant, only for windows the
  launcher started. The powerbox makes `/user/apps/<id>/data` on first use and grants it read-write
  to that app instance; the grant ends with the app.
- `toren_app::data::{read, write}` (one level of small files, atomic replace, at most `MAX_FILE`) and
  `App::data_ready(available)` in the toolkit, called once when the folder is usable or will not be.
- The file dialog never lists `/user/apps` and refuses to grant it, anything inside it, or a folder
  that contains it (`/user`, `/`).
