// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who may touch which paths (ADR-0028). The kernel gives `tfs-server` these endpoints:
//!
//! - `tfs`, for every ordinary client (the shell, the terminal, later apps): the whole volume
//!   except the protected directories;
//! - `tfs-settings`, for `settings-server` alone: only the settings directories;
//! - `tfs-secrets`, for `vm-host` alone: only [`SECRETS_ROOT`] (ADR-0048);
//! - `tfs-apps`, for the worker that starts installed apps from the desktop (ADR-0065): it reads
//!   [`INSTALLED_ROOT`], makes and opens the apps' own folders in [`LINUX_APPS_ROOT`], and keeps what the user lets each
//!   do ([`RIGHTS`]) and where in the menu it is ([`GROUP`]),
//!   and which of them are pinned to the dock ([`PINS`]).
//!
//! `tfs-apps` has more senders, each with a badge of its own, for services that get one folder or one number
//! ([`Access::of`]).
//!
//! The powerbox's own sender on `tfs-powerbox` (badge 0, ADR-0037) is an ordinary client that
//! may also use the powerbox's private directory ([`POWERBOX_ROOT`]), where it keeps the grants
//! the user made permanent. Nobody else reaches that directory, and the powerbox never reaches
//! the settings directories.
//!
//! The protocol is stateless and a call carries no sender identity, so the endpoint a request
//! arrived on is what decides. Paths are compared after lexical normalization (`.`, `..` and
//! repeated or trailing `/` removed). TFS never follows a symbolic link (a path through one does
//! not resolve, also with `..` after it), the protocol offers no hard links, and a directory has
//! exactly one parent, so a path that resolves at all names the same object as its normalized
//! form; one that does not resolve fails in TFS anyway.

#[cfg(test)]
use crate::protocol::RENAME;
use crate::protocol::{
    CLEAR, DISKS, ERR_DENIED, LIST, MKDIR, OPEN_HOME, READ, REMOVE, TREE, TREE_FOR_APP,
    TREE_OF_HOME, TREE_TO_READ, WRITE,
};

/// The settings directories. Only `settings-server` reads or writes in them, and only there.
/// `/user/settings` holds the one user's settings until there are user accounts (ADR-0028 puts
/// them in `/users/<user>/settings` then).
pub const SETTINGS_ROOTS: &[&[u8]] = &[b"/system/settings", b"/user/settings"];

/// The powerbox's private directory (ADR-0037 section 4): its permanent grants and the user's
/// per-app permission switches. `/config` is where ADR-0038 puts the system's records; until
/// that volume exists it is a directory of the one volume.
pub const POWERBOX_ROOT: &[u8] = b"/config/powerbox";

/// Passwords of Wi-Fi networks (ADR-0048). In a pool that is not encrypted the files here are
/// (`under_key.rs`), and in RAM nothing is kept.
pub const SECRETS_ROOT: &[u8] = b"/system/secrets";

/// Files whose last name is gone, but which a tree client (`service/trees.rs`) has open or whose
/// content is still being removed. Only the server itself uses this directory, and goes on emptying it
/// when it has mounted the volume.
pub const UNLINKED_ROOT: &[u8] = b"/config/unlinked";

/// The key of the files in [`SECRETS_ROOT`] when the pool is not encrypted (`under_key.rs`). Only the
/// server itself uses this directory.
pub const KEYS_ROOT: &[u8] = b"/config/keys";
pub const SECRETS_KEY: &[u8] = b"/config/keys/secrets";
/// The lowest security version for updates (`lowest.rs`).
pub const LOWEST_SECURITY: &[u8] = b"/config/keys/lowest-security";
/// What the program that looks for updates remembers (`lowest.rs`).
pub const UPDATE_NOTES: &[u8] = b"/config/keys/update-notes";

/// Every protected directory, for checks that only ask "protected or not" (`OPEN`, `CREATE`
/// and `GRANT` below a folder never reach any of them).
pub const PROTECTED_ROOTS: &[&[u8]] = &[
    b"/system/settings",
    b"/user/settings",
    POWERBOX_ROOT,
    SECRETS_ROOT,
    UNLINKED_ROOT,
    KEYS_ROOT,
];

/// Where each app's private data is (ADR-0038 section 5). An ordinary client reaches it by path; a
/// grant on a folder above it does not (`objects.rs`), so an app with the whole home (ADR-0045)
/// never sees another app's data. The app's own grant starts below it.
pub const APPS_ROOT: &[u8] = b"/user/apps";

/// The part of [`APPS_ROOT`] for installed Linux programs, with a folder for each.
pub const LINUX_APPS_ROOT: &[u8] = b"/user/apps/linux";

/// The part of [`APPS_ROOT`] for Windows programs, with a folder for each.
pub const WINDOWS_APPS_ROOT: &[u8] = b"/user/apps/windows";

/// The name in [`LINUX_APPS_ROOT`] of what Linux programs that are not installed write (ADR-0045 section 8), with a folder for
/// each that runs. No app has an id that starts with a dot.
pub const LOOSE: &[u8] = b".files";

/// The name in [`LINUX_APPS_ROOT`] of what says which app a folder in [`DOWNLOADS`] is of (docs/COMPATIBILITY.md).
pub const OWNERS: &[u8] = b".downloads";

/// Where an app that asks for it has a folder with its name.
pub const DOWNLOADS: &[u8] = b"/user/Downloads";

/// The name in [`WINDOWS_APPS_ROOT`] of what is left of the programs that the user removed, with a folder for each.
pub const REMOVED: &[u8] = b".old";

