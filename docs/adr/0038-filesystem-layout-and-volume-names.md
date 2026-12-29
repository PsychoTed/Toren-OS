# ADR-0038: Default filesystem layout, app install locations and volume names

- **Status:** Decided (John, 2026-12-20), amended 2026-12-23: apps sorted by kind (John; section 4a, whose open questions are not decided)
- **Type:** Architecture
- **Supplements:** [ADR-0013](0013-filenames-per-volume.md), [ADR-0027](0027-app-sandboxing-policy.md), [ADR-0028](0028-settings-storage-and-themes.md), [ADR-0036](0036-app-manifests-and-the-apps-menu.md), [ADR-0037](0037-powerbox-file-open-and-save.md)
- **Date:** 2026-12-20

## Context

Toren OS has decided how files are stored (TFS pools, volumes, snapshots, keys), how apps are
described (ADR-0036) and how apps get files (ADR-0037), but not **where things live by default** or
**what the user calls a disk**. Today the pool has a single volume `home`
(`user/tfs-server/src/service.rs`), settings sit in the `/system/settings` and `/user/settings`
subtrees of it (ADR-0028 status, PR 368), apps exist only as boot modules, and foreign disks are
reached through the one-shot `foreign` shell command. Every new piece (installer, package service,
Files app, USB mass storage, Steam-like libraries) needs a fixed answer, and the answers interact:
a read-only system needs somewhere else for settings, per-app data needs a place the powerbox
never hands out, and removable disks need names that do not collide or lie.

### How others do it (checked 2026-12-20)

