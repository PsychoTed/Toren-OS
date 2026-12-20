### Powerbox: Permissions page, kept grants and recent files (ADR-0037 step 4b)

- Every launched app's title bar has a padlock button that opens the app's Permissions page, a
  trusted powerbox window; the Apps menu has Settings > App permissions with one row per app. The
  page shows the declared permissions as switches, every granted file and folder (kept and this
  session's) with Remove, and Add folder..., Remove all and Close. Changes revoke at once.
- The file dialog has a check box, off by default: "Let <app> open this file again later", or for
  a folder "Always allow <app> in <folder>". Kept grants are stored in `/config/powerbox/grants`
  (ADR-0038), at most 256 per app, least recently used dropped first, and come back through
  `RecentFiles` (at most eight, no dialog).
- `tfs-server` (protocol 3 version 3): `GRANT_OBJECT` (op 13) grants by object and folder number,
  so a kept grant follows renames; `GRANT` replies with both numbers; `REVOKE` also revokes what was
  opened or created through the grant; only the powerbox reaches `/config/powerbox`, and nothing
  there is ever granted.
- App exit revokes the app's grants at once, also while a dialog or page is open: the powerbox
  waits for exits on its own thread (link protocol 7 version 2: `WAIT_GONE`, `PAGE`; `JOB` carries
  the app's manifest ID, label and grant bits).
- Toolkit: a `checkbox` widget (semantic role `CheckBox`, ` checked` in the QEMU trace).
  `toren-fs`: `grant_object`, `read_file`, `write_file`, `make_folder`, `remove`.
- The QEMU check `apps/powerbox/check-qemu.py` also ticks the keep box, checks that the grant is
  saved, asks for recent files, opens the Permissions page and lets the app exit while it shows.
