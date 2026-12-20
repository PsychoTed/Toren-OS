### Powerbox: the trusted file dialog (ADR-0037 step 4)

- New system program `powerbox` (in `apps/`): the file dialog for open, save and folder picks,
  with keyboard and pointer, folders first, filters, type-ahead, save-name entry, and Fluent texts
  in en/sv (by hand) and de/fr (machine-translated). It grants the chosen file or folder to the
  asking app through `tfs-powerbox` and revokes every grant of an app when the app exits.
- New powerbox link, protocol 7 (`gui/proto/src/powerbox.rs`): `Next`, `Job` (with the dialog's
  own window endpoint), `AppGone`, `Chosen` (with the capability) and `End`.
- The compositor hands picks to the powerbox, draws its windows as trusted (a 3 px trust border in
  the trusted accent outside the dialog, and "System" plus an accent bar in the title bar), keeps
  the dialog modal over the app's window with only a close button and no dock entry, and delivers
  `FileChosen` and `PickEnded` to the app.
- The kernel starts `powerbox` with the managed desktop when the module is on the boot entry
  (link endpoint SEND|GRANT, `tfs-powerbox`, settings read).
- Toolkit: `toren_app::serve` and `Host` for programs that open their windows on endpoints they
  receive, and a `selected` state for buttons. `toren-fs`: `Grantor::list`.
- QEMU check `apps/powerbox/check-qemu.py` (picks a file, saves a new one) in the apps workflow.
