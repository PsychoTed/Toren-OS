# ADR-0036: App manifests register apps and fill the Apps menu

- **Status:** Decided (John, 2026-12-29, approved together with others, to be reviewed one by one)
- **Type:** Architecture
- **Supplements:** [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0030](0030-user-space-process-creation.md), [ADR-0033](0033-app-toolkit-api.md)
- **Date:** 2026-12-20

## Context

Until 0.7 the apps the desktop could start were written into three places: the kernel's launcher
list (`TOOLKIT_APPS` and `APPS` in `kernel/src/session_launcher.rs`), the compositor's menu and
launch tables (`launcher.rs`, `menu_tree.rs`, its `.ftl` files) and every boot entry of
`limine.conf`. A new app (Echo Grid, the ADR-0033 docs-only trial, GUI-083 and GUI-094) therefore
needed a kernel change, and nothing said so. That does not scale to contributors, and a kernel
change for every app is the wrong review gate.

ADR-0027 already says each program declares the capabilities it requests in a manifest, a request
and never a grant. ADR-0034 does the same for drivers and keeps manifest parsing out of ring 0.

## Decision

### 1. One manifest per app

Each app is a folder `apps/<id>/` in the apps workspace with an `app.conf` beside its crate:

```
id = calculator
label = calculator-title
category = Utility
grants = window settings-read keymap
```

- `id`: the folder, the crate, the binary and the boot module, 1–24 of `a-z`, `0-9`, `-`.
- `label`: a message in the app's own `i18n/<language>.ftl`, shown in the Apps menu and the dock
  (English required; a missing translation falls back to English).
- `category` (optional): one of the freedesktop.org main categories (Desktop Menu Specification):
  `AudioVideo`, `Development`, `Education`, `Game`, `Graphics`, `Network`, `Office`, `Science`,
  `Settings`, `System`, `Utility`. It picks the sub-group of Programs. Without it the app is listed
  under Programs itself. Using the same IDs as Linux desktop files keeps the menu familiar and maps
  Linux apps (ADR-0017) without a translation table.
- `grants`: what the app asks for, from a closed list: `window` (required), `settings-read` (theme
  and language, get and watch only, GUI-082) and `keymap` (the keyboard layout as its argument).
  ADR-0037 adds `files` and `files-rw` (may ask for the file dialog), ADR-0053 `network` (the internet).
- `icon` (optional): today one of a few bundled names (apps/README.md, "Dock icons"). Decided (John,
  2026-12-21), not built yet: an app brings its own icon as **PNG in several sizes**, freedesktop
  style so Linux apps' icons fit too, and never `.ico`
  ([#645](https://github.com/PsychoTed/Toren-OS/issues/645)).

Unknown keys, grants or categories fail the build with a message that names the file.

### 2. Only from the system image, for now

Manifests are read **at build time** from the repository, by the compositor's build script, and
the Makefile derives the app binaries and their boot-module lines from the same folders. An app
therefore reaches a machine only inside a built image: review of the merge is the approval. There
is no runtime registry and no user-writable place to drop a manifest. Apps from outside the image
wait for the package service and the owner's approval in the trusted UI (ADR-0027, ADR-0034
section 2); that step adds a runtime registry, not a new kernel interface.

### 3. The kernel launches by name, with a closed set of grants

The compositor's launch request carries the app's boot-module name and a bit per grant (docs/ABI.md
"Session launcher", ABI 0.38). The kernel never reads a manifest. It checks that the name is a boot
module and that the bits are within the closed set, and gives a window endpoint plus exactly the
grants asked for. A new grant kind (files through the powerbox, network) is a kernel change reviewed
against ADR-0027/0030, never a manifest edit. The terminal keeps its built-in grants
(`console-host`).

The compositor already holds the launcher, and could start the terminal, whose shell has far more
than any manifest grant; letting it name any boot module with at most window, settings-read and
keymap grants adds no authority. A boot module that is not an app gets nothing it can use.

### 4. The Apps menu is generated

The compositor's build script generates its app table (terminal first) from the manifests. It has no heap and no
manifest parser at run time.

A program's category says in which group of the menu it begins: `Game` in Games; `Development`, `Settings` and `System`
in Tools; every other one, and none, in Programs (`Kind::of` in `gui/proto/src/installed.rs`). The same rule reads `Categories` in the
desktop file of an installed Linux app. A Windows program says nothing, so it begins in Programs. Until 2026-12-31 each
category had a heading of its own, and installed programs had a group of their own.

- **The category is a hint about where to look, never a right.** Whoever makes a program can write anything there.
- The user can move a program to another group, also one of Toren's own. The choice is one digit in the file `group`
  beside the app's data (`/user/apps/<id>/group`, `/user/apps/linux/<id>/group`, `/user/apps/windows/<program>/group`),
  where the app itself does not reach. The worker for installed apps reads and writes it, and `tfs-server` lets it do no more than
  that. All programs on one `C:` move together.
- The same question pins a program to the dock, and a right click on an entry there has a menu of its own. Toren's own apps are
  in the setting `desktop.dock.pins`. That setting has no room for the ids of installed programs: those are in the file
  `/user/apps/.dock`, a line each in their order, where no app reaches. It gives no rights. A
  program that is removed keeps its line, and has its place again if it comes back.
- Since a stranger's program now stands beside Toren's own, one with the same name as one of them shows as "Name (Linux)" or
  "Name (Windows)". Another name that only looks alike is not caught; the picture and the name come from the app.

## Alternatives considered

- **Runtime registry boot module read by the compositor.** Works without a rebuild of the
  compositor, but adds a parser to the trusted compositor and a new grant for a file only the build
  writes. Worth it once packages exist, not before.
- **Kernel reads the manifests or a generated table.** Rejected as in ADR-0034: parsing stays out
  of ring 0, and the kernel binary would change with every app.
- **User-space app launcher with the ADR-0030 spawner.** The right end state, together with the
  session supervisor; it does not block this step, and the request format stays the same.

## Consequences and accepted drawbacks

- Adding an app touches only `apps/`: the crate, its `app.conf`, its `i18n/` and the workspace
  member. `tools/check-apps.py` fails CI if the kernel or compositor names an app.
- The compositor is rebuilt when an app is added (it is in the same image anyway).
- The menu keeps its height when apps are added, and a long group scrolls.
- `session --desktop <compositor> <client>` from the shell has no manifest: every client but the
  terminal gets the full manifest set (settings-read, keymap). It is a developer path.