| System | Where apps go | Per-user app data | What the user calls a disk | Notes |
|---|---|---|---|---|
| Windows | `C:\Program Files\<vendor>\<app>`; MSIX/Store apps in `WindowsApps` on a drive the user picks | `%APPDATA%` (Roaming), `%LOCALAPPDATA%` | Drive letters `A:`–`Z:`; underneath every volume has a stable `\\?\Volume{GUID}\` name and can also be mounted on an empty NTFS folder \[1] | 26 letters, letters move between machines, apps hard-code `C:\` |
| macOS | `/Applications/<App>.app` bundles | `~/Library/Containers/<bundle id>/` for sandboxed apps | Volume name shown in Finder, mounted at `/Volumes/<name>`; a clash mounts the second one at `/Volumes/<name> 1`; APFS identifies volumes by UUID, not name \[2] | System volume read-only since Catalina, cryptographically sealed (Signed System Volume) since Big Sur; user data on a separate Data volume joined by firmlinks \[3] |
| Linux | `/usr` (vendor, "usually read-only"), `/opt` discouraged \[4]; Flatpak `/var/lib/flatpak` | XDG: `~/.config`, `~/.local/share`, `~/.cache`; Flatpak `~/.var/app/<id>` | Desktops mount removable media at `/run/media/<user>/<label>` (udisks2); fstab uses `UUID=`/`LABEL=` | FHS 3.0 (2015) is effectively unmaintained; the systemd file-hierarchy text became the UAPI Group spec UAPI.9 in August 2025 \[5]\[4] |
| GoboLinux | `/Programs/<Name>/<Version>/` with a `Current` link | Unix-style | Unix-style | Versioned per-program directories: the precedent for `/apps/<id>/<version>` \[6] |
| Fuchsia | Packages, seen by a component only as its own `/pkg` | Storage capabilities `data`, `cache`, `tmp`: each component gets an isolated directory keyed by its identity and never sees a global path \[7] | n/a | Closest to Toren's capability model |
| Redox | `/usr`-like Unix tree | Unix-style | Everything is a scheme; a path not starting with `/scheme/` goes to the `file` scheme \[8] | Paths are a namespace over services, as in Toren |
| Android | Read-only `/system` (A/B partitions); apps under `/data/app`, can be moved to adopted storage | `/data/data/<package>` (private per app) | Portable cards are named by filesystem UUID (`/storage/ABCD-1234/…`) \[9]; adopted cards are encrypted and tied to the device, apps on them return when the card is reinserted \[10] | The model for "library on another disk" |
| Steam | Any number of library folders on any drive; the user picks one per game; games can be moved between libraries \[11] | n/a | n/a | What John asked for |

What carries over: **a read-only, verified system** (macOS SSV, Android, `/usr`); **apps outside the
user's files, versioned** (GoboLinux, MSIX, Android); **per-app private data that the app reaches
without knowing a path** (Fuchsia storage capabilities, Android, macOS containers); **libraries on any
disk** (Steam, Android adoptable storage); **names for humans, UUIDs for the machine** (APFS, Windows
volume GUIDs, Android). What does not: drive letters (26 slots, a property of the machine rather than
the disk, and the reason Windows apps hard-code `C:\`), and `sda`/`nvme0n1` names, which depend on
probe order.

## Decision

### 1. One tree, made of TFS volumes by role

The installer creates one pool on the system disk (INSTALLER.md) with these volumes. Each volume has
its own key, quota, snapshot policy and writer, so the policy follows the role instead of being
enforced by directory permissions:

| Path | Volume | Writable by | Snapshots | Encryption | Holds |
|---|---|---|---|---|---|
| `/system` | `system` | the updater only | one per update (A/B, see 3) | always (TFS rule) | the OS image: services, drivers, compositor, bundled apps' code, fonts, themes, translations |
| `/apps` | one `app-<kind>-<id>` volume per installed app, in any library (see 4) | the package service only | at most one: the previous version | on | `/apps/<kind>/<id>/<version>/`: installed apps' code and read-only assets, where `<kind>` is `toren`, `linux` or `windows` (see 4a) |
| `/config` | `config` | the settings service only | on save (ADR-0028 section 4) | on | `/config/system/*.conf`, `/config/users/<user>/*.conf`, the app registry and persistent grants (ADR-0037) |
| `/system/secrets` | `secrets` ([ADR-0048](0048-remembered-wifi-networks.md)) | the services that own a directory in it | none | with the pool; else the files are (ADR-0048) | passwords of Wi-Fi networks |
| `/home/<user>` | `home-<user>`, one per user | that user's session | default retention (24 h / 7 d / 4 w) | on, the user's own key and lock class | the user's files (`Documents`, `Pictures`, `Music`, `Videos`, `Downloads`, `Desktop`) and per-app data (section 5) |
| `/logs` | `logs` | the log service only | none | on | system and per-app logs, with its own quota so logs can never fill the disk |
| `/temp` | `temp` | sessions, per app | none | on, **fresh key each boot** | temporary files; destroying the key at boot erases it in O(1) (crypto-erasure, TFS.md) |
| `/vol` | none (a view) | n/a | n/a | n/a | every other mounted volume, by label (section 6) |

Nothing else sits at the root. There is no `/etc`, `/var`, `/usr`, `/bin` or `/opt` in the native
tree. The kernel and boot modules stay on the EFI system partition (Limine, ADR-0005); `/system`
holds what is loaded after the pool is unlocked.

**Writers are capabilities, not permission bits.** "Read-only" means only the updater holds a write
endpoint for `system`, only the package service for `apps`, only the settings service for `config`.
`tfs-server` enforces it per endpoint, as it already does for the settings endpoint (PR 368) and the
powerbox (ADR-0037).

**Filename policy (ADR-0013):** `system`, `config`, `logs`, `temp` and the volumes of Toren apps are
case-sensitive, NFC, valid UTF-8 only; home volumes keep the home policy (case-preserving,
case-insensitive, NFC). Volumes of Linux apps are byte-exact and volumes of Windows apps use the home
policy, because that is what those programs expect.

**This changes ADR-0028 section 1 in one respect:** the System and User settings tiers move from the
`system` volume to the `config` volume, because `system` becomes a read-only, verified image. The
tiers, the service and the rule that settings are not in the user's home volume stay as decided.

### 2. Users: one home volume each, multi-user from the start

Toren is single-user today, but the layout is multi-user from the first install, so adding a second
account later is not a migration:

- Every account gets its own volume `home-<user>` mounted at `/home/<user>`, with its own key and
  key slots (its password, the recovery key), so one user's files stay encrypted while another user
  is logged in, and removing an account is deleting one volume.
- A session holds a capability for its own home volume only. Listing `/home` shows the caller's own
  entry; other users' homes are neither listed nor reachable. Sharing between users goes through a
  shared volume (`/home/shared`, created on demand, owned by the System Owner, ADR-0014) or the
  powerbox, never through permission bits on another home.
- Per-user settings are `/config/users/<user>/`; per-user app data is inside each home (section 5).
- `<user>` is the account's short name: 1–32 of `a-z`, `0-9`, `-`, chosen at account creation and
  never changed. The display name ("John") is separate and free text.

`/home` was chosen over `/users` or `/Users` because it is what contributors, Linux programs
(ADR-0017) and `~` expect; the GUI never shows the path anyway, only "Home".

### 3. The system volume is an image, updated A/B

An update writes the new OS into a clone of the `system` volume, verifies it against the signed
manifest (SLH-DSA + ML-DSA, CRYPTO.md) and switches the boot entry to it in one transaction. The
previous image stays as a snapshot and is offered in the boot menu ("previous version"); the one
before that is pruned. A failed first boot falls back automatically. The OS image is the same on
every machine; nothing machine-specific is written into it.

### 4. Apps: `/apps/<kind>/<id>/<version>/`, on any library

- `<kind>` is `toren`, `linux` or `windows` (section 4a). `<id>` is the ADR-0036 id for Toren apps;
  section 4a says what it is for the others. `<version>` is the app's version string (semver, `[0-9a-z.+-]`).
- **Each installed app is its own TFS volume** `app-<kind>-<id>` in a library pool. TFS creates and
  deletes volumes instantly, so uninstalling is deleting one volume, an app can have a quota, and
  an update touches nothing else. (TFS must handle hundreds of volumes per pool; to be measured.)
- **Install** writes the files into a new `app-<kind>-<id>` volume, verifies the package signature and
  adds the app to the registry (in `/config`) in one transaction.
- **Update** first takes a snapshot of the app's volume, then writes the new version into the live
  volume (patching changed files in place) and switches the registry in one transaction. A running
  app keeps the old version until it restarts. `/apps/<kind>/<id>/<new version>/` is the live
  volume; `/apps/<kind>/<id>/<old version>/` is the snapshot, read-only like all app code, so "Undo update" just
  starts it again from there.
- **At most one previous version** (John, 2026-12-20). Because TFS is copy-on-write, the snapshot
  costs only the blocks the update changed: a 2 GB patch to a 200 GB game keeps about 2 GB extra,
  not 200 GB. Big full rewrites are bounded too:
  - The previous version is dropped on the next update, and **first of everything when the pool
    runs low on space**, before automatic snapshots of homes.
  - Setting `apps.keep_previous`: `always`, `up-to` (default, with `apps.keep_previous_max_gib`,
    default 10 GiB: if the update changes more than that, the old version is not kept and the
    update dialog says so) or `never`, with a per-app override on the app's page in Settings.
  - Settings > Storage shows how much space previous versions take, with "Remove all".
- There are no symlinks: the registry is the pointer to the current version.
- **Bundled apps** (calculator, terminal, Files) live in `/system/apps/<id>/` and are updated with
  the OS; the same id installed from a package takes precedence only if the owner allows it. They are
  of the kind `toren`, so only a Toren package can take their place, never a Linux or Windows app with
  the same name. They are not repeated under `/apps/toren`, because no path exists twice.
- **Libraries.** Any TFS pool can hold app volumes; such a pool is a *library*. The installer
  (package service UI) asks where to install when more than one library is attached, defaulting to
  the system disk, and offers "Move to…" later, like Steam. `/apps` is a merged read-only view of
  all attached libraries; the registry records which library holds which app by the pool's UUID.
- **A missing library** (USB disk unplugged) does not uninstall anything: its apps show greyed out
  as "On *Games*, not connected" and start again when it returns (Android adoptable storage
  behaves the same). Their per-user data is on the home volume and is not affected.
- **A library on a removable disk is encrypted with its own pool key**, wrapped for this machine's
  key slots; on another Toren machine it is offered as "Encrypted Toren disk, unlock to use".

### 4a. Three kinds of apps under one root (John, 2026-12-23)

```
/apps/toren/<id>/<version>/      apps made for Toren
/apps/linux/<id>/<version>/      Linux programs
/apps/windows/<id>/<version>/    Windows programs, run by Wine
```

**Why the kinds are apart.** They differ in more than name: Linux apps share large runtimes, each Windows
app needs a Wine environment of its own, and neither is written for Toren's capabilities. One root still
gives one place to look, measure and back up.

- **The kind is what the program is built for,** not where it came from. The set is closed; a new kind
  needs a new ADR.
- **The Apps menu mixes all kinds as equals,** in the same categories and one alphabet. Linux and Windows
  apps carry a small mark. The compositor draws it from the registry, so an app can neither remove nor
  fake it.
- **The file tree shows the kinds in a fixed order:** Toren, Linux, Windows, not by alphabet.

**Names.** An app is identified by `<kind>/<id>` everywhere: registry, grants, settings, data folder,
volume. The same id in two kinds is two apps that share nothing. Volume names always contain the kind,
which has no `-`, so they cannot be confused either.

| Kind | `<id>` |
|---|---|
| `toren` | the ADR-0036 id: 1–24 of `a-z`, `0-9`, `-` |
| `linux` | the Flatpak application ID unchanged, such as `org.gimp.GIMP` \[12] (Flathub is the recommended source, [APPS.md](../APPS.md)) |
| `windows` | made by the package service from the program's name when it is installed, by the rules for `toren`; a clash gets `-2`. Windows programs have no id that can be trusted to be unique |

The package service refuses an id that does not fit in a TFS volume name (255 bytes with the prefix), and
two ids of one kind that differ only in case, because their data folders would clash in the home volume.

**Data is sorted the same way**, in each user's home (section 5).

**A Windows app is split in two.** Wine normally keeps the program, its registry and the user's files
together in one folder, the prefix, and Proton makes one prefix per game \[13]. In Toren the installed
program files are the app volume, shared by all users and read-only. The rest of the prefix is per user
and lies with the user's data. The app sees both as one `C:`. Where the program files are read-only, an
app that writes beside its own `.exe` needs its changes sent to the user's part; see the open questions.

*State (2026-12-27):* the split is not built. A program from Files is installed by its own installer, for one user, and lies whole in
`/user/apps/windows/<id>/`: what it came as in `about`, its home with the `C:` in `data/`, and `cache/`. The rules for `<id>` are
those above. What programs share is only Wine's own files, read-only.

#### Open questions (proposals, not decided)

1. **Where shared runtimes and Wine live.** They are neither apps nor part of the signed system image.
   Proposal: `/apps/runtimes/<id>/<branch>/`, one volume `runtime-<id>-<branch>` each, written only by the
   package service, never shown in the Apps menu. Several branches can be installed at once, since apps
   need different ones; one that no app uses is removed. The registry records which runtime an app uses.
   One Wine then serves all Windows apps, and only the prefix is per app.
2. **Linux data in a case-insensitive home.** A Linux app may keep `Cache` and `cache` side by side, but
   ADR-0013 sets the filename policy per volume. Proposal: let TFS set the policy on an empty directory, so
   that `/home/<user>/apps/linux/` is byte-exact. The alternative, one more volume per user, would reopen
   the choice in "Alternatives considered". This must be settled before Linux apps store data there.
3. **Windows installers.** A `setup.exe` writes program files, registry and user files in one go, and
   `/apps` is written only by the package service. Proposal: the installer runs in a box against an empty
   prefix, and the package service then sorts the result: program files to the app volume, the rest as
   the template for each user's part. Programs that update themselves need the same treatment.
4. **Apps that install apps.** Steam is one app here, so its games would land in its data folder: in the
   home volume, with hourly snapshots, and not under `/apps/windows`. Proposal: a game library gets a
   volume of its own, on any library disk, without automatic snapshots. How Steam's games then appear in
   the Apps menu is left for the Steam work.
5. **Seeing app data in Files.** Since [ADR-0045](0045-the-file-managers-access-to-the-home-folder.md),
   Files cannot open the `apps/` folder at all. A tidy tree helps only a user who can see it. Proposal: a
   trusted view in Settings > Storage first, and a separate choice by the user for Files.

### 5. Per-app data lives with the user, and apps never see a path

Each app gets, per user, a folder in the home, sorted by kind like the apps themselves (John, 2026-12-23):

| Path | Holds | Snapshots and backup |
|---|---|---|
| `/home/<user>/apps/<kind>/<id>/data/` | what the app must not lose | yes, with the user's files |
| `/home/<user>/apps/<kind>/<id>/cache/` | what the app can make again; may be cleared when space is low | no |
| `/temp/<user>/<kind>/<id>/` | temporary files, gone at the next boot | no |

Like Fuchsia storage capabilities, the app receives these as capabilities at launch (ADR-0027
requirement 3) and does not know or need the paths. Linux and Windows apps expect certain paths, so their
personality shows them the same folders under the names they know:

| The app sees | It is |
|---|---|
| Linux: its home folder, with `.config`, `.local/share`, `.local/state` | `linux/<id>/data/` |
| Linux: `~/.cache` | `linux/<id>/cache/` |
| Linux: `/tmp` | `/temp/<user>/linux/<id>/` |
| Windows: `C:\Users\<user>`, with `AppData\Local`, `AppData\LocalLow`, `AppData\Roaming` \[14] and its own `Documents` and `Saved Games` | `windows/<id>/data/profile/` |
| Windows: the registry, `C:\ProgramData` and the user's changes to program files | `windows/<id>/data/machine/` |
| Windows: `AppData\Local\Temp` | `/temp/<user>/windows/<id>/` |

So all of one Windows app's AppData is in one place, and no app sees another's. `Documents` in the table is
the app's private folder, not the user's: the user's own files still come only through the powerbox.
**Windows has no common cache folder:** programs mix caches with settings in `AppData\Local`, so all of it
counts as data and is snapshotted. `cache/` stays empty for Windows apps unless a rule for a known app
moves something there.

Keeping app data in the home volume means it shares the user's key, lock class (a locked user means
locked app data), quota, snapshots and backup, and "your data is yours": the user can see and copy
it in Files (hidden by default, "Show app data"). Because of that:

- **The powerbox never grants `/home/<user>` itself, `/home/<user>/apps` or anything below it**, which
  covers all three kinds
  (ADR-0037 picker shows them read-only and greyed out). A folder grant of `Documents` can therefore
  never reach another app's data.
- **Uninstall asks** "Also remove *App*'s data?" (default: keep) instead of silently keeping or
  deleting it; kept data is listed in Settings > Storage with its size.

### 6. Volume names: labels for humans, UUIDs underneath, no letters

- **Every volume the user sees has a label**, chosen by the user and shown everywhere in the GUI
  (Files sidebar, powerbox, installer, notifications): "System", "Games", "USB stick". The installer
  names the system disk "System" (translated; the stored label is the translation chosen at
  install). A new disk without a label is named from what is known: "*Kingston* USB stick (32 GB)".
- **Underneath, a stable UUID.** For TFS, the pool UUID; for GPT partitions, the partition GUID;
  for FAT/exFAT/NTFS, the filesystem's serial number plus the partition GUID or MBR position.
  Every record (registry, grants, settings, library list) uses the UUID, never the label or a path.
- **What a label is attached to.** For a TFS pool: the pool, not its internal volumes. A non-system
  pool holds a `files` volume (what the user browses) and optionally app volumes (a library),
  shown as one disk in the GUI. For foreign filesystems: the filesystem.
- **Shell paths:** `/vol/<label>/…` for every mounted volume outside the default tree. The
  system disk is the root itself: it carries the label "System" in the GUI (Settings > Storage, the
  disk tool) but has no `/vol` entry, so no path exists twice. `/vol/.uuid/<uuid>/` always works,
  for scripts that must survive a rename. Labels cannot start with `.`, so the two never clash.
- **Collisions:** two disks may carry the same label, but two paths may not. Example: the user
  has an internal disk "Games" and plugs in a friend's USB disk that is also called "Games". The
  first stays `/vol/Games` and "Games" in the GUI; the second is shown and mounted as "Games 2"
  (`/vol/Games 2`), a third as "Games 3". Nothing is renamed on the disks themselves, and the
  numbering lasts only while both are connected. (macOS uses `<label> 1` \[2]; "2" reads more
  naturally, since there are then two.) Comparison uses the home-volume
  rule (case-insensitive, NFC), so "games" and "Games" collide too. The system disk always keeps its
  own name; a stick that arrives named "System" becomes "System 2".
- **Labels are untrusted input.** A USB stick picks its own label. Before display or use as a path:
  NFC, strip controls, bidi overrides and the invisible characters already filtered for window
  titles (GUI-057), at most 64 bytes, no `/`. Removable disks always carry a removable badge next to
  the label in trusted UI, so a stick cannot pass as the system disk.
- **Renames** change the GUI name and the `/vol` path at once. Nothing breaks, because apps hold
  object capabilities (ADR-0037), not paths, and records use UUIDs. A TFS label is stored in the
  pool's encrypted metadata. A foreign filesystem's own label is shown as found (FAT: 11 characters,
  NTFS: 32); a longer or different name is stored as a Toren alias in `/config`, keyed by UUID, so
  renaming never writes into a foreign filesystem (we have no FAT/NTFS writer yet, FOREIGN_FS.md).
- **Locked disks:** an encrypted pool's label is encrypted too, so before unlock it shows as
  "Encrypted Toren disk (500 GB)". Remembered pools show their last known label from `/config`.
- **Drive letters do not exist natively.** The Windows personality (Wine/Proton, ADR-0017) maps
  letters inside its own prefix, as Wine already does; `C:` there is the app's own prefix (section 4a),
  not the system disk. Optional user-set letter aliases in the native shell are left for later and are not planned.

### 7. Foreign filesystems

FAT32, exFAT and NTFS volumes (and ext4) appear under `/vol/<label>` read-only, served by the
separate `fsread-server` (FOREIGN_FS.md), never by `tfs-server`. Write support for FAT32/exFAT, when
it comes, is a separate capability per volume. Unknown or unreadable partitions are listed in the
disk tool with the reason and never mounted. Real hardware is never auto-formatted (STORAGE_DRIVERS.md).
Removable media mount when inserted and must be ejected from the GUI or `eject <label>`; a removal
without eject is reported, and TFS's CoW transactions keep the pool consistent.

### 8. How this fits the pieces already decided

- **ADR-0036 manifests** stay build-time for bundled apps (`/system/apps`). Installed apps add a
  runtime registry in `/config` (the step ADR-0036 section 2 deferred); the manifest format is the
  same file, shipped inside `/apps/toren/<id>/<version>/app.conf` and checked by the package service. For Linux and
  Windows apps the package service writes the registry entry itself.
- **ADR-0037 powerbox** grants by object id, so labels, renames and library moves never invalidate a
  grant; it gains the "never grant home root or app data" rule above.
- **TFS:** per-volume keys give per-user and per-role isolation; quotas cap `logs`, `temp` and
  libraries; snapshot policy is per role; crypto-erasure clears `/temp` at boot.

### 9. Migration from today

1. `tfs-server`: replace the fixed volume name `home` with the role table; current pools mount their
   `home` volume as `/home/<user>` and the `/system/settings`, `/user/settings` subtrees move once to
   `/config` (as ADR-0028 already planned for "the release that adds volumes for apps").
2. Installer: create the volumes of section 1 and ask for the label (default "System").
3. `/vol` view and labels in the shell (`vol`, `eject`), then in Files and the powerbox.
4. Package service with libraries, when apps are installable from outside the image.

*Done before step 1 (GUI-115, 2026-12-20):* each app's data folder exists today as
`/user/apps/<id>/data` in the one home volume, given to the app as a capability by the powerbox
(GUI protocol op 44 `AppData`, `toren_app::data`); the file dialog hides and refuses `/user/apps`,
and no longer grants the home root or `/`. Step 1 moves it to `/home/<user>/apps/toren/<id>/data` without
an app noticing. `cache` and `/temp/<user>/toren/<id>` are not done yet.

*Amended by [ADR-0045](0045-the-file-managers-access-to-the-home-folder.md) (2026-12-22):* the rule in
section 5 that the powerbox never grants the home itself has one exception, the bundled Files app.
tfs-server keeps app data and settings out of that grant, so Files has no "Show app data" for now.
The trash can is `/user/.trash`, closed in the same way (ADR-0045 section 9).

## Alternatives considered

- **Drive letters (Windows).** Rejected: 26 slots, letters belong to the machine not the disk,
  and they teach apps to hard-code paths. Kept only inside the Windows personality.
- **Device names `sda`/`nvme0n1` (Linux).** Rejected for users: they depend on probe order and say
  nothing about content. Kept internally for driver logs.
- **FHS tree natively (`/usr`, `/etc`, `/var`).** Rejected: it mixes roles that Toren separates by
  volume and capability. The Linux personality builds an FHS view per process (ADR-0017).
- **One `apps` volume per library with version directories.** Rejected: keeping an old version
  would mean a full copy (TFS has no per-file clone), or a volume snapshot that pins every other
  app's old blocks too.
- **Apps in the user's home (`~/.local`, Flatpak `--user`).** Rejected: code the user can write is
  code any granted app can tamper with, and each user would install their own copy.
- **Three roots (`/applications`, `/winapps`, `/linapps`).** John's first sketch. One root with three
  folders keeps the same division and leaves the root of the tree short. John chose it (2026-12-23).
- **App data under `/apps`.** Rejected: only the package service may write there, and the data would lose
  the user's key, quota, snapshots and backup.
- **Per-user app data in a separate volume.** Stronger separation from documents, but a second key,
  quota and snapshot set per user for little gain once the powerbox refuses the app-data subtree.
  Rejected by John (2026-12-20).
- **Labels as the only identity (no UUID).** Rejected: two sticks named "USB" would break grants.
- **Starting collisions at `<label> 1` like macOS.** Possible; `2` reads more naturally.

## Consequences and accepted drawbacks

- More volumes per pool: six fixed ones, one per user and one per installed app, instead of one. TFS creates volumes instantly and quotas overbook,
  so the cost is metadata, not reserved space.
- The settings move to `/config` is a second one-time migration for early installs.
- A library on a removable disk is useless on a non-Toren machine and on a Toren machine without the
  key, like Android adopted storage. Files meant for exchange belong on a FAT/exFAT stick.
- Encrypted labels mean a locked disk cannot say what it is; we accept that over leaking names.

## Decisions taken with this ADR (John, 2026-12-20)

1. `/home`, designed for several users from the start (section 2).
2. Per-app data in the user's home volume (section 5).
3. Collision suffix " 2", " 3" (section 6).
4. No public (pre-unlock) label for removable TFS disks for now.
5. At most one previous app version, kept as a copy-on-write snapshot, pruned first when space is
   low, with a size threshold and per-app opt-out (section 4).
6. Settings move to `/config` (changes ADR-0028 section 1, see section 1).

Added 2026-12-23:

7. Installed apps are sorted by kind under one root: `/apps/toren`, `/apps/linux`, `/apps/windows`
   (section 4a). The Apps menu mixes them as equals, with a small mark on Linux and Windows apps.
8. Per-user app data stays in the user's home, sorted by the same kinds (section 5).

## Sources

1. Microsoft, "Naming a Volume", https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-volume
2. Howard Oakley, "Volume names, mount points and normalisation" (2023), https://eclecticlight.co/2023/05/16/volume-names-mount-points-and-normalisation/
3. Howard Oakley, "How macOS depends on firmlinks" (2023), https://eclecticlight.co/2023/07/22/how-macos-depends-on-firmlinks/ ; Apple, Signed system volume security, https://support.apple.com/en-eg/guide/security/secd698747c9/web
4. UAPI Group, "UAPI.9 Linux File System Hierarchy", https://uapi-group.org/specifications/specs/linux_file_system_hierarchy/
5. LWN, "The future of the FHS" (2025-08-15), https://lwn.net/Articles/1032947
6. GoboLinux, "The Unix tree rethought", https://gobolinux.org/k5.html
7. Fuchsia, "Storage capabilities", https://fuchsia.dev/docs/concepts/components/v2/capabilities/storage
8. Redox OS book, "Scheme-rooted Paths", https://doc.redox-os.org/book/ch05-01-scheme-rooted-paths.html
9. Android Open Source Project, "Device configuration" (storage), https://source.android.com/docs/core/storage/config
10. Android Open Source Project, "Adoptable storage", https://source.android.com/docs/core/storage/adoptable
11. PCWorld, "Moving Steam games to a different folder or hard drive is finally easy", https://www.pcworld.com/article/411784/moving-steam-games-to-a-different-folder-or-hard-drive-is-finally-easy.html
12. Flatpak, "Requirements & Conventions", https://docs.flatpak.org/en/latest/conventions.html
13. Valve, "Proton FAQ", https://github.com/ValveSoftware/Proton/wiki/Proton-FAQ
14. Microsoft, "KNOWNFOLDERID", https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid
