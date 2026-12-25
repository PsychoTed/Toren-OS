# GUI theme import

**Implemented today.** A caller with the general settings endpoint can use
`Client::import_theme` with a fresh ID and a validated candidate. The service
checks the 116-byte numeric record again and serializes a private snapshot.
The eight-file limit applies. A duplicate ID fails, even for an unreadable
snapshot. Activation is a separate action.

## From the window to the reader

1. A window with the `files` manifest permission and recent user input requests
   `PickRequest::open_file(false, false)` from Powerbox through its GUI connection.
   Accept one `FileChosen` file for that serial and wait for `PickEnded::Done`.
   Close the handle on cancellation, mismatch or failure.
2. Move the read-only file capability to a trusted import
   worker over a private endpoint. Keep the window responsive while waiting.
   The worker checks file kind, read-only access and size, reads at most 64 KiB
   under a deadline and drops the handle. Fail on revocation or a short read.
3. The worker starts the isolated reader with only input and result memory.
   It revalidates the output, saves through settings IPC and returns a typed
   outcome. No paths, source text or file capabilities reach settings-server.

## Who holds what

The worker is `user/theme-importer`. The kernel starts one with every managed
desktop (`kernel/src/theme_import.rs`, docs/ABI.md "Session launcher") and
gives it exactly four capabilities: `theme-import` (receive), `settings-import`
(send), a `spawner` for one child (send) and `image-theme-reader` (read, map).
The image's length comes as the argument `theme-reader=<bytes>`.

An app launched with the grant `theme-import` gets the sender. It calls the
worker through `toren_settings::import::Importer`. The call moves the picked
file's capability, so the sender carries `GRANT`. It is not transferable.

`settings-import` saves a checked theme under a new ID, lists the saved ones
starts a 15-second preview of one, of a display scale or of a resolution (never keeps it), and
nothing else.
The theme keeps the ID inside the file, whatever the file is called.

Without either boot module or the settings service no worker starts, and the
desktop runs as usual. The worker ends with the desktop session, not with the
app. After a crash it is started again, at most three times.

See `kernel/src/theme_import.rs`, `kernel/src/session_launcher.rs`,
`kernel/src/ipc.rs` and `user/tfs-server/src/main.rs`.