/// The file in an app's folder in [`LINUX_APPS_ROOT`] or [`WINDOWS_APPS_ROOT`] with what the user lets it do (ADR-0065,
/// "What an app may do"). The app itself gets only folders beside it.
pub const RIGHTS: &[u8] = b"rights";

/// The file beside [`RIGHTS`] with the group of the Apps menu that the user has moved the app to. It gives no rights.
pub const GROUP: &[u8] = b"group";

/// The file in [`APPS_ROOT`] with the installed programs that the user has pinned to the dock. It gives no rights.
pub const PINS: &[u8] = b".dock";

/// Installed programs (ADR-0065). Whoever installs has the whole folder as a tree, and only one at a time does.
pub const INSTALLED_ROOT: &[u8] = b"/apps";
/// In it: which apps are to have what draws with the graphics card, a file for each by its id. Of all there only this is the shell's to write.
const DRAW: &[u8] = b"draw";

/// The home of the one user there is until there are accounts (ADR-0038).
pub const HOME_ROOT: &[u8] = b"/user";

/// What the user removed in the file manager (`trash.rs`). As with [`APPS_ROOT`], a grant on a folder
/// above it does not reach it.
pub const TRASH_ROOT: &[u8] = b"/user/.trash";

/// The names right in [`HOME_ROOT`] that an app does not see, also one that may have all of the user's files (`TREE_OF_HOME`):
/// the settings, [`APPS_ROOT`] and [`TRASH_ROOT`].
pub const NOT_FOR_APPS: [&[u8]; 3] = [b"settings", b"apps", b".trash"];

/// What the endpoint a request came through may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// `tfs`: everything outside the settings directories.
    General,
    /// `tfs-settings`: only inside the settings directories, plus creating the directories
    /// above them.
    Settings,
    /// The powerbox's own sender on `tfs-powerbox`: like `General`, plus its private
    /// directory.
    Powerbox,
    /// `tfs-secrets`: only inside [`SECRETS_ROOT`], plus creating the directory above it.
    Secrets,
    /// `tfs-apps`: only what starting an installed app takes ([`check_apps`]).
    Apps,
    /// `tfs-apps` with [`PACKAGES_BADGE`]: the package service, which gets [`INSTALLED_ROOT`] to change.
    Packages,
    /// `tfs-apps` with [`UPDATES_BADGE`]: `updater`, which gets one number (`lowest.rs`) and no file.
    Updates,
    /// `tfs-apps` with [`NOTES_BADGE`]: the program that looks for updates, which keeps its notes (`lowest.rs`) and has no file.
    Notes,
    /// `tfs-apps` with [`DRIVERS_BADGE`]: the service that fetches driver packages, which gets [`DRIVERS_ROOT`] to change.
    Drivers,
}

/// The kernel gives it to `driver-service` alone (`kernel/src/fs.rs`).
pub const DRIVERS_BADGE: u64 = 3;
/// Where that one keeps the packages, and whether the user wants them (`user/driver-service/src/store.rs`). The user may look and change
/// things there: the kernel checks each file before it starts it.
pub const DRIVERS_ROOT: &[u8] = b"/system/drivers";
/// Whether drivers may be fetched (`driver-service/src/store.rs`).
const DRIVERS_CHOICE: &[u8] = b"/system/drivers/fetch";

/// The kernel gives it to `updater` alone (`kernel/src/fs.rs`).
pub const UPDATES_BADGE: u64 = 2;
/// The kernel gives it to `update-check` alone, when that runs with the desktop (`kernel/src/fs.rs`).
pub const NOTES_BADGE: u64 = 4;
/// The kernel gives it to the package service alone (`kernel/src/fs.rs`).
pub const PACKAGES_BADGE: u64 = 1;

impl Access {
    /// What a request that came through an endpoint with `self` may do, by the badge of its sender.
    pub fn of(self, badge: u64) -> Self {
        match (self, badge) {
            (Access::Apps, PACKAGES_BADGE) => Access::Packages,
            (Access::Apps, UPDATES_BADGE) => Access::Updates,
            (Access::Apps, NOTES_BADGE) => Access::Notes,
            (Access::Apps, DRIVERS_BADGE) => Access::Drivers,
            _ => self,
        }
    }
}

/// Where a path lies relative to the protected directories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A settings directory itself or anything under it.
    Inside,
    /// The powerbox's private directory or anything under it.
    Private,
    /// [`SECRETS_ROOT`] or anything under it.
    Secret,
    /// [`UNLINKED_ROOT`], [`KEYS_ROOT`] or anything under them.
    Hidden,
    /// [`ASSETS_ROOT`] or anything under it.
    Shipped,
    /// A directory above a protected directory (`/system`, `/user`, `/config`).
    Above,
    /// Anything else.
    Outside,
}

/// The files that come with Toren (`shipped.rs`): everybody may look, nobody may change.
pub const ASSETS_ROOT: &[u8] = b"/system/assets";
pub const SYSTEM_NAME: &[u8] = b"system";
pub const ASSETS_NAME: &[u8] = b"assets";

/// Where a path lies that may lead to what comes with Toren.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shipped<'a> {
    /// `/system`, which is there also when the volume has none.
    System,
    /// [`ASSETS_ROOT`].
    Assets,
    /// What is after [`ASSETS_ROOT`] and one `/`: a name, if there is such a file.
    File(&'a [u8]),
}

