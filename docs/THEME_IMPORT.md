# GUI theme import

**Implemented today.** A caller with the general settings endpoint can use
`Client::import_theme` with a fresh ID and a validated candidate. The service
checks the 80-byte numeric record again and serializes a private snapshot.
The eight-file limit applies. A duplicate ID fails, even for an unreadable
snapshot. Activation is a separate action. The GUI path below is a proposal.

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

## What is missing

Only shells (console and PTY) hold production `spawner` and `launcher`
capabilities today. The kernel spawn self-test also holds a test spawner.
The terminal window, compositor, Powerbox and settings-server have no spawner.
The compositor's session launcher cannot supply arbitrary child grants.

IPC already moves capabilities. TFS mints a transferable badged sender.
Read-only access is enforced by TFS. A call carrying it needs `SEND | GRANT`
on the destination endpoint. The GUI endpoint goes to the compositor and
the settings endpoints are send-only and reject attachments.

The worker is `user/theme-importer`, but nothing starts it yet. It accepts
exactly four capabilities: `theme-import` (receive), `settings-import` (send),
`spawner` (send) and `image-theme-reader` (read, map), with the image's length as
`theme-reader=<bytes>`. An app calls it through
`toren_settings::import::Importer`, which returns a fixed outcome and the
theme's ID.

[GUI-169 #670](https://github.com/PsychoTed/Toren-OS/issues/670) tracks session
startup wiring. Give only the designated window the worker sender. Give the
worker the receiver, a one-child spawner, the pinned reader image and length,
and `settings-import`. The settings service already serves that endpoint when
the kernel gives it one: it can save a checked theme under a new ID, list the
saved ones and start a 15-second preview of one (never keep it), and nothing else. The reader client already takes the image handle instead of a launcher.
The theme keeps the ID inside the file, whatever the file is called.
No new syscall, terminal bridge or broad folder grant is needed.

See `kernel/src/user_shell.rs`, `kernel/src/session_launcher.rs`,
`kernel/src/ipc.rs` and `user/tfs-server/src/main.rs`.
