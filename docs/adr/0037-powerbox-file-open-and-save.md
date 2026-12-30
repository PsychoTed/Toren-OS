# ADR-0037: Powerbox file open and save for apps

- **Status:** Decided (John, 2026-12-20)
- **Type:** Architecture
- **Amended by:** [ADR-0045](0045-the-file-managers-access-to-the-home-folder.md) (the grant `home`), [ADR-0070](0070-apps-draw-their-own-header-the-system-is-gold.md) (where the padlock is, and the dialogs' colours)
- **Supplements:** [ADR-0019](0019-gui-in-user-mode.md), [ADR-0025](0025-secure-attention-key-and-display-path.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0029](0029-app-facing-rust-api.md), [ADR-0033](0033-app-toolkit-api.md), [ADR-0036](0036-app-manifests-and-the-apps-menu.md)
- **Date:** 2026-12-20

## Context

The next toolkit app is a text editor (Notepad). It is the first app that must open and save the
user's files. ADR-0027 requirement 2 says how this must look: the user picks a file in a
system-owned dialog (the *powerbox*), and the app receives a capability for that file or folder and
nothing around it. ADR-0029 says the same from the API side: no global `open("/path")`, file access is
relative to a capability the app was given. Neither says who draws the dialog, what the capability
is, how long it lives, or what an app author writes. This ADR does.

What exists today (main at 38c97bb):

- **`tfs-server` is path based and stateless** (`user/tfs-protocol.rs`, protocol 3). Every request
  names an absolute path. The only access control is *which endpoint* a request arrived on
  (`tfs-server/src/access.rs`: `tfs` = everything outside the settings directories, `tfs-settings` =
  only those). Anyone holding the `tfs` endpoint can read and write the whole volume. Apps do not hold
  it today, and must never hold it.
- **The kernel has no badges.** docs/CAPABILITIES.md describes service objects as "endpoint + badge",
  but no badge exists in `kernel/src/cap.rs` or `ipc.rs`: a server cannot tell two holders of the same
  endpoint apart. A process has 256 capability slots (1024 since ABI 0.77, `TABLE_SLOTS`), at most 16 unanswered calls
  (`MAX_PENDING`), and at most 4 capabilities per message.
- **Apps start with a closed set of grants** from `app.conf` (ADR-0036, ABI 0.38: `window`,
  `settings-read`, `keymap`). A new grant kind is a reviewed kernel change, never a manifest edit.
- **The compositor already enforces "only on user input"**: `RequestState` (maximize, fullscreen) is
  honoured only within 1 s of input delivered to that window (ADR-0033 section 8). ADR-0019 and
  ADR-0020 reserve a trusted-surface marker and a layer apps cannot cover.

How other systems do it (checked 2026-12-20):

- **macOS App Sandbox.** The app declares the entitlement `files.user-selected.read-only` or
  `.read-write`. Open and save panels run *in a separate process*, and the system extends the app's
  sandbox to the chosen URLs; a chosen folder covers everything below it. Access lasts until the app
  calls `stopAccessingSecurityScopedResource` or exits. Persistence across launches is opt-in: the app
  stores a *security-scoped bookmark* (optionally read-only) and must resolve it and start access
  again. ([Apple: Accessing files from the macOS App Sandbox](https://developer.apple.com/tutorials/data/documentation/security/accessing-files-from-the-macos-app-sandbox.md))
- **Flatpak / xdg-desktop-portal.** The FileChooser portal is drawn by the host desktop, outside the
  sandbox. The chosen file is exported by the *document portal* as `/run/user/$UID/doc/<id>/<name>`
  (FUSE) with per-app permissions `read`, `write`, `grant-permissions`, `delete`; a `persistent` flag
  decides whether the grant lasts for the session or permanently. Apps that get only transient grants
  lose their recent files after a restart, a known user complaint.
  ([Documents portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Documents.html),
  [KDE bug 476796](https://bugs.kde.org/show_bug.cgi?id=476796))
- **Android Storage Access Framework.** `ACTION_OPEN_DOCUMENT` / `ACTION_CREATE_DOCUMENT` /
  `ACTION_OPEN_DOCUMENT_TREE` show the system DocumentsUI; the app gets a content URI. The grant is
  short-lived unless the app calls `takePersistableUriPermission`; persisted grants are capped per app
  (128 up to Android 10, 512 from Android 11), and new ones fail at the cap.
  ([Android docs](https://developer.android.com/training/data-storage/shared/documents-files),
  [CommonsWare on the grant limit](https://commonsware.com/blog/2020/06/13/count-your-saf-uri-permission-grants.html))

All three agree on the parts that matter here: the dialog runs outside the app, the app gets a handle
to exactly what was chosen, access is short-lived by default, persistence is an explicit, bounded,
system-recorded act, and the system (not the app) owns the list of grants so it can be revoked.

## Decision

### 1. A separate trusted `powerbox` process draws the dialog; the compositor marks it

The file dialog is a user-space process, `powerbox`, started once per session next to
`settings-server`. It is the only GUI program that holds a broad file capability (a new tfs-server
endpoint, see section 3). It is built with the app toolkit (ADR-0033), so it gets the same text
rendering, scaling, themes, i18n and semantics as every app.

The compositor gives `powerbox` a distinct window endpoint (`window-trusted`), granted only by the
kernel at session start, never by a manifest. Windows on that endpoint:

- carry the trusted-surface marker of ADR-0019 in the server-side title bar, which no app can draw;
- stay above their parent app window and cannot be covered by any app window;
- are modal for their parent: the parent gets no input until the dialog closes, other apps do.

The compositor itself does not list directories or parse file names. It stays without file access
(ADR-0019's table: "No files, no network").

### 2. Request flow: the app asks, the compositor vouches, the powerbox grants

1. The app sends `OpenFile` / `SaveFile` / `OpenFolder` on its window session (GUI protocol, new ops).
   Arguments: kind, an optional suggested name (save), optional type filters (extensions plus a
   message ID for the label), `multiple` (open only), wanted rights (read or read-write).
2. The compositor checks the same rule as `RequestState`: the window had user input just before, and has
   no other picker open. "Just before" is 5 s here and not 1 s (2026-12-30): a program on a busy computer can ask seconds after the
   click, and Firefox gives web pages as long. Otherwise `NotAllowed`. It then forwards the request to
   `powerbox` on a private compositor-to-powerbox endpoint, naming the app ID (from the launch, not
   from the app) and the parent window.
3. `powerbox` opens its dialog as a child of that window. Cancel, closing the parent or the app
   exiting ends the request with `Cancelled`.
4. On a pick, `powerbox` asks `tfs-server` to mint a capability for the chosen object with the rights
   the app asked for and the dialog allowed (section 3), and sends it to the compositor, which passes
   it to the app in the reply event `FileChosen { name, kind, handle }`. The app sees the display name
   only, never the full path.

An app never names a path in any of this. The compositor holds the new capability only while it
passes it on; it is already in the trusted computing base for everything the user sees and types
(ADR-0019), so this adds no new trust, and it never asks `tfs-server` for anything itself.

### 3. The capability: a badged tfs-server endpoint

The kernel gains **endpoint badges** (one ABI minor version): a new derive variant mints a `SEND`
capability that carries a 64-bit badge chosen by the holder of the endpoint's `RECEIVE` right, and
`ipc_recv` returns the badge of the capability the call arrived through. A badge cannot be read or
changed by its holder; deriving from a badged capability keeps the badge (rights may only shrink, as
today). Revocation stays the derivation tree's job: revoking the parent cuts every child.

`tfs-server` gets:

- a third endpoint, `tfs-powerbox`, for `powerbox` alone: like `tfs` (the whole user volume, never the
  settings directories), plus one op, `GRANT { object, rights, kind }`, that mints a badged capability
  on the server's `tfs-object` endpoint and returns it;
- object calls through the badged capabilities `GRANT` mints. They are handle-based, not
  path-based. The badge selects a row in a server-side grant table:
  `{ object id (TFS inode, not path), kind file|folder, rights, app, display name }`.

  *Amended in step 2 (PR for tfs-server, 2026-12-20):* the badged capabilities are minted on
  `tfs-powerbox` itself, not on a separate `tfs-object` endpoint. Badge 0 (the powerbox's own,
  unbadged sender) gets the path ops and `GRANT`; any other badge gets only the object ops on its
  own row. A holder cannot change or drop its badge, so this is the same separation with one
  endpoint, one server thread and one kernel object fewer. Badges count up and are never reused,
  which replaces the row's generation; the row records the app so that `REVOKE_APP` (all rows of
  an app, for app exit and "Remove all") needs no capability per app.

Ops on `tfs-object` (protocol 4):

| Op | On | Rights | Meaning |
|---|---|---|---|
| `STAT` | file, folder | read | size, kind, modified time, display name |
| `READ_AT` | file | read | bytes from an offset |
| `REPLACE_BEGIN` / `REPLACE_CHUNK` / `REPLACE_COMMIT` | file | write | stage the new contents in the server's memory, then truncate and rewrite the file in one TFS transaction (the save path; a crash leaves the old or the new contents, never a mix). *Amended in step 2:* not a temporary file renamed over the old one, because the rename would give the file a new object id and break every grant to it. At most 1 MiB per save and 2 MiB for all unfinished saves (`ERR_TOO_LARGE`, `ERR_BUSY`); larger files wait for `WRITE_AT` or a TFS-side "replace contents" |
| `WRITE_AT` | file | write | in-place writes for large files (later; not needed by the editor) |
| `LIST` | folder | read | entries, relative names only |
| `OPEN` | folder | read | a relative name below the folder -> a new badged capability, rights never wider than the folder's; `..` and absolute names are refused |
| `CREATE` | folder | write | new file or folder below it -> badged capability |

Because the table keys on the TFS object ID, a grant survives renames and moves of the file and stops
working when the file is deleted (`NotFound`). A save dialog that names a new file makes `powerbox`
create it empty first, so the app always receives a capability to an existing object.

Rights per dialog: **Open** grants read, or read-write when the app asked for it and declared
`files-rw` (section 6); the dialog states which. **Save** always grants read-write for that one file.
**Open folder** grants what the app declared, and the dialog says "This app will be able to see and
change everything in <folder>" in plain words.

### 4. Lifetime, recent files and revocation

- **Default: until the app exits.** Grants are rows tied to the app's running instance; when the
  process ends (the compositor tells `powerbox`, which tells `tfs-server`) the rows go and the
  capabilities die by revocation.
- **Persistent grants are explicit and owned by the system.** The dialog has one checkbox, off by
  default: for a file "Let <app> open this file again later", for a pick inside a folder "Always
  allow <app> in <folder>" (a persistent folder grant: later picks and opens below that folder need
  no dialog at all). The toolkit's `keep()` only pre-ticks the box; the app can never tick it for the
  user. The record `{ app id, object id, kind, rights }` is stored by `powerbox` in its own private directory
  (ADR-0027 requirement 3), never in the app's. At most 256 persistent grants per app; the oldest
  unused one is dropped, not the new one refused (Android's hard failure at the cap is worse for users).
- **Recent files** are this list plus the session's grants. An app gets them through
  `RecentFiles` on its window session, which returns display names and fresh capabilities only for
  objects it already has a persistent grant to. Nothing outside the app's own grants is ever shown to
  it. The dialog's own "Recent" section (all apps) is drawn by `powerbox` and seen only by the user.
- **Revocation.** Every grant is a row on the app's Permissions page (section 5) with Remove
  (ADR-0027 requirement 5). Removing a row revokes the capability at once; the app sees
  `Revoked` on its next call and must handle it.

### 5. Consent without nagging

Strict boxes that make users fight the system get switched off or worked around; GrapheneOS-style
friction is the failure mode ADR-0027 names. The rules:

- **The pick is the consent.** Choosing a file in the trusted dialog grants it. There is never a
  second "Allow <app> to access <file>?" prompt on top of the dialog.
- **No prompt the user did not start.** An app cannot open the dialog without a click or key in its
  own window within the last second (section 2), and cannot open it again while one is open.
- **One place to see and change everything an app may do: its Permissions page.** One page per app,
  reachable from Settings (Apps -> <app>) and from the app window's title-bar menu ("Permissions...",
  drawn by the compositor, so every app has it and no app can hide it). It lists:
  - what the manifest *declares* (e.g. "May ask to open files", "May change files it opens"), each
    with an on/off toggle; off means the request answers `NotAllowed` and the app cannot ask again;
  - every granted folder and file (persistent rows, plus "this session" rows while it runs), each with
    Remove;
  - "Add folder..." to grant a folder ahead of time (for example a project folder for an editor),
    through the same dialog, so the user can give one app more without the app asking;
  - "Remove all" for the app.
  Changes take effect at once through revocation (section 4).
- **Defaults stay narrow.** Nothing is granted at install. A declared permission only lets the app
  *ask*; what it gets is what the user picks or adds.

The same page and the same three verbs (declared toggles, granted rows with Remove, Add) carry later
grants without a new UI: network (per destination, ADR-0027 requirement 4), camera and microphone
(granted while in use, with the compositor's indicator), screen capture, process listing. Each new
grant kind adds rows to the page and a manifest word, not a new kind of prompt.

### 6. Manifests: two new grants

`app.conf` gets two grants, so the closed list becomes `window settings-read keymap files files-rw`:

- `files`: the app may ask for the picker (open read-only, save). The grant itself gives no file
  access; it only lets the app show the dialog. Without it the GUI ops answer `NotAllowed`.
- `files-rw`: the app may also ask for read-write on files it *opens* and on folders.

Both are visible in the app's permission view (ADR-0027 requirement 1: undeclared capabilities are
never granted silently). In ABI terms they are two new session-launcher grant bits; the kernel only
records them for the compositor, it hands out no file capability.

### 7. Toolkit API (ADR-0033)

```rust
// In update(): ask, and get a message back later.
Command::open_file(OpenFile::new().filter("notepad-filter-text", &["txt", "md"]), Msg::Opened)
Command::save_file(SaveFile::new().suggested_name("notes.txt"), Msg::SaveTarget)
Command::open_folder(OpenFolder::new(), Msg::FolderOpened)

enum Msg { Opened(Result<FileHandle, PickError>), /* ... */ }

impl FileHandle {
    fn name(&self) -> &str;                  // display name only
    fn read_to_end(&self) -> Result<Vec<u8>, FileError>;
    fn replace(&self, bytes: &[u8]) -> Result<(), FileError>; // atomic save
    fn keep(&self) -> Result<(), FileError>; // ask for a persistent grant
}
Command::recent_files(Msg::Recent)           // Vec<FileHandle> the app may reopen
```

`PickError` is `Cancelled | NotAllowed | Busy | Transport`. `FileError` is the L3 `toren-fs` error
(`NotFound`, `NoSpace`, `Revoked`, `Denied`, `Locked`, `Transport`). The L3 crate `toren-fs` owns the
wire format (ADR-0029); the toolkit only wraps it. Large files are read and written in chunks on the
backend thread, never in `update()`. The later `std` port maps `std::fs::File` onto `FileHandle` for
granted objects and returns `PermissionDenied` elsewhere.

### 8. i18n and accessibility

- Every dialog string is a Fluent message in `user/powerbox/i18n/{en,sv,de,fr}.ftl` (ADR-0033 rule 6;
  de/fr marked machine-translated). The app's filter label is a message ID from the app's own files,
  resolved by the toolkit before sending, so the powerbox never reads app files.
- File names are data, never translated, shown as given; invisible and bidi control characters are
  made visible the same way window titles are filtered (GUI-057).
- Keyboard first: type-ahead filter, a path field (Ctrl+L) relative to the places shown, Enter / Esc,
  Tab order fixed. The dialog publishes toolkit semantics (roles, names, states) like every app, so a
  future screen reader reads it with no special case.
- Display scale and theme follow the session settings; no fixed pixel sizes.

### 9. What changes, in order

1. **Kernel** (ABI minor): endpoint badges (mint, receive), two session-launcher grant bits, and the
   `window-trusted` plus `tfs-powerbox` grants for the system processes at session start.
2. **tfs-server**: protocol 4 on `tfs-object`, the grant table, `GRANT` on `tfs-powerbox`, revocation
   on app exit. Fuzzed like the other parsers.
3. **GUI protocol** (version bump): `OpenFile`/`SaveFile`/`OpenFolder`/`RecentFiles`, `FileChosen`,
   the trusted window kind, modal parent. Compositor input-recency check reused from `RequestState`.

   *Amended in step 3 (GUI protocol 12, ABI 0.40, 2026-12-20):* the app's request is answered at once
   with `PickStarted { serial }` or `Rejected` (`NotAllowed`, `PickerBusy`, `Unavailable` while no
   powerbox runs); the results follow as events: zero or more `FileChosen` (each with one capability),
   then one `PickEnded { serial, reason }`. `RecentFiles` shows no dialog, so it needs no user input.
   The compositor records the launched app's instance ID and grant bits per window and keeps the open
   picks (one per window; eight in all until ADR-0074). The trusted window kind, the modal parent and the
   compositor-to-powerbox transport move to step 4, where the powerbox exists to test them.
4. **`powerbox`** (new user program) and **`toren-fs`** (L3 client crate). The per-app
   Permissions page (section 5) is drawn by `powerbox` too, opened from the compositor's title-bar
   menu or from Settings, so the grant list has one owner.

   *Amended in step 4 (2026-12-20):* there is no kernel `window-trusted` grant. The kernel starts
   `powerbox` with the compositor's session, with one link endpoint (`compositor`, SEND|GRANT) and
   `tfs-powerbox`; the link is protocol 7 (`gui/proto/src/powerbox.rs`). The powerbox asks for work
   with `Next`; the compositor answers with a `Job` (the pick, the app's instance ID and a fresh
   window endpoint that only this dialog holds) or `AppGone` for an app that exited. A window opened
   on such an endpoint is the trusted kind: the compositor draws a 3 px trust border in the trusted
   accent outside the dialog's pixels, and a title bar in the trusted colours with an accent bar and
   the word "System" (colour and text, ADR-0024 section 4). It centres the dialog over the app's
   window, keeps it above that window and gives it focus (modal parent in `placement.rs`). A dialog
   has only a close button: it cannot be minimized, maximized, tiled or made full screen, has no
   dock entry of its own, and its parent cannot be minimized under it. The powerbox grants the chosen
   path to the app's instance and passes the badged capability back with `Chosen`; the compositor
   delivers it as `FileChosen` and ends the pick with `PickEnded`. A save to a new name creates the
   file (empty) before granting it. One `FileChosen` per pick for now (no multiple selection).
   Moved to a later step (4b), so this step stays reviewable: the Permissions page, the "Always
   allow" checkbox and persistent grants, and `RecentFiles` answers. Revocation on app exit is delivered between dialogs (`AppGone` waits while a dialog is
   open), which can delay it by one dialog.

   *Amended for GUI-171 (2026-12-22):* the app chooses when its dialog opens, so it could invite a
   double click whose second press lands on Open or Save. The compositor therefore drops key and
   button presses for a trusted window for half a second, counted from its first frame and again each
   time it returns to the front (`dialog_guard.rs`). It judges a press by the kernel's time stamp, so
   one that waited in the queue while the dialog was drawn is dropped too. Closing the dialog from
   its title bar, switching windows and the secure attention keys always work.

   *Amended in step 4b (2026-12-20):* the parts moved out of step 4, with these choices:
   - **Opening the page.** The compositor draws a padlock button left of minimize in every launched
     app's title bar (not the terminal's, not a dialog's) instead of a title-bar menu, since there is
     no such menu yet; the Apps menu gets Settings > App permissions, with one row per manifest app at first
     and since 2026-12-30 a list of all apps ([ADR-0065](0065-an-app-library-with-flathub.md#what-an-app-may-do)).
     From the title bar the page is modal over that window, from the menu it stands alone. Link
     protocol 7 version 2: `PAGE` (op 12) carries the app's manifest ID, its label in the desktop's
     language and its grant bits, with a fresh trusted window; `JOB` carries the same three.
   - **The page** lists the declared grants as check boxes ("May ask to open and save files", and
     "May change the files it opens, and folders" for `files-rw`), the granted rows (kept rows and
     this session's rows, each saying file or folder, read only or can change, always or until the
     app closes) with Remove, "Add folder..." (the folder dialog, then a kept folder grant), "Remove
     all" and Close. Installed Linux and Windows programs have the same page, with switches for the internet, the home network
     and sound ([ADR-0065](0065-an-app-library-with-flathub.md#what-an-app-may-do)). Switching `files` off answers later picks `NotAllowed` and revokes the session
     rows at once; switching `files-rw` off refuses read-write picks and revokes read-write rows.
   - **The check box** is a new toolkit `checkbox` widget (role `CheckBox`). For a file: "Let <app>
     open this file again later"; for a folder pick: "Always allow <app> in <folder>". A kept folder
     comes back through `RecentFiles` as a folder capability, so the app opens anything below it
     with no dialog. The toolkit's `keep()` pre-tick is left for step 5 (toolkit API).
   - **Storage** follows ADR-0038 instead of ADR-0027's "own private directory": one file,
     `/config/powerbox/grants` (format `TPBX` version 1, written as `grants.new` then renamed over
     the old one), holding per app ID the two switches and up to 256 kept rows `{object, parent
     folder, folder or file, read-write, name, last used}`; at most 256 apps and 1,024 rows, the
     least recently used row dropped first. tfs-server refuses every client but the powerbox's own
     unbadged sender under `/config/powerbox`, and never grants anything in or below it.
   - **Granting a kept row** uses a new tfs-server op, `GRANT_OBJECT` (13, protocol 3 version 3),
     which takes the object and parent folder numbers instead of a path, so a kept grant follows the
     file through renames and moves within that folder; a deleted file answers `NotFound` and its row
     is forgotten. `GRANT` replies with both numbers.
   - **`RecentFiles`** answers with at most eight kept rows of the app, newest first, without a
     dialog (no window is opened for it); session grants are not repeated because the app already
     holds them. The all-apps "Recent" section inside the dialog is not part of this step.
   - **Revocation** never waits behind a dialog or a page: the powerbox runs a second thread that
     calls `WAIT_GONE` (op 4) and answers each `APP_GONE` with `REVOKE_APP` at once. `REVOKE` of one
     row now also revokes every row opened or created through it (a removed folder takes its files
     with it).
5. **Toolkit**: the commands and `FileHandle`; then Notepad as the first user.

   *Amended in step 5 (toolkit part, 2026-12-22):* open and save, one file each. Differences from
   section 7:
   - The commands are `Task::OpenFile` and `Task::SaveFile`, and the answer comes through
     `App::file_picked`, like `App::data_ready`. `Task` carries no message type today; when ADR-0041
     changes `Task`, this can become a constructor argument.
   - The handle is `PickedFile { read(max), replace }`. Apps must state how much they read, so a huge
     file cannot fill the heap. It wraps a `FileAccess` trait: `toren-app` implements it with
     `toren-fs`, and an app's host tests with a fake. The toolkit has its own `FileError` because it
     does not depend on any Toren crate that makes system calls.
   - Nothing reaches the app before the pick ended with `Done` and exactly one file. On any other
     ending, a folder, a second file or a lost compositor, the capability is closed.
   - Reads and writes block the window, as `toren_app::data` does, until `Task::perform` exists.
   - Not yet: `open_folder`, `recent_files`, several files, `keep()`.

## Alternatives considered

- **The compositor draws the dialog itself.** One process fewer and the trusted marker is trivially
  honest. Rejected: the compositor would need file access and a directory parser, so a bug in listing
  a hostile file name becomes a bug in the process that sees all input and pixels. macOS and Flatpak
  both keep the dialog out of the compositor/window server.
- **A new `powerbox` process per request.** Smaller standing authority, but a visible start delay on
  every open and a second place that must know the app ID. A long-running service is what
  `settings-server` already is. Can be revisited once process start is measured.
- **One tfs-server endpoint per grant instead of badges.** Works with today's kernel. Rejected as the
  long-term design: every open file costs `tfs-server` a capability slot (256 in total, shared by all
  apps), a kernel endpoint object and one more thing to wait on. Kept as the fallback if badges slip.
- **Path strings as the grant (the app gets "/user/Documents/a.txt", tfs-server checks a per-app
  allow list).** Simplest protocol change, but leaks the user's folder structure to the app, breaks
  on rename, and puts identity checks on every path call. The Flatpak document portal needs a FUSE
  layer for exactly this reason.
- **Persistent by default.** Fewer surprises for users ("why must I pick the file again?"), but every
  file ever opened stays reachable forever, invisibly. Opt-in with a system-owned list is what macOS
  and Android do.

## Consequences and accepted drawbacks

- One new kernel concept (badges). Small, but it touches `ipc_recv`'s result and the capability
  entry, and needs tests for derive-keeps-badge and revoke-through-badge.
- `powerbox` holds read-write access to the whole user volume and joins the trusted computing base
  for files. It must stay small, be fuzzed on file names, and never load app code or app data.
- Apps cannot browse the disk. A file manager, a backup tool or a compiler working on a project folder
  needs `files-rw` plus an "Open folder" pick or a folder added on its Permissions page, which is a real usability cost compared with a classic
  desktop.
- Linux programs (ADR-0017) will need the same grants exposed as paths in their personality's view;
  that mapping is not designed here.
- Drag and drop and "Open with" from a file manager are the same capability hand-over without a dialog
  (ADR-0019: one-time capability on a user action) and will reuse `GRANT`; they are not designed here.
