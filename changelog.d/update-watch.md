### Toren looks for updates by itself once a day

- With the setting `updates.check` on, Toren asks GitHub once a day whether there is a newer version, and remembers the newest answer on the encrypted
  disk, so that an old one cannot hide a new version (ADR-0058). Nothing is downloaded or installed by itself.
- It is silent when there is no update. After 30 days without being able to check it will say so.
- Off by default, and without effect until Toren has a key for the daily notices. The line in the desktop, the switch in Settings and the question in the
  installer come next.