/// Whether `path` is [`ASSETS_ROOT`], in it or right above it.
pub fn shipped(path: &[u8]) -> Option<Shipped<'_>> {
    let (path, len) = parts(path)?;
    match path[..len] {
        [SYSTEM_NAME] => Some(Shipped::System),
        [SYSTEM_NAME, ASSETS_NAME] => Some(Shipped::Assets),
        [SYSTEM_NAME, ASSETS_NAME, name] => Some(Shipped::File(name)),
        // A file has nothing below it, and no file has an empty name.
        [SYSTEM_NAME, ASSETS_NAME, ..] => Some(Shipped::File(b"")),
        _ => None,
    }
}

/// `name` is that of a folder on the way to the shipped files.
pub fn maybe_shipped(name: &[u8]) -> bool {
    name == SYSTEM_NAME || name == ASSETS_NAME
}

/// The most names a checked path may have after normalization. Deeper paths are refused.
const MAX_PARTS: usize = 256;

/// Lexically normalize `path` (absolute) into its parts. `..` at the root stays at the root.
/// `None` for paths with more than [`MAX_PARTS`] parts.
fn parts(path: &[u8]) -> Option<([&[u8]; MAX_PARTS], usize)> {
    let mut out: [&[u8]; MAX_PARTS] = [&[]; MAX_PARTS];
    let mut len: usize = 0;
    for part in path.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => len = len.saturating_sub(1),
            name => {
                *out.get_mut(len)? = name;
                len += 1;
            }
        }
    }
    Some((out, len))
}

fn place(path: &[u8]) -> Option<Place> {
    let (path, len) = parts(path)?;
    let path = &path[..len];
    if path.is_empty() {
        // The root: no request can replace, remove or move it, so it is not guarded.
        return Some(Place::Outside);
    }
    let mut above = false;
    for root in SETTINGS_ROOTS {
        let (root, root_len) = parts(root)?;
        let root = &root[..root_len];
        if path.starts_with(root) {
            return Some(Place::Inside);
        }
        above |= root.starts_with(path);
    }
    for (root, inside) in [
        (POWERBOX_ROOT, Place::Private),
        (SECRETS_ROOT, Place::Secret),
        (UNLINKED_ROOT, Place::Hidden),
        (KEYS_ROOT, Place::Hidden),
        (ASSETS_ROOT, Place::Shipped),
    ] {
        let (root, root_len) = parts(root)?;
        let root = &root[..root_len];
        if path.starts_with(root) {
            return Some(inside);
        }
        above |= root.starts_with(path);
    }
    Some(if above { Place::Above } else { Place::Outside })
}

/// The name in the directory `path` that a client with `access` is not shown: that of [`SECRETS_ROOT`].
pub fn hidden(access: Access, path: &[u8]) -> Option<&'static [u8]> {
    let (path, len) = parts(path)?;
    let (root, root_len) = parts(SECRETS_ROOT)?;
    let (name, above) = root[..root_len].split_last()?;
    (access != Access::Secrets && path[..len] == *above).then_some(*name)
}

/// May a request `op` on `path` come through `tfs-apps`? It reads the installed programs, of which it
/// can hand on a folder that nobody changes, says in [`DRAW`] which of them draw with the graphics card, and hands on the folder of one app in
/// [`LINUX_APPS_ROOT`], which it can make. It keeps the Windows programs in [`WINDOWS_APPS_ROOT`] itself, since
/// nothing installs them for it, and so has that as a whole. It can clear one of those in [`LOOSE`] or [`REMOVED`]. What the
/// user lets an app do is in the file [`RIGHTS`] beside the app's own folders, for the worker to read and to write, and so is [`GROUP`]. It makes the
/// apps' folders in [`DOWNLOADS`] and hands them on. That can be any folder right in there, as only [`OWNERS`] says which are the
/// apps', and it keeps that itself.
fn check_apps(op: u32, path: &[u8]) -> Option<bool> {
    let (path, len) = parts(path)?;
    let path = &path[..len];
    let (installed, installed_len) = parts(INSTALLED_ROOT)?;
    if let Some(inside) = path.strip_prefix(&installed[..installed_len]) {
        return Some(match op {
            LIST | READ | TREE_TO_READ => true,
            // For the package service to know, which has no other folder.
            MKDIR => matches!(inside, [DRAW]),
            WRITE => matches!(inside, [DRAW, app] if !app.starts_with(b".")),
            _ => false,
        });
    }
    let (own, own_len) = parts(LINUX_APPS_ROOT)?;
    let own = &own[..own_len];
    let one_app = path.starts_with(own) && len > own_len;
    let above = own.starts_with(path) && len > 0;
    let (windows_path, windows_len) = parts(WINDOWS_APPS_ROOT)?;
    let in_windows = path.strip_prefix(&windows_path[..windows_len]);
    let windows = in_windows.is_some();
    // None of the other folders there.
    let is_choice = |path: Option<&[&[u8]]>| matches!(path, Some([app, RIGHTS | GROUP]) if !app.starts_with(b"."));
    // Toren's own apps have theirs beside the folders of the installed ones.
    let (apps, apps_len) = parts(APPS_ROOT)?;
    let in_apps = path.strip_prefix(&apps[..apps_len]);
    let folders = [own.last(), windows_path[..windows_len].last()];
    let is_torens = |name: &[u8]| !name.contains(&b'.') && !folders.contains(&Some(&name));
    let torens_choice = matches!(in_apps, Some([app, RIGHTS | GROUP]) if is_torens(app));
    let for_torens = matches!(in_apps, Some([app]) if is_torens(app));
    let owners = one_app && path[own_len] == OWNERS;
    let (downloads, downloads_len) = parts(DOWNLOADS)?;
    let in_downloads = path.strip_prefix(&downloads[..downloads_len]);
    let for_app = matches!(in_downloads, Some([_]));
    Some(match op {
        READ | WRITE => {
            let is_pins = in_apps == Some(&[PINS]);
            is_choice(path.strip_prefix(own)) || is_choice(in_windows) || torens_choice || is_pins
        }
        CLEAR => {
            one_app && matches!(path[own_len..], [LOOSE, _])
                || matches!(in_windows, Some([REMOVED, _]))
        }
        MKDIR => one_app || above || windows || for_torens || for_app || in_downloads == Some(&[]),
        TREE => one_app || windows || for_app,
        TREE_TO_READ => windows || owners || for_app,
        _ => false,
    })
}

