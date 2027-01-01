# apps: programs on the app toolkit

Apps built on `toren-gui`'s declarative toolkit (ADR-0033). This is a Cargo
workspace of its own: the toolkit needs a heap, and in the `user/` workspace
Cargo would turn its `app` feature on for every program that uses
`toren-gui` (the compositor, the terminal), which have none.

| Crate | What it is |
| --- | --- |
| `toren-app` | The Toren backend (ADR-0033 step 5): `toren_app::run(start, name, app, translations)` runs one `App` in one compositor window. It owns the heap (1 MiB, growing on demand; window frames are painted straight into the shared buffer, not on the heap), a UI thread with a 1 MiB stack, the window protocol (configure, shared pixel buffers, frame credit, close, reconnect after a compositor restart), keys, pointer buttons and app timers, and follows the user's theme and language from the settings service live. |
| `calculator` | The first app (step 6): exact decimal arithmetic (16 significant digits, no binary floating point), keyboard and keypad, Fluent texts in `i18n/` (en and sv by hand, de and fr machine-translated). |
| `files` | The file manager (ADR-0045): the home folder with its places beside it, columns to sort by, new folder, rename, cut, copy, paste, delete and a trash can. The place System shows the rest of the system to look at; after an unlock behind Ctrl+Alt+Del, the files in `/system/assets` can be replaced with the user's own, and the originals come back with a click (ADR-0064). The same unlock opens the place App data, with what the apps have saved. The only app with the grant `home`. A double click opens folders; files and programs wait for GUI-172 and GUI-173. |
| `event-viewer` | What has happened since the computer started: crashes, events and logs, for system services, programs, the kernel and the hardware. The only app with the grant `log-read` ([ADR-0046](../docs/adr/0046-logs-for-crashes-the-system-and-the-hardware.md) section 6). |
| `library` | The app library: finds, installs, updates and removes Linux apps from Flathub ([ADR-0065](../docs/adr/0065-an-app-library-with-flathub.md)). The only app with the grant `packages`: `user/packages` does the work, and the window searches in the list itself. `cargo test -p library -- --ignored` with `SHELF_FILE` runs it with a whole list. |
| `music-player` | Music: plays one WAV or MP3 file that the user opens ([docs/SOUND.md](../docs/SOUND.md)). The first app with the grant `sound`, and the first built with SSE (`SSE_APPS` in the Makefile, ADR-0060). |
| `usage` | Performance: live graphs of the processor, its cores, the memory and the threads, and a table of the running programs. The only app with the grant `usage` ([docs/APPS.md](../docs/APPS.md), "Usage"). |
| `weather` | The weather in a town, now and for seven days. The user finds the town by country and search, and chooses among the weather services that cover it. The first app with the grant `network`. `user/toren-weather` does the asking ([docs/NETWORK.md](../docs/NETWORK.md)). |

Every visible text goes through Fluent (CONTRIBUTING rule 6): `i18n/en.ftl`
is the source, the build script turns its IDs into Rust constants and
checks every translation's syntax, and `tools/check-i18n.py` checks that
`sv`, `de` and `fr` have the same IDs.

## Documentation

The app API is the rustdoc of two crates, built with different settings,
so one command builds both:

```sh
make app-docs
# toolkit: gui/target/doc/toren_gui/app/index.html
# backend: apps/target/x86_64-unknown-none/doc/toren_app/index.html
```

That runs these two (one `cargo doc` cannot select both packages: they are
in different workspaces):

```sh
# The toolkit: widgets, App, Ui, keys, timers. The `app` feature without
# the headless default.
cargo doc --manifest-path gui/Cargo.toml -p toren-gui --no-default-features --features app,bundled-font --no-deps
# The Toren backend: `toren_app::run`, the program template, the heap.
# It only exists for the Toren target; a host build shows almost nothing.
cargo doc --manifest-path apps/Cargo.toml -p toren-app --target x86_64-unknown-none --no-deps
```

