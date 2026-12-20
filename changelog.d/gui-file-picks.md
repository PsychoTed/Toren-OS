### GUI: file picks in the protocol (ADR-0037 step 3, protocol 12, ABI 0.40)

- GUI protocol version 12: an app asks for a file pick with `OpenFile`, `SaveFile`, `OpenFolder` or
  `RecentFiles` (ops 35-38; read-write and multiple flags, a suggested save name, a filter label and
  up to eight extensions). The compositor answers `PickStarted { serial }` or rejects it; results
  come later as `FileChosen { serial, kind, name }` with one capability for the chosen object, then
  one `PickEnded { serial, reason }`. New rejections `PickerBusy` (9) and `Unavailable` (10).
  `MAX_ENCODED` grows to fit a 255-byte name plus the filter.
- The compositor allows a pick only for a launched app whose manifest declares `files` (`files-rw`
  for read-write opens and folders), only within a second of a key or button press in that window
  (except `RecentFiles`, which shows no dialog), and one at a time per window. Closing the window
  ends its pick. Each launched window records its app's instance ID for the powerbox. Until the
  `powerbox` service exists (step 4) an allowed pick is answered `Unavailable`.
- Kernel ABI 0.40: session-launcher grant bits 2 (`files`) and 3 (`files-rw`, needs bit 2). They give
  the app no capability; `app.conf` accepts both names.