/// The payload of [`TREE_FOR_APP`]: the app's own folder, the operation that it is like otherwise, and the path.
pub fn for_app(payload: &[u8]) -> Option<(&[u8], u32, &[u8])> {
    let (len, rest) = payload.split_first()?;
    let (app, rest) = rest.split_at_checked(usize::from(*len))?;
    let (to_read, path) = rest.split_first()?;
    let op = match to_read {
        0 => TREE,
        1 => TREE_TO_READ,
        _ => return None,
    };
    Some((app, op, path))
}

/// Whether `path` is `root` itself.
fn is_root(path: &[u8], root: &[u8]) -> bool {
    match (parts(path), parts(root)) {
        (Some((path, len)), Some((root, root_len))) => path[..len] == root[..root_len],
        _ => false,
    }
}

/// May `TREE`, `TREE_TO_READ` or `TREE_FOR_APP` (`op`) of `path` come through an endpoint with `access`? Whether the
/// folder can be a tree at all is for [`check_tree`].
pub fn check_open_tree(access: Access, op: u32, path: &[u8]) -> Result<(), u32> {
    let is_starter = matches!(access, Access::General | Access::Apps);
    if op == TREE_FOR_APP {
        // Nobody else knows which app it is for.
        let (app, op, path) = for_app(path).filter(|_| is_starter).ok_or(ERR_DENIED)?;
        check_open_tree(access, TREE, app)?;
        return check_open_tree(access, op, path);
    }
    let allowed = match access {
        // They have no path: it is always the home, without what is not for apps.
        _ if matches!(op, TREE_OF_HOME | OPEN_HOME) => is_starter,
        Access::General => true,
        Access::Apps => check_apps(op, path).unwrap_or(false),
        Access::Packages => op == TREE && is_root(path, INSTALLED_ROOT),
        Access::Drivers => op == TREE && is_root(path, DRIVERS_ROOT),
        Access::Settings | Access::Powerbox | Access::Secrets | Access::Updates | Access::Notes => {
            false
        }
    };
    if allowed { Ok(()) } else { Err(ERR_DENIED) }
}

/// May a request `op` on `paths` (one path, two for `RENAME`, none for `DISKS`) come through an
/// endpoint with `access`? `Err(ERR_DENIED)` if not.
pub fn check(access: Access, op: u32, paths: &[&[u8]]) -> Result<(), u32> {
    if access == Access::Apps {
        // Nothing that takes two paths, or none, starts an app.
        return match paths {
            [path] if check_apps(op, path) == Some(true) => Ok(()),
            _ => Err(ERR_DENIED),
        };
    }
    if matches!(access, Access::Updates | Access::Notes) {
        return Err(ERR_DENIED);
    }
    if access == Access::Packages {
        // It is not there before the first app. All else goes through the tree.
        return match paths {
            [path] if op == MKDIR && is_root(path, INSTALLED_ROOT) => Ok(()),
            _ => Err(ERR_DENIED),
        };
    }
    if access == Access::Drivers {
        // The same, and nothing else has to be there on a new disk.
        return match paths {
            [path] if op == MKDIR && (is_root(path, b"/system") || is_root(path, DRIVERS_ROOT)) => {
                Ok(())
            }
            // By path, because the installer has no tree: what the person chose.
            [path] if op == WRITE && is_root(path, DRIVERS_CHOICE) => Ok(()),
            _ => Err(ERR_DENIED),
        };
    }
    let mut allowed = op != CLEAR;
    for path in paths {
        let place = place(path).ok_or(ERR_DENIED)?;
        allowed &= match (access, place) {
            (_, Place::Hidden) => false,
            (Access::General | Access::Powerbox, Place::Shipped) => matches!(op, LIST | READ),
            (_, Place::Shipped) => false,
            // Ordinary clients may look at, create and remove the directories above (TFS
            // removes only empty directories, so never one that holds settings), but not
            // create a file in their place or move them: that would block or move the
            // settings. A file left there by an older version can still be removed.
            (Access::General | Access::Powerbox, Place::Inside) => false,
            (Access::General | Access::Powerbox, Place::Above) => {
                matches!(op, LIST | READ | MKDIR | REMOVE)
            }
            (Access::General | Access::Powerbox, Place::Outside) => true,
            (Access::General | Access::Settings, Place::Private) => false,
            (Access::Powerbox, Place::Private) => true,
            // The settings service sees only its own directories; it may create the ones above.
            (Access::Settings, Place::Inside) => true,
            (Access::Settings, Place::Above) => op == MKDIR,
            (Access::Settings, Place::Outside) => false,
            // A secret is for its one service, and that service has no other business here.
            (Access::Secrets, Place::Secret) => true,
            (Access::Secrets, Place::Above) => op == MKDIR,
            (_, Place::Secret)
            | (
                Access::Secrets
                | Access::Apps
                | Access::Packages
                | Access::Updates
                | Access::Notes
                | Access::Drivers,
                _,
            ) => false,
        };
    }
    // The disk list is not these services' business.
    allowed &= !(matches!(access, Access::Settings | Access::Secrets) && op == DISKS);
    if allowed { Ok(()) } else { Err(ERR_DENIED) }
}