Start with `toren_gui::app` (a whole app as a tested example) and the
crate page of `toren_app` (every file a new app needs: `Cargo.toml`,
`build.rs`, `main.rs` with the entry point and the generated message IDs).
ADR-0033 and [docs/API.md](../docs/API.md) explain the design around it.

## Build, test, run

```sh
cargo test --manifest-path apps/Cargo.toml          # logic and toolkit, on the host
make iso                                            # builds apps/ with the rest
make iso TEXT_FIRST=1 APP_FEATURES=calculator/test-trace         # apps print their semantic tree
python3 apps/check-calculator.py build/toren-x86_64.iso
python3 apps/crash-notice.py build/toren-x86_64.iso      # F12 crashes a test build: desktop notice
python3 apps/app-rights.py build/toren-x86_64.iso        # an installed app loses the internet and the user's files while it runs, from its page and from the list
python3 apps/desktop-icons.py build/toren-x86_64.iso     # the icons on the desktop and their menus, with the pointer alone
python3 apps/menu-groups.py build/toren-x86_64.iso       # it stands among Toren's own programs in the Apps menu, and the user can move each of them
python3 apps/windows-shortcuts.py build/toren-x86_64.iso # what Windows installers put on the desktop comes there, once
python3 apps/toren_qemu.py build/toren-x86_64.iso calculator   # any app: smoke test
python3 tools/check-apps.py                         # manifests and workspace agree
python3 tools/check-menu-growth.py                  # compositor tests with extra apps
python3 tools/app-ci.py list                        # what CI runs for each app
```

## Adding an app

`toren_app`'s crate documentation has the program template (`Cargo.toml`,
`build.rs`, `main.rs`). An app is registered by its manifest alone (ADR-0036): nothing in the kernel,
the compositor or `limine.conf` names it. For an app with the ID `echo-grid`:

1. **Crate:** `apps/echo-grid/` with `Cargo.toml` (`name = "echo-grid"`, so the
   binary is `echo-grid`), `build.rs` and `src/` as in `calculator`, and add
   `"echo-grid"` to `members` in `apps/Cargo.toml`.
2. **Texts:** `apps/echo-grid/i18n/en.ftl`, `sv.ftl`, `de.ftl`, `fr.ftl` with the
   same IDs (`tools/check-i18n.py`), including the menu label, for example
   `echo-grid-title = Echo Grid`.
3. **Manifest:** `apps/echo-grid/app.conf`:

   ```
   # App manifest (ADR-0036): a request, never a grant.
   id = echo-grid
   label = echo-grid-title
   category = Game
   grants = window settings-read keymap
   ```

   | Key | Meaning |
   | --- | --- |
   | `id` | The folder, crate, binary and boot module: 1–24 of `a-z`, `0-9`, `-`. |
   | `label` | A message ID in the app's own `i18n/*.ftl`: the Apps menu and dock label. English is required. |
   | `category` | Optional. What the app is, a freedesktop main category: `AudioVideo`, `Development`, `Education`, `Game`, `Graphics`, `Network`, `Office`, `Science`, `Settings`, `System`, `Utility`. It says where the app begins in the Apps menu: `Game` in Games; `Development`, `Settings` and `System` in Tools; all others, and no category, in Programs. The user can move it. It gives no rights. Anything else fails the build. |
   | `grants` | From a closed list: `window` (required), `settings-read` (theme and language, read only), `keymap` (the keyboard layout as the app's argument; `toren_app::run` expects it), `files` (may ask for the file dialog: open read-only, save; ADR-0037), `files-rw` (may also open files read-write and pick folders; needs `files`), `theme-import` (Settings only: the theme import worker, ADR-0043), `logs` (Settings only: the log worker, ADR-0046), `usage` (Performance only: which programs run and what they use of the processor and the memory, as the capability `system-info`), `log-read` (Event Viewer only: the events and the logs, ADR-0046; never with `network`), `home` (Files only, instead of `files`: the user's whole home folder without a dialog, and the rest of the system to look at, ADR-0045), `network` (the internet, not the home network, as the capability `net`: ADR-0053; `user/toren-web` connects to web servers), `sound` (to play, not to set the volume, as the capability `sound`: docs/SOUND.md, `user/toren-sound`), `packages` (App library only, never with `network`: what installs apps, ADR-0065). The file grants give no file access by themselves: the app gets exactly what the user picks. Every app also has its own data folder without a grant: see "Keep data between runs" below. |
   | `opens` | Optional. The file types Files opens in the app, as lower-case extensions (`png jpg jpeg`). Needs `files`; two apps cannot list the same type yet. The app then gets one `App::file_picked` it did not ask for: the file, read only, or why it could not be opened. A name can lie, so check the content (ADR-0045). |

   Ask only for what the app uses. Anything else fails the build, and adding a grant
   kind is a kernel change, not a manifest edit.
