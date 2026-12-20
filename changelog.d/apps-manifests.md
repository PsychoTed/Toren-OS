### Apps: registered by a manifest, listed in the Apps menu from it (ADR-0036)

- Each app has `apps/<id>/app.conf` (ID, menu label from its own Fluent files, an optional
  freedesktop main category such as `Game` or `Utility`, grants from a closed list: `window`,
  `settings-read`, `keymap`). Adding an app no longer touches the kernel,
  the compositor or `limine.conf` (GUI-083, GUI-094).
- The compositor's build script generates its app table and the Programs rows of the Apps menu
  from the manifests: uncategorised apps first, then each non-empty category under its translated
  heading (en/sv/de/fr), System with the terminal last; the Makefile builds every
  folder with an `app.conf` and puts its module in every desktop boot entry.
- ABI 0.38: the session launcher request is the app's boot-module name plus grant bits instead of
  an index into a kernel list; the kernel checks the name and gives at most the closed set of
  grants. `TOOLKIT_APPS` is gone.
- `tools/check-apps.py` (CI): every manifest is a workspace member, no app ID is written into the
  kernel or the compositor, and every desktop boot entry of the built ISO loads every app.
- `apps/README.md` "Adding an app": the steps from crate to Apps menu and a QEMU recipe.