/// May the folder `path` be somebody's whole tree (`TREE`)? Only if no protected directory is in
/// it or above it, or could get there: none of them, nor a directory above them, can be moved.
pub fn check_tree(path: &[u8]) -> Result<(), u32> {
    let (_, len) = parts(path).ok_or(ERR_DENIED)?;
    match place(path) {
        Some(Place::Outside) if len > 0 => Ok(()),
        _ => Err(ERR_DENIED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trees_never_hold_a_protected_directory() {
        for path in [&b"/linux"[..], b"/user/linux", b"/config/other/"] {
            assert_eq!(check_tree(path), Ok(()));
        }
        for path in [
            &b"/"[..],
            b"/linux/..",
            b"/config",
            b"/user/",
            b"/x/../system",
            b"/user/settings",
            b"/user/settings/themes",
            b"/config/powerbox",
            b"/config/unlinked",
            b"/config/unlinked/7",
            b"/config/keys",
            b"/config/keys/secrets",
            b"/system/secrets",
            b"/system/secrets/wifi",
            b"/system/assets",
        ] {
            assert_eq!(check_tree(path), Err(ERR_DENIED), "{path:?}");
        }
        for access in [
            Access::General,
            Access::Settings,
            Access::Powerbox,
            Access::Secrets,
            Access::Apps,
            Access::Packages,
        ] {
            assert!(!ok(access, READ, &[b"/config/unlinked/7"]));
            for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
                for path in [KEYS_ROOT, SECRETS_KEY] {
                    assert!(!ok(access, op, &[path]), "{access:?} op {op}");
                }
            }
        }
    }

    fn ok(access: Access, op: u32, paths: &[&[u8]]) -> bool {
        check(access, op, paths).is_ok()
    }

    #[test]
    fn places_after_normalization() {
        assert_eq!(place(b"/system/settings"), Some(Place::Inside));
        assert_eq!(place(b"/system/settings/"), Some(Place::Inside));
        assert_eq!(place(b"/system/settings/desktop.conf"), Some(Place::Inside));
        assert_eq!(place(b"//system/./settings//a"), Some(Place::Inside));
        assert_eq!(place(b"/docs/../system/settings/a"), Some(Place::Inside));
        assert_eq!(place(b"/../../user/settings"), Some(Place::Inside));
        assert_eq!(
            place(b"/system/settings/../../readme.txt"),
            Some(Place::Outside)
        );
        assert_eq!(place(b"/"), Some(Place::Outside));
        assert_eq!(place(b"/.."), Some(Place::Outside));
        assert_eq!(place(b"/system"), Some(Place::Above));
        assert_eq!(place(b"/user/"), Some(Place::Above));
        assert_eq!(place(b"/system/settings2"), Some(Place::Outside));
        assert_eq!(place(b"/system/other"), Some(Place::Outside));
        assert_eq!(place(b"/systemsettings"), Some(Place::Outside));
        assert_eq!(place(b"/System/settings"), Some(Place::Outside));
    }

    #[test]
    fn ordinary_clients_never_reach_settings() {
        for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
            for path in [
                &b"/system/settings"[..],
                b"/user/settings/a.conf",
                b"/x/../system/settings/a",
            ] {
                assert!(!ok(Access::General, op, &[path]), "op {op} {path:?}");
            }
        }
        // Moving settings out, moving anything in, or moving the directories above.
        assert!(!ok(
            Access::General,
            RENAME,
            &[b"/system/settings/a", b"/a"]
        ));
        assert!(!ok(Access::General, RENAME, &[b"/a", b"/user/settings/a"]));
        assert!(!ok(Access::General, RENAME, &[b"/system", b"/old"]));
        assert!(!ok(Access::General, RENAME, &[b"/empty", b"/system"]));
        // A file in place of a directory above would block the service; removing one is
        // harmless (TFS removes only empty directories).
        assert!(!ok(Access::General, WRITE, &[b"/system"]));
        assert!(ok(Access::General, REMOVE, &[b"/user"]));
        // Everything else stays usable.
        assert!(ok(Access::General, LIST, &[b"/"]));
        assert!(ok(Access::General, LIST, &[b"/system"]));
        assert!(ok(Access::General, MKDIR, &[b"/system"]));
        assert!(ok(Access::General, WRITE, &[b"/system/notes.txt"]));
        assert!(ok(Access::General, READ, &[b"/readme.txt"]));
        assert!(ok(Access::General, RENAME, &[b"/a.tmp", b"/a"]));
        assert!(ok(Access::General, DISKS, &[]));
    }

    #[test]
    fn settings_service_stays_in_its_directories() {
        for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
            assert!(
                ok(Access::Settings, op, &[b"/system/settings/desktop.conf"]),
                "op {op}"
            );
            assert!(!ok(Access::Settings, op, &[b"/readme.txt"]), "op {op}");
            assert!(
                !ok(
                    Access::Settings,
                    op,
                    &[b"/system/settings/../../readme.txt"]
                ),
                "op {op}"
            );
        }
        assert!(ok(Access::Settings, MKDIR, &[b"/system"]));
        assert!(ok(Access::Settings, MKDIR, &[b"/user/settings"]));
        assert!(!ok(Access::Settings, LIST, &[b"/"]));
        assert!(!ok(Access::Settings, LIST, &[b"/system"]));
        assert!(!ok(Access::Settings, REMOVE, &[b"/system"]));
        assert!(!ok(Access::Settings, WRITE, &[b"/user"]));
        assert!(ok(
            Access::Settings,
            RENAME,
            &[b"/user/settings/a.tmp", b"/user/settings/a.conf"]
        ));
        assert!(!ok(Access::Settings, RENAME, &[b"/user/settings/a", b"/a"]));
        assert!(!ok(Access::Settings, RENAME, &[b"/a", b"/user/settings/a"]));
        assert!(!ok(Access::Settings, DISKS, &[]));
    }

    #[test]
    fn only_their_service_reaches_the_secrets() {
        for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
            for path in [
                &b"/system/secrets"[..],
                b"/system/secrets/wifi",
                b"/x/../system//./secrets/wifi",
            ] {
                for access in [Access::General, Access::Settings, Access::Powerbox] {
                    assert!(!ok(access, op, &[path]), "{access:?} op {op} {path:?}");
                }
                assert!(ok(Access::Secrets, op, &[path]), "op {op} {path:?}");
            }
            for path in [
                &b"/a"[..],
                b"/system/secrets2",
                b"/system/settings/a",
                b"/config/powerbox/grants",
                b"/config/unlinked/7",
            ] {
                assert!(!ok(Access::Secrets, op, &[path]), "op {op} {path:?}");
            }
        }
        assert!(!ok(
            Access::General,
            RENAME,
            &[b"/system/secrets/wifi", b"/a"]
        ));
        assert!(!ok(
            Access::General,
            RENAME,
            &[b"/a", b"/system/secrets/wifi"]
        ));
        assert!(!ok(
            Access::Secrets,
            RENAME,
            &[b"/system/secrets/wifi", b"/a"]
        ));
        assert!(ok(
            Access::Secrets,
            RENAME,
            &[b"/system/secrets/wifi.new", b"/system/secrets/wifi"]
        ));
        assert!(ok(Access::Secrets, MKDIR, &[b"/system"]));
        assert!(!ok(Access::Secrets, LIST, &[b"/system"]));
        assert!(!ok(Access::Secrets, DISKS, &[]));
    }

    #[test]
    fn what_no_app_sees_of_the_home() {
        let closed = PROTECTED_ROOTS.iter().chain(&[APPS_ROOT, TRASH_ROOT]);
        let mut count = 0;
        for name in closed.filter_map(|path| path.strip_prefix(b"/user/")) {
            assert!(NOT_FOR_APPS.contains(&name), "{name:?}");
            count += 1;
        }
        assert_eq!(count, NOT_FOR_APPS.len());
    }

    #[test]
    fn the_worker_that_starts_apps_reaches_only_them() {
        const APP: &[u8] = b"/apps/linux/org.kde.kmines/1/metadata";
        const RUNTIME: &[u8] = b"/apps/runtimes/org.kde.Platform/6.10/1/files";
        const DATA: &[u8] = b"/user/apps/linux/org.kde.kmines/data";
        let tree = |op, path: &[u8]| check_open_tree(Access::Apps, op, path).is_ok();
        for path in [&b"/apps"[..], APP, RUNTIME] {
            for op in [LIST, READ] {
                assert!(ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
            for op in [WRITE, MKDIR, REMOVE] {
                assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
            assert!(tree(TREE_TO_READ, path) && !tree(TREE, path), "{path:?}");
        }
        // Which apps are to have what draws with the graphics card, for the package service.
        for (op, path, may) in [
            (MKDIR, &b"/apps/draw"[..], true),
            (WRITE, b"/apps/draw/org.kde.kmines", true),
            (WRITE, b"/apps/draw", false),
            (WRITE, b"/apps/draw/.new", false),
            (WRITE, b"/apps/draw/org.kde.kmines/x", false),
            (WRITE, b"/apps/draw/../linux", false),
            (WRITE, b"/apps/linux/org.kde.kmines", false),
            (MKDIR, b"/apps/draw/org.kde.kmines", false),
            (REMOVE, b"/apps/draw/org.kde.kmines", false),
        ] {
            assert_eq!(ok(Access::Apps, op, &[path]), may, "op {op} {path:?}");
        }
        assert!(!tree(TREE, b"/apps/draw"));
        // For an app it gets the same folders, and only who starts apps can say for which.
        let named = |to_read, path| [&[DATA.len() as u8][..], DATA, &[to_read], path].concat();
        assert!(!tree(TREE_FOR_APP, &[&b"\x05/apps\x01"[..], APP].concat()));
        for (to_read, path, may) in [
            (1, APP, true),
            (0, APP, false),
            (0, DATA, true),
            (2, APP, false),
        ] {
            assert_eq!(tree(TREE_FOR_APP, &named(to_read, path)), may, "{path:?}");
        }
        for access in [
            Access::Packages,
            Access::Settings,
            Access::Powerbox,
            Access::Secrets,
        ] {
            assert!(check_open_tree(access, TREE_FOR_APP, &named(0, b"/apps")).is_err());
        }
        // The apps' own folders: made and handed on, and not looked into.
        for path in [&b"/user"[..], b"/user/apps", b"/user/apps/linux", DATA] {
            assert!(ok(Access::Apps, MKDIR, &[path]), "{path:?}");
            for op in [LIST, READ, WRITE, REMOVE] {
                assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
            assert_eq!(tree(TREE, path), path == DATA, "{path:?}");
            assert!(!tree(TREE_TO_READ, path), "{path:?}");
        }
        // The apps' folders in Downloads: made and handed on, but not Downloads itself, nor what is further in.
        let downloads = &b"/user/Downloads"[..];
        let (browser, inside) = (b"/user/Downloads/Browser", b"/user/Downloads/Browser/a");
        assert!(ok(Access::Apps, MKDIR, &[downloads]) && ok(Access::Apps, MKDIR, &[browser]));
        assert!(!ok(Access::Apps, MKDIR, &[inside]));
        for op in [TREE, TREE_TO_READ] {
            assert!(tree(op, browser) && !tree(op, downloads) && !tree(op, inside));
        }
        // And whose they are.
        let owner = &b"/user/apps/linux/.downloads/Browser/org.example.Browser"[..];
        assert!(ok(Access::Apps, MKDIR, &[owner]) && tree(TREE_TO_READ, owner));
        for path in [downloads, browser, inside, owner] {
            for op in [LIST, READ, WRITE, REMOVE, CLEAR] {
                assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
        }
        // The Windows programs, all of them.
        for path in [
            &b"/user/apps/windows"[..],
            b"/user/apps/windows/npp",
            b"/user/apps/windows/npp/data",
        ] {
            assert!(ok(Access::Apps, MKDIR, &[path]), "{path:?}");
            for op in [LIST, READ, WRITE, REMOVE, CLEAR] {
                assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
            assert!(tree(TREE, path) && tree(TREE_TO_READ, path), "{path:?}");
        }
        assert!(!tree(TREE, b"/user/apps/windows/../toren"));
        // What the user lets an app do, in one file of each.
        for (path, fits) in [
            (&b"/user/apps/linux/org.kde.kmines/rights"[..], true),
            (b"/user/apps/windows/npp/rights", true),
            (b"/user/apps/linux/rights", false),
            (b"/user/apps/linux/org.kde.kmines/data/rights", false),
            (b"/user/apps/linux/org.kde.kmines/rights/x", false),
            (b"/user/apps/linux/.files/rights", false),
            (b"/user/apps/windows/.old/rights", false),
            (b"/user/apps/weather/rights", true),
            (b"/user/apps/weather/data/rights", false),
            (b"/user/apps/weather/other", false),
            (b"/user/apps/.weather/rights", false),
            (b"/user/apps/.dock", true),
            (b"/user/apps/.dock/x", false),
            (b"/user/apps/linux/.dock", false),
            (b"/user/apps/windows/rights", false),
            (b"/user/rights", false),
        ] {
            // So is where the user has it in the menu.
            let group = String::from_utf8_lossy(path).replace("rights", "group");
            for path in [path, group.as_bytes()] {
                for op in [READ, WRITE] {
                    assert_eq!(ok(Access::Apps, op, &[path]), fits, "op {op} {path:?}");
                }
                for op in [REMOVE, LIST] {
                    assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
                }
            }
        }
        // Cleared are only the folders of programs that are not installed or that were removed, and by nobody else.
        let loose = &b"/user/apps/linux/.files/0"[..];
        assert!(ok(Access::Apps, CLEAR, &[loose]) && tree(TREE, loose));
        let removed = &b"/user/apps/windows/.old/npp"[..];
        assert!(ok(Access::Apps, CLEAR, &[removed]));
        for path in [
            &b"/user/apps/linux/.files"[..],
            b"/user/apps/linux/.files/0/home",
            b"/user/apps/linux/.files/..",
            b"/user/apps/windows/.old",
            b"/user/apps/windows/.old/npp/data",
            b"/user/apps/windows/npp/.old/x",
            b"/user/apps/linux/org.kde.kmines/data",
            b"/apps/linux/org.kde.kmines",
            b"/user/letter.txt",
        ] {
            assert!(!ok(Access::Apps, CLEAR, &[path]), "{path:?}");
        }
        for access in [Access::General, Access::Powerbox, Access::Settings] {
            for path in [
                loose,
                removed,
                b"/user/letter.txt",
                b"/user/settings/a.conf",
            ] {
                assert!(!ok(access, CLEAR, &[path]), "{access:?} {path:?}");
            }
        }
        for path in [
            &b"/"[..],
            b"/readme.txt",
            b"/linux/bin/sh",
            b"/apps2",
            b"/apps/../user/letter.txt",
            b"/user/letter.txt",
            b"/user/apps/toren/clock",
            b"/user/apps/linux/../../letter.txt",
            b"/user/settings/a.conf",
            b"/system/secrets/wifi",
            b"/config/powerbox/grants",
        ] {
            for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
                assert!(!ok(Access::Apps, op, &[path]), "op {op} {path:?}");
            }
            assert!(!tree(TREE, path) && !tree(TREE_TO_READ, path), "{path:?}");
        }
        assert!(!ok(Access::Apps, RENAME, &[APP, DATA]));
        assert!(!ok(Access::Apps, DISKS, &[]));
        // The package service: the whole folder, and nothing beside it.
        let packages = Access::Apps.of(PACKAGES_BADGE);
        assert_eq!(
            (packages, Access::Apps.of(0)),
            (Access::Packages, Access::Apps)
        );
        assert_eq!(Access::General.of(PACKAGES_BADGE), Access::General);
        let root = &b"/apps"[..];
        assert!(ok(packages, MKDIR, &[root]) && check_open_tree(packages, TREE, root).is_ok());
        assert!(check_open_tree(packages, TREE_TO_READ, root).is_err());
        for op in [LIST, READ, WRITE, REMOVE] {
            assert!(!ok(packages, op, &[root]), "op {op}");
        }
        for path in [
            &b"/"[..],
            APP,
            RUNTIME,
            DATA,
            b"/user",
            b"/apps2",
            b"/apps/../user",
        ] {
            for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
                assert!(!ok(packages, op, &[path]), "op {op} {path:?}");
            }
            assert!(check_open_tree(packages, TREE, path).is_err(), "{path:?}");
        }
        assert!(!ok(packages, RENAME, &[root, DATA]) && !ok(packages, DISKS, &[]));
        // The service that fetches drivers: the same for its folder, and the way there.
        let drivers = Access::Apps.of(DRIVERS_BADGE);
        assert_eq!(drivers, Access::Drivers);
        assert_eq!(Access::General.of(DRIVERS_BADGE), Access::General);
        let (system, root) = (&b"/system"[..], &b"/system/drivers"[..]);
        assert!(ok(drivers, MKDIR, &[system]) && ok(drivers, MKDIR, &[root]));
        assert!(check_open_tree(drivers, TREE, root).is_ok());
        assert!(check_open_tree(drivers, TREE_TO_READ, root).is_err());
        for path in [
            system,
            b"/",
            APP,
            b"/apps",
            b"/user",
            b"/system/settings",
            b"/system/drivers2",
            b"/system/drivers/../settings",
        ] {
            assert!(check_open_tree(drivers, TREE, path).is_err(), "{path:?}");
            for op in [LIST, READ, WRITE, REMOVE] {
                assert!(!ok(drivers, op, &[path]), "op {op} {path:?}");
            }
            assert!(path == system || !ok(drivers, MKDIR, &[path]), "{path:?}");
        }
        let choice = &b"/system/drivers/fetch"[..];
        assert!(ok(drivers, WRITE, &[choice]) && !ok(Access::Settings, WRITE, &[choice]));
        for op in [LIST, READ, MKDIR, REMOVE] {
            assert!(!ok(drivers, op, &[choice]), "op {op}");
        }
        assert!(!ok(drivers, RENAME, &[root, DATA]) && !ok(drivers, DISKS, &[]));
        // The home goes to an app only through those who start apps.
        for (access, may) in [
            (Access::General, true),
            (Access::Apps, true),
            (packages, false),
            (drivers, false),
            (Access::Settings, false),
            (Access::Powerbox, false),
            (Access::Secrets, false),
        ] {
            for op in [TREE_OF_HOME, OPEN_HOME] {
                assert_eq!(check_open_tree(access, op, b"").is_ok(), may, "{access:?}");
            }
        }
        // The others open trees as before: an ordinary client, and nobody else.
        assert!(check_open_tree(Access::General, TREE, b"/linux").is_ok());
        for access in [Access::Settings, Access::Powerbox, Access::Secrets] {
            assert!(check_open_tree(access, TREE, b"/linux").is_err());
        }
    }

    #[test]
    fn only_the_powerbox_reaches_its_private_directory() {
        for op in [LIST, READ, WRITE, MKDIR, REMOVE] {
            for path in [
                &b"/config/powerbox"[..],
                b"/config/powerbox/grants",
                b"/x/../config/./powerbox/grants",
            ] {
                assert!(!ok(Access::General, op, &[path]), "op {op} {path:?}");
                assert!(!ok(Access::Settings, op, &[path]), "op {op} {path:?}");
                assert!(ok(Access::Powerbox, op, &[path]), "op {op} {path:?}");
            }
            // The powerbox never reaches the settings.
            assert!(!ok(Access::Powerbox, op, &[b"/user/settings/a.conf"]));
        }
        assert_eq!(place(b"/config"), Some(Place::Above));
        assert_eq!(place(b"/config/powerbox2"), Some(Place::Outside));
        assert!(ok(
            Access::Powerbox,
            RENAME,
            &[b"/config/powerbox/grants.new", b"/config/powerbox/grants"]
        ));
        // Nobody else moves anything in, and `/config` stays where it is.
        assert!(!ok(
            Access::General,
            RENAME,
            &[b"/a", b"/config/powerbox/a"]
        ));
        assert!(!ok(Access::General, RENAME, &[b"/config", b"/old"]));
        assert!(!ok(Access::General, WRITE, &[b"/config"]));
        assert!(ok(Access::General, MKDIR, &[b"/config"]));
        assert!(ok(Access::Powerbox, LIST, &[b"/"]));
        assert!(ok(Access::Powerbox, WRITE, &[b"/user/notes.txt"]));
    }

    #[test]
    fn too_many_parts_are_refused() {
        let mut deep = alloc::vec::Vec::new();
        for _ in 0..=MAX_PARTS {
            deep.extend_from_slice(b"/a");
        }
        assert_eq!(place(&deep), None);
        assert!(!ok(Access::General, READ, &[&deep]));
        // `..` keeps the count down.
        let mut back = alloc::vec::Vec::new();
        for _ in 0..=MAX_PARTS {
            back.extend_from_slice(b"/a/..");
        }
        assert_eq!(place(&back), Some(Place::Outside));
    }
}