4. **Check:** `python3 tools/check-apps.py`, then `make iso`. CI picks the
   app up from its manifest; to have CI open its window, see "CI" below. The Makefile
   builds every folder with an `app.conf`, copies it to `/boot/user/<id>` and
   adds its module to every boot entry; the compositor's build script reads the
   manifests and puts the app in the Apps menu, among the installed ones and by name.
   Because the menu grows with every manifest, also run the compositor's tests
   with the new app in place: `cargo test --manifest-path user/Cargo.toml -p
   gui-control-server`. They must pass whatever the app count;
   `python3 tools/check-menu-growth.py` (run in CI) adds throwaway manifests
   to prove it. A failure there is a compositor bug, not a manifest error:
   report it as a finding rather than changing the manifest.

### Open and save files the user picks

Put `files` in `grants`. Return `Task::OpenFile(OpenFile::new())` or
`Task::SaveFile(SaveFile::new().suggested_name("notes.txt"))` from `update`,
straight from a click or key: the desktop refuses a file dialog without one
in the last second. The answer comes once, to `App::file_picked`: a
`PickedFile` to `read(max)` or `replace`, or a `PickError`. `Cancelled` means
the user closed the dialog, so show nothing. The app sees the file's name,
never its path. Access ends when the last clone of the `PickedFile` is
dropped, or when the app exits. Changing a file that was *opened* also needs
`files-rw` and `OpenFile::writable`.

Reads and replaces block the window, so keep files small. In a headless
test, `ui.take_pick()` returns what the app asked for and
`ui.set_file_picked(..)` acts out the user's answer, with your own
`FileAccess` as the file (`gui/tests/file_picks.rs` does both).

### Keep data between runs (`toren_app::data`)

Every app has a private folder for small files it keeps: a high score, a
draft, its last layout. It needs no grant in `app.conf`, the app never sees
a path, and no other app can reach it (the file dialog hides it). The
window asks for it when it opens; the toolkit then calls
`App::data_ready(true)` (or `false`: a locked disk, or a window not
started by the launcher). With no disk at all the file service keeps its
pool in RAM: the folder works, but is empty again after a restart. In `update` after that:

```rust
// First launch: Ok(None).
let best = match toren_app::data::read("best") {
    Ok(Some(bytes)) => parse(&bytes),
    _ => 0,
};
let _ = toren_app::data::write("best", b"1200"); // whole file, one transaction
```

Names are one level (no `/`); a write replaces the file atomically and is at
most `toren_app::data::MAX_FILE` bytes. Calls block for a round trip to the
file service, so write when something changed, not every frame. In a
headless test, call `ui.set_data_ready(true)` to act out the answer; the
`toren_app::data` calls themselves exist only on Toren, so keep the file
format in a function the test can call. On disk the folder is
`/user/apps/<id>/data` (ADR-0038 section 5). In QEMU, open the app with
`Toren.launch` (through the Apps menu): `start` opens a window the launcher
did not start, which gets no folder. To check that the data survives, see "Data
across app starts" under the QEMU harness below.

### Run and test it in QEMU

```sh
make iso TEXT_FIRST=1 APP_FEATURES=echo-grid/test-trace     # if the app has a trace feature
make run                                       # or boot build/toren-x86_64.iso in QEMU
```

On the desktop (boot entry "Toren OS", or `session --desktop
gui-control-server` from the shell), open the Apps menu (the Toren button or
Super) and choose the app. From the shell, `session --desktop
gui-control-server echo-grid` starts it as the only client of a session, with
the same grants. `run echo-grid` would start it without a window: apps need the
desktop.

### Test it in QEMU (`apps/toren_qemu.py`)

Most of an app is tested on the host: `Ui` runs it headless, and the
toolkit's rustdoc examples show how to press keys and click by the semantic
tree. A QEMU check proves the app in a real window. `apps/toren_qemu.py` is a
harness that knows no app; its docstring explains every step, so a check can
also be written without it:

1. Give the app a trace feature in its `Cargo.toml`:
   `test-trace = ["toren-app/test-trace"]`. Build with
   `make iso TEXT_FIRST=1 APP_FEATURES=echo-grid/test-trace` (several apps: separate with
   commas). The app then prints its semantic tree on the serial port after
   every frame that changed it:
   `echo-grid: semantics [Window "Echo Grid" 0,0,940,520] [Cell "Row 1, column 1, covered" 35,67,58,57 focused] ...`
   Bounds are logical pixels relative to the window's content, as in a
   headless test; flags are `focused`, `selected`, `disabled`.
2. Boot the ISO with the serial port on stdio and QMP for input
   (`-M q35 -cpu max -m 1G -cdrom ISO -display none -serial stdio -qmp
   unix:SOCKET,server,nowait`). With `TEXT_FIRST=1` the ISO starts with the shell
   prompt `toren:/>` on the serial port; no boot menu keys are needed.
3. Send `session --desktop gui-control-server echo-grid`. The app is the
   only window; its content starts at logical (16, 80) on the screen. The
   PS/2 pointer moves in logical pixels at every output scale, so push it
   into the top left corner first and move relatively from there.
4. Wait for the tree, never sleep: without KVM a large window can take a
   second per frame.

```python
from toren_qemu import Toren            # run from apps/, or add it to sys.path
with Toren("build/toren-x86_64.iso", scale=125) as toren:
    nodes = toren.start("echo-grid")    # boots, opens the app, focuses its window
    cells = [n for n in nodes if n.role == "Cell"]
    toren.click(cells[10])              # or click(node, "right"), drag(a, b)
    toren.wait(lambda nodes: any("focused" in n.flags and n.name.startswith("Row 2, column 2,")
                                 for n in nodes))
    toren.key("right")                  # QEMU key names: ret, esc, kp_enter, shift ...
    toren.wait(lambda nodes: any("focused" in n.flags and n.name.startswith("Row 2, column 3,")
                                 for n in nodes))
```

`python3 apps/toren_qemu.py build/toren-x86_64.iso echo-grid` alone is a
smoke test: it starts the app and prints its first tree. That the app is in
the Apps menu is checked by `tools/check-apps.py` and
the compositor's tests, not by an app's own check.

**Through the Apps menu**, as a user opens it: `toren.launch("echo-grid")`
instead of `start`. Build with the compositor's trace too
(`make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-menu-trace APP_FEATURES=echo-grid/test-trace`,
as CI does; the compositor's full `test-trace` includes it, but also turns F11
and F12 into test faults, so app checks do not use it):
after every menu key the compositor prints `gui-menu: <group id> <entry>`,
such as `gui-menu: programs app:echo-grid` (`app:` + the manifest id for an
app entry, `gui-menu: closed` once it closes). `launch` opens the full
desktop, presses Super, goes through the groups with programs until the line names the app,
then presses Enter. It never reads pixels or translated text, so the groups,
their order and the language do not matter. A menu-launched
window is placed by the desktop, not at (16, 80): use the keyboard, or
`home()` and the tree, rather than fixed screen points.

**Data across app starts** (`toren_app::data`): without a disk the pool is
in RAM and gone when QEMU stops. Pass `disk=` and the harness attaches a raw
image as a virtio disk; a blank image is created if the path does not exist,
and the file service formats it (it formats only a virtio test disk on its
own, never a real one). `toren.pool` then says what happened: `"created"` on
the first boot, `"mounted"` on later ones; if the files went to RAM instead
(a disk the service would not use), `Toren(...)` raises with the
`tfs-server: WARNING` lines. Each `with` block is a fresh boot, so a fresh
process of the app against the same disk:

```python
import os, tempfile
from toren_qemu import Toren
disk = os.path.join(tempfile.mkdtemp(), "data.raw")   # new each run: start blank
with Toren("build/toren-x86_64.iso", disk=disk) as toren:
    assert toren.pool == "created"
    toren.launch("ion-weave")           # the data folder needs the launcher
    ...                                 # play until a record is set
    toren.wait_for("Status", "Best 1200")
with Toren("build/toren-x86_64.iso", disk=disk) as toren:
    assert toren.pool == "mounted"
    toren.launch("ion-weave")
    toren.wait_for("Status", "Best 1200")   # read back by the new process
```

Leaving the `with` block kills QEMU without a shutdown. That is fine: each
`toren_app::data::write` is one committed transaction before it returns, so
what the app wrote is on the image. The harness has no helper to close a
window and launch the app again within one boot (the compositor prints no
line when an app exits that a check could wait for); a reboot is the
supported way to start a fresh process. Do not attach the same image to two
QEMU processes at once.

### Measure a frame

A `test-trace` build also prints, every two seconds:

```
ion-weave: stats 2149 timers=8 frames=9 draw=466 submit=485 trace=511 credit=0
```

over that many milliseconds: timer passes that delivered a message, frames
submitted, and milliseconds spent rasterizing (`Ui` to pixels), in the
Submit call (the compositor copying the frame), printing the semantic tree
on the serial port, and waiting for the compositor's frame credit
(`DrawNext`) with a frame ready. Credit near zero means the compositor is
not what holds the app back. The line above is Ion Weave at a 60 Hz timer
in QEMU without KVM: about 55 ms each to draw, copy and trace one frame,
so about 6 frames a second. Measure the app's own cost on the host instead,
in a release build, with `Ui::tick` and `Ui::paint` in a loop (2.4 ms for
the same frame); see the canvas rustdoc for the budget.

## CI: how an app gets tested

The `apps` job (`.github/workflows/apps.yml`) names no app. It finds every
app by its `app.conf`, so **an app is in CI as soon as it has a manifest**:
do not edit the workflow to add one. `tools/app-ci.py` does the per-app part.

The checks in QEMU run in two jobs, each with its own build of the ISO: `apps-qemu (apps)` has every app's own check, and
`apps-qemu (desktop)` what several programs do together (`apps/menu-groups.py` and the like), Halo Deal at 4K and the powerbox.

**Workspace-wide checks** (every app, nothing to opt in to):

| Check | Command in the job |
| --- | --- |
| Formatting, Clippy, host tests (`cargo test` runs your crate's unit tests and rustdoc examples) | `cargo fmt`/`clippy`/`test --manifest-path apps/Cargo.toml` |
| Fluent IDs alike in en/sv/de/fr | `tools/check-i18n.py` |
| Manifest is a workspace member, category valid, no app ID in kernel or compositor; after `make iso`, every desktop boot entry loads the app | `tools/check-apps.py` |
| Every `apps/check-*.py` belongs to an app | `tools/app-ci.py list` |
| App API docs build without warnings | `make app-docs` |
| Freestanding build and Clippy for Toren, all features | `cargo clippy`/`build --target x86_64-unknown-none` |
| Release ELF `apps/target/x86_64-unknown-none/release/<id>` is a valid static executable; its size is printed | `tools/app-ci.py elf` |
| The Apps menu still fits with 1, 5 and 60 apps | `tools/check-menu-growth.py` (`user` job) |

An app that asks a server on the internet has a feature `test-server` too (App library asks the package service, which has `packages/test-service`), which CI's ISO gets: it then asks the
server that its QEMU check runs (`check-weather.py`).

**Per-app QEMU check** (opt in by convention, two things):

1. A `test-trace` feature in `apps/<id>/Cargo.toml`
   (`test-trace = ["toren-app/test-trace"]`). CI builds **one** ISO with the
   trace feature of every app that has one:
   `make iso TEXT_FIRST=1 USER_FEATURES=gui-control-server/test-menu-trace
   APP_FEATURES="$(python3 tools/app-ci.py features)"`
   (today `calculator/test-trace,echo-grid/test-trace`). The compositor's
   `test-menu-trace` is there for `Toren.launch` and the pointer: it only
   prints the `gui-menu:` and `gui-pointer:` lines.
2. A script `apps/check-<id>.py` (the ID exactly as in `app.conf`). CI runs
   `python3 apps/check-<id>.py build/toren-x86_64.iso` for every app that has
   one, one after the other; exit status 0 passes, anything else fails the
   job. The script gets only the ISO path, so put everything else (scales,
   languages) inside it: `check-calculator.py` checks display scale 100 and
   then 125 unless `--scale` picks one. Use `toren_qemu.py` (above) or the
   calculator's check as a model. Keep it under a few minutes without KVM:
   the job has 20 minutes for everything.

An app without `check-<id>.py` is still built, linked and in every boot
entry, but CI never opens its window. A check whose ID has no `app.conf`
fails `app-ci.py list`. Before pushing, run what the job runs:

```sh
python3 tools/app-ci.py list                        # your app and what CI will run for it
make iso TEXT_FIRST=1 APP_FEATURES="$(python3 tools/app-ci.py features)"
python3 tools/app-ci.py elf                         # after make iso (release ELFs exist)
python3 tools/app-ci.py qemu build/toren-x86_64.iso # every app's QEMU check (two at a time)
```

Apps are only taken from the repository, at build time: there is no folder on a
running system to drop an app into. Apps from outside the image wait for
signed packages and the owner's approval (ADR-0027, ADR-0034).

## System services: `powerbox`

`powerbox` lives here because it is drawn with the toolkit, but it is not an app: it has no
`app.conf`, is not in the Apps menu, and the kernel starts it with the managed desktop (Makefile
`APP_SERVICES`). It uses `toren_app::serve` instead of `run`: the compositor hands it one window
endpoint per dialog, and `Host::window` runs a toolkit `App` on it. Its QEMU check is
`apps/powerbox/check-qemu.py`, run by its own step in `apps.yml` with an ISO built with
`USER_FEATURES=gui-control-server/test-powerbox APP_FEATURES=powerbox/test-trace`.

## Known limits (next steps)

- Window sizes: an app proposes its size in logical pixels with
  `App::window` (`WindowSpec`, default 600 x 400 width x height); the
  compositor clamps it and the user can resize, maximize and go fullscreen
  (ADR-0033 section 8).
- The loop polls every 16 ms while idle, like the terminal (a parked
  `WaitEvent` cannot be woken by the settings watcher). It wakes earlier
  for an app's timers (`App::timers`).
- Only a `list` scrolls (wheel, scroll bar, keys), by whole rows. There is
  no scrolling container for other widgets yet.
- `canvas` brings tiny-skia into every app binary, used or not (about
  0.6 MB without LTO). Release builds use fat LTO with one codegen unit,
  which drops unused toolkit code: the calculator is 3.13 MB.

### Dock icons

An optional `icon` field in `app.conf` selects bundled artwork. Choose
`calculator`, `grid-3x3`, `club`, `orbit`, `folder`, `cloud-sun`, `music` or the default `app-window`.
The build rejects other values. Apps cannot supply paths.
