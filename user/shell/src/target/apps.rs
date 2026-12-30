// SPDX-License-Identifier: MIT OR Apache-2.0
//! `apps`: Linux programs from Flathub (ADR-0065). A program of its own (`user/packages`) does it: what comes is a
//! stranger's, and that program has the internet and the folder `/apps`, and nothing else of the user's.
//!
//! `apps run` starts one as `linux` does with a program, but with its own files and those of its runtime to read, and with a
//! folder of its own for its data instead of the one that the programs of `linux` share.

use super::launch::program_and_args;
use super::linux::{
    Arguments, Desktop, Failed, Folder, Home, Keyboard, Program, Programs, ask, make_folder,
    needs_libraries, open_folder, open_tree, protocol, reach, read_given, starter,
};
use super::{NORMAL, RED, Shell, app_rights};
use crate::downloads;
use crate::text::Msg;
use core::fmt::Write;
use libtoren::wire::MAX_MESSAGE;
use libtoren::{Error, ExitStatus, KILL_ON_CLOSE, OwnedHandle, SpawnGrant, launch};
use libtoren::{Handle, process_label, process_spawn};
use linux_image::input::FILE;
use linux_image::places::{APP, DOWNLOADS, HOME, LOG, PROTON as PROTON_PROGRAM, RUNTIME, USER};
use manifest::{Manifest, Search, file_arguments};
use toren_gui_proto::installed::{Ending, Name, PROTON, WINE, rights};
use toren_net::{protocol as np, why};

#[path = "../../../packages-exit.rs"]
#[allow(dead_code)] // Ctrl+C ends the program: it never says that it was stopped.
mod exit;
#[path = "../../../toren-flatpak/src/manifest.rs"]
#[allow(dead_code)] // what the package service reads
mod manifest;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PROGRAM: &str = "packages";
pub(super) const FOLDER: &str = "/apps";
const RUNTIMES: &str = "/apps/runtimes";
/// What programs that are not installed write (`CLEAR` of the file service).
const LOOSE: &str = "/user/apps/linux/.files";
/// The longest program that is read into memory. An installed one is not.
const LONGEST: u64 = 256 * 1024 * 1024;
/// The user's side of the apps: what they keep (ADR-0038).
const DATA: &str = "/user/apps";
/// The user's Downloads, and which app has which folder there: a folder with the same name, and in it one named by the app's id.
const USERS_DOWNLOADS: &str = "/user/Downloads";
const OWNERS: &str = "/user/apps/linux/.downloads";
pub(super) const KIND: &str = "linux";
/// The internet, not the home network, where the server of the test is.
pub(super) const NET: u64 = if cfg!(feature = "test-repository") {
    np::rights::CONNECT | np::rights::LOCAL
} else {
    np::rights::CONNECT
};

/// What the shell needs of what an app says about itself.
struct About {
    /// Its program, below `/app`.
    command: Arguments,
    /// The folder with the versions of its runtime.
    runtime: Arguments,
    /// The [`rights`] that it asks for.
    asks: u8,
    wants_downloads: bool,
    /// It only wants to read the user's files ([`rights::FILES`]).
    reads: bool,
    /// It draws with the graphics card.
    draws: bool,
}

/// Whether it can be one name in a path.
fn is_name(name: &str) -> bool {
    let fits = |b: u8| b.is_ascii_alphanumeric() || b"._-+".contains(&b);
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(fits)
}

pub(super) fn text(what: core::fmt::Arguments<'_>) -> Result<Arguments, Failed> {
    let mut text = Arguments::EMPTY;
    match text.write_fmt(what) {
        Ok(()) => Ok(text),
        Err(_) => Err(Failed::File(protocol::ERR_INVALID_NAME)),
    }
}

/// The version in `folder`. There are two only while a newer one is being installed, and both are whole.
fn installed(tfs: Handle, folder: Arguments) -> Result<Arguments, Failed> {
    choose(tfs, folder.as_str(), |names| names.next())
}

/// The path of what `which` takes from the names in `folder`, of which it gets those that fit in one message, in their order.
#[inline(never)]
fn choose(
    tfs: Handle,
    folder: &str,
    which: impl for<'a> FnOnce(&mut dyn Iterator<Item = &'a str>) -> Option<&'a str>,
) -> Result<Arguments, Failed> {
    /// Before each name: its kind, how long it is, and the size of the file.
    const HEAD: usize = 10;
    let mut buf = [0; MAX_MESSAGE];
    let (reply, _) = ask(tfs, &mut buf, protocol::LIST, [&[0; 4], folder.as_bytes()])?;
    let mut rest = reply.get(4..).unwrap_or_default();
    let mut names = core::iter::from_fn(|| {
        let len = usize::from(*rest.get(1)?);
        let (name, more) = rest.get(HEAD..)?.split_at_checked(len)?;
        rest = more;
        core::str::from_utf8(name).ok()
    });
    let name = which(&mut names).ok_or(Failed::File(protocol::ERR_NOT_FOUND))?;
    text(format_args!("{folder}/{name}"))
}

/// The newest runtime there is, for a program that says nothing about what it needs: freedesktop.org's if it is there,
/// which most others contain.
fn any_runtime(tfs: Handle) -> Result<Arguments, Failed> {
    let base = choose(tfs, RUNTIMES, |names| {
        let runtimes = names.filter(|name| name.ends_with(".Platform"));
        runtimes.max_by_key(|name| *name == "org.freedesktop.Platform")
    })?;
    let branch = choose(tfs, base.as_str(), |names| names.last())?;
    installed(tfs, branch)
}

/// What the app in the folder `app` says about itself, from the start of the file, where the most important things are.
#[inline(never)]
fn about(tfs: Handle, app: &str) -> Result<About, Failed> {
    let path = text(format_args!("{app}/metadata"))?;
    let path = [&[0; 8], path.as_str().as_bytes()];
    let mut buf = [0; MAX_MESSAGE];
    let (reply, _) = ask(tfs, &mut buf, protocol::READ, path)?;
    let about = reply.get(8..).unwrap_or_default();
    let about = about.utf8_chunks().next().map_or("", |c| c.valid());
    let about = Manifest::new(about);
    let wrong = || Failed::File(protocol::ERR_MALFORMED);
    // It was made as a part of another app, so it says less.
    let is_proton = app.rsplit('/').nth(1) == Some(PROTON);
    let (command, runtime) = match is_proton {
        true => ("wine", about.get("ExtensionOf", "runtime")),
        false => (about.command().ok_or_else(wrong)?, about.runtime()),
    };
    let command = command.strip_prefix("/app/bin/").unwrap_or(command);
    let mut runtime = runtime.ok_or_else(wrong)?.split('/');
    let (Some(base), Some(_), Some(branch)) = (runtime.next(), runtime.next(), runtime.next())
    else {
        return Err(wrong());
    };
    if ![command, base, branch].into_iter().all(is_name) {
        return Err(wrong());
    }
    // Wine says so, and the programs are the same.
    let network = is_proton
        || about
            .list("Context", "shared")
            .any(|what| what == "network");
    // Programs for Windows say nothing about what they want.
    let is_wine = is_proton || app.rsplit('/').nth(1) == Some(WINE);
    let files = match is_wine {
        true => Some(false),
        false => downloads::wants_all(about.list("Context", "filesystems")),
    };
    let sound = about
        .list("Context", "sockets")
        .any(|what| what == "pulseaudio");
    let network = if network {
        rights::INTERNET | rights::HOME
    } else {
        0
    };
    Ok(About {
        command: match is_proton {
            true => text(format_args!(
                "{}",
                PROTON_PROGRAM.trim_start_matches("/app/")
            ))?,
            false => text(format_args!("bin/{command}"))?,
        },
        runtime: text(format_args!("{RUNTIMES}/{base}/{branch}"))?,
        asks: network
            | if sound { rights::SOUND } else { 0 }
            | if files.is_some() { rights::FILES } else { 0 },
        reads: files == Some(true),
        wants_downloads: downloads::wants(about.list("Context", "filesystems")),
        // Others may ask for it, but only Proton comes with a driver for the card (`toren-packages/src/tool.rs`).
        draws: is_proton,
    })
}

/// The [`rights`] that the app at `app` asks for.
#[inline(never)]
pub(super) fn asks(tfs: Handle, app: &str) -> Result<u8, Failed> {
    about(tfs, app).map(|about| about.asks)
}

/// The program of the app at `app`, and how long it is. This and those below are functions of their own because the shell's
/// stack has only 16 KiB: what one of them needs is not there any more when the next one asks the file service, or when the
/// program starts.
#[inline(never)]
fn program_file(tfs: Handle, app: &str, command: &str) -> Result<(OwnedHandle, u64), Failed> {
    let file = text(format_args!("{app}/files/{command}"))?;
    starter(tfs, file.as_str())
}

/// An installed app to start.
pub(super) struct App<'a> {
    /// Where it is.
    pub place: &'a str,
    /// The folder for its data and its cache.
    pub own: &'a str,
    /// What [`Shell::downloads`] found.
    pub downloads: Option<Folder>,
    pub args: &'a str,
    /// The worker can bring files to it with this key while it runs ([`bring`]).
    pub picks: Option<&'a PickKey>,
    /// A file of the user's for it to open, with `picks`, and the app's id.
    pub document: Option<(Handle, &'a str)>,
}

/// As in the file service's `TREE_PICKS`.
pub(super) type PickKey = [u8; 16];

#[inline(never)]
fn take_picks(tree: Handle, key: &PickKey) -> Result<(), Failed> {
    let mut buf = [0; MAX_MESSAGE];
    ask(tree, &mut buf, protocol::TREE_PICKS, [key, &[]]).map(drop)
}

/// Where an app finds a file that was brought to it.
pub(super) struct Brought {
    /// Of the folder in `/picked`.
    pub number: u32,
    pub path: Arguments,
    /// Which ending its name has.
    pub ending: Option<Ending>,
}

/// Bring a file that the user chose to the app that has this key.
#[inline(never)]
pub(super) fn bring(file: Handle, key: &PickKey) -> Result<Brought, Failed> {
    let mut buf = [0; MAX_MESSAGE];
    let (reply, _) = ask(file, &mut buf, protocol::PICKED_FILE, [key, &[]])?;
    let (number, name) = reply.split_first_chunk().ok_or(Error::InvalidArgument)?;
    let name = core::str::from_utf8(name).map_err(|_| Failed::File(protocol::ERR_INVALID_NAME))?;
    let number = u32::from_le_bytes(*number);
    Ok(Brought {
        number,
        path: text(format_args!("/picked/{number}/{name}"))?,
        ending: Ending::of(name),
    })
}

/// Where the app `id` has its own folder.
pub(super) fn own_folder(id: &str) -> Result<Arguments, Failed> {
    text(format_args!("{DATA}/{KIND}/{id}"))
}

/// What an app sees: its own folders, which are made if they are missing, the app and its runtime.
#[inline(never)]
fn folders(tfs: Handle, own: &str, app: &str, runtime: &str) -> Result<[Folder; 4], Failed> {
    make_folders(tfs, format_args!("{own}"))?;
    let folder = |name, path: core::fmt::Arguments<'_>, to_read| folder(tfs, name, path, to_read);
    Ok([
        // What the app can make again, and what is made for it at every start.
        folder("", format_args!("{own}/cache"), false)?,
        folder(HOME, format_args!("{own}/data"), false)?,
        folder(APP, format_args!("{app}/files"), true)?,
        folder(RUNTIME, format_args!("{runtime}/files"), true)?,
    ])
}

/// The app's own folder in the user's Downloads, by its name and with the same one at every start. Two apps with one name never share
/// it: [`OWNERS`] says whose it is, also when the user has thrown the folder away.
/// `keyboard`: its programs hear there what the folder is called.
#[inline(never)]
fn downloads(tfs: Handle, id: &str, name: &str, keyboard: &Keyboard) -> Result<Folder, Failed> {
    /// Then something is wrong.
    const ATTEMPTS: u32 = 100;
    make_folders(tfs, format_args!("{OWNERS}"))?;
    make_folder(tfs, USERS_DOWNLOADS)?;
    for attempt in 1..=ATTEMPTS {
        let mut label = Arguments::EMPTY;
        downloads::write_label(&mut label, name, id, attempt)
            .map_err(|_| Failed::File(protocol::ERR_INVALID_NAME))?;
        let label = label.as_str();
        let place = text(format_args!("{USERS_DOWNLOADS}/{label}"))?;
        let owner = text(format_args!("{OWNERS}/{label}"))?;
        let own = text(format_args!("{OWNERS}/{label}/{id}"))?;
        let is_own = is_there(tfs, own.as_str())?;
        // One that was there before belongs to the user.
        if is_own || !is_there(tfs, place.as_str())? && make_new(tfs, owner.as_str())? {
            make_folder(tfs, own.as_str())?;
            keyboard.set_downloads(label);
            return folder(tfs, DOWNLOADS, format_args!("{}", place.as_str()), false);
        }
    }
    Err(Failed::File(protocol::ERR_EXISTS))
}

/// All of the user's files for an app, closed or not. Its own function, as [`program_file`].
#[inline(never)]
fn users_files(tfs: Handle, reads: bool, is_open: bool) -> Result<(Folder, Home), Failed> {
    let mut key = [0; 16];
    libtoren::random_fill(&mut key)?;
    let mut buf = [0; MAX_MESSAGE];
    let request = [&key[..], &[u8::from(reads)]];
    let (reply, handle) = ask(tfs, &mut buf, protocol::TREE_OF_HOME, request)?;
    let root = reply.first_chunk().ok_or(Error::InvalidArgument)?;
    let folder = Folder {
        name: USER,
        root: u64::from_le_bytes(*root),
        handle: handle.ok_or(Error::InvalidArgument)?,
        to_read: reads,
    };
    let home = Home(tfs, key);
    home.open(is_open)?;
    Ok((folder, home))
}

#[inline(never)]
fn is_there(tfs: Handle, path: &str) -> Result<bool, Failed> {
    match open_tree(tfs, path, true) {
        Ok(_) => Ok(true),
        Err(Failed::File(protocol::ERR_NOT_FOUND)) => Ok(false),
        // A file.
        Err(Failed::File(protocol::ERR_NOT_A_DIRECTORY)) => Ok(true),
        Err(e) => Err(e),
    }
}

#[inline(never)]
fn is_a_file(tfs: Handle, path: &str) -> bool {
    let mut buf = [0; MAX_MESSAGE];
    let path = [&[0; 8], path.as_bytes()];
    ask(tfs, &mut buf, protocol::READ, path).is_ok()
}

/// `false`: something is there already.
#[inline(never)]
fn make_new(tfs: Handle, path: &str) -> Result<bool, Failed> {
    let mut buf = [0; MAX_MESSAGE];
    match ask(tfs, &mut buf, protocol::MKDIR, [path.as_bytes(), &[]]) {
        Ok(_) => Ok(true),
        Err(Failed::File(protocol::ERR_EXISTS)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Where what the app wrote is, from the last time that the desktop started it.
fn log_of(own: &str) -> Result<Arguments, Failed> {
    let [first, second, file] = LOG;
    text(format_args!("{own}/cache/{first}/{second}/{file}"))
}

/// The name at place `index` in a folder, in their order.
#[inline(never)]
pub(super) fn name_at(tfs: Handle, folder: &str, index: u32) -> Option<Arguments> {
    /// Before each name: its kind, how long it is, and the size of the file.
    const HEAD: usize = 10;
    let mut buf = [0; MAX_MESSAGE];
    let path = [&index.to_le_bytes()[..], folder.as_bytes()];
    let (reply, _) = ask(tfs, &mut buf, protocol::LIST, path).ok()?;
    let len = usize::from(*reply.get(5)?);
    let name = reply.get(4 + HEAD..)?.get(..len)?;
    text(format_args!("{}", core::str::from_utf8(name).ok()?)).ok()
}

/// Make the folder at `path`, below `/user`, and those above it.
#[inline(never)]
pub(super) fn make_folders(tfs: Handle, path: core::fmt::Arguments<'_>) -> Result<(), Failed> {
    let path = text(path)?;
    let path = path.as_str();
    for (end, _) in path.match_indices('/').skip(1) {
        make_folder(tfs, &path[..end])?;
    }
    make_folder(tfs, path)
}

/// A folder of a program's files, which is made if the program may change it.
#[inline(never)]
fn folder(
    tfs: Handle,
    name: &'static str,
    path: core::fmt::Arguments<'_>,
    to_read: bool,
) -> Result<Folder, Failed> {
    let path = text(path)?;
    let (handle, root) = match to_read {
        true => open_tree(tfs, path.as_str(), true)?,
        false => open_folder(tfs, path.as_str())?,
    };
    Ok(Folder {
        name,
        handle,
        root,
        to_read,
    })
}

/// Remove a part of what is in a folder of [`LOOSE`], or of the Windows programs that were removed. `true`: there is no more.
#[inline(never)]
pub(super) fn clear(tfs: Handle, path: &str) -> Result<bool, Failed> {
    let mut buf = [0; MAX_MESSAGE];
    let (reply, _) = ask(tfs, &mut buf, protocol::CLEAR, [path.as_bytes(), &[]])?;
    Ok(reply == [1])
}

impl Shell {
    /// `apps list`, `apps find <text>`, `apps install <app>`, `apps update`, `apps remove <app>`. Ctrl+C ends it, and leaves nothing half
    /// done that counts as installed.
    pub(super) fn apps(&mut self, args: &str) {
        let (command, what) = program_and_args(args.trim());
        let what = what.trim();
        if command == "run" && !what.is_empty() {
            let (id, args) = program_and_args(what);
            return self.run_app(id, args);
        }
        if command == "log" {
            return self.app_log(what);
        }
        let (is_good, done) = match command {
            "list" => (what.is_empty(), None),
            "find" => (!what.is_empty(), None),
            "install" => (!what.is_empty(), Some(Msg::AppsDone)),
            "update" => (what.is_empty(), Some(Msg::AppsUpdated)),
            "remove" => (!what.is_empty(), Some(Msg::AppsRemoved)),
            _ => (false, None),
        };
        if !is_good {
            let usage = self.t(Msg::Usage);
            out!(self, "{usage} apps {}\n", self.t(Msg::ArgApps));
            return;
        }
        let Some(net) = self.limited_net(NET) else {
            return;
        };
        let Some(launcher) = self.launcher() else {
            return;
        };
        if matches!(command, "find" | "install" | "update") {
            out!(self, "{}\n", self.t(Msg::AppsMarks));
        }
        self.out.flush();
        let name = if what.is_empty() { "apps" } else { what };
        let child = match self.start_packages(launcher, net.handle(), command, what) {
            Ok(child) => child,
            Err(Failed::File(code)) => return self.apps_failed(name, exit::DISK | code),
            Err(_) => {
                out!(self, "{RED}{PROGRAM}: {}{NORMAL}\n", self.t(Msg::AppsDisk));
                return;
            }
        };
        match self.wait_status(child.handle(), None) {
            Some(ExitStatus::Exited(0)) => {
                if let Some(done) = done {
                    out!(self, "{name}: {}\n", self.t(done));
                }
            }
            Some(ExitStatus::Exited(exit::NOTHING_TO_DO)) => {
                let what = done.map_or(Msg::AppsNone, |_| Msg::AppsThere);
                out!(self, "{name}: {}\n", self.t(what));
            }
            Some(ExitStatus::Killed) | None => {}
            Some(ExitStatus::Exited(code)) if code != libtoren::PANIC_EXIT_CODE => {
                self.apps_failed(name, code);
            }
            Some(status) => self.show_status(status),
        }
    }

    /// What an app or a Windows program wrote when it was last started from the desktop, which shows nobody that. Without a name: of
    /// which there is something.
    fn app_log(&mut self, name: &str) {
        let Some(tfs) = self.tfs else {
            return self.linux_failed(Error::CapDenied.into());
        };
        let mut found = false;
        for kind in [super::wine::KIND, KIND] {
            let Ok(folder) = text(format_args!("{DATA}/{kind}")) else {
                continue;
            };
            for index in 0.. {
                let Some(own) = name_at(tfs, folder.as_str(), index) else {
                    break;
                };
                if !is_name(own.as_str()) || !name.is_empty() && name != own.as_str() {
                    continue;
                }
                let place = text(format_args!("{}/{}", folder.as_str(), own.as_str()));
                let Ok(log) = place.and_then(|place| log_of(place.as_str())) else {
                    continue;
                };
                if !is_a_file(tfs, log.as_str()) {
                    continue;
                }
                if !name.is_empty() {
                    return self.file("cat", log.as_str());
                }
                found = true;
                out!(self, "{}", own.as_str());
                // It is there under the name of its installer, which few would look for.
                if kind == super::wine::KIND
                    && let Ok(programs) = super::wine::Programs::open(tfs)
                {
                    let names = (0..).map_while(|at| programs.menu_name(own.as_str(), at));
                    for (at, name) in names.take(3).enumerate() {
                        let before = if at == 0 { ": " } else { ", " };
                        out!(self, "{before}{}", name.as_str());
                    }
                }
                out!(self, "\n");
            }
        }
        if !found {
            let name = if name.is_empty() { "apps" } else { name };
            out!(self, "{name}: {}\n", self.t(Msg::AppsNone));
        }
    }

    fn run_app(&mut self, id: &str, args: &str) {
        if self.launcher().is_none() {
            return;
        }
        self.out.flush();
        let app = match self.find_app(id) {
            Ok(app) => app,
            Err(Failed::File(protocol::ERR_NOT_FOUND)) => {
                return self.apps_failed(id, exit::NOT_INSTALLED);
            }
            Err(why) => return self.linux_failed(why),
        };
        let started = own_folder(id).and_then(|own| {
            let tfs = self.tfs.ok_or(Error::CapDenied)?;
            let keyboard = Keyboard::new(self.memory_for_programs())?;
            let downloads = self.downloads(id, app.as_str(), &keyboard)?;
            let app = App {
                place: app.as_str(),
                own: own.as_str(),
                downloads,
                args,
                picks: None,
                document: None,
            };
            let asks = asks(tfs, app.place)?;
            Ok((self.start_app(app, &keyboard, None)?, keyboard, own, asks))
        });
        match started {
            Ok((programs, keyboard, own, asks)) => {
                self.wait_linux(programs, keyboard, Some((own.as_str(), asks)));
            }
            Err(why) => self.linux_failed(why),
        }
    }

    /// Where the app `id` is.
    pub(super) fn find_app(&self, id: &str) -> Result<Arguments, Failed> {
        if !is_name(id) {
            return Err(Failed::File(protocol::ERR_NOT_FOUND));
        }
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        installed(tfs, text(format_args!("{FOLDER}/{KIND}/{id}"))?)
    }

    /// The folder in the user's Downloads of the app that is at `app`, if it asks for that folder. Not a part of
    /// [`Self::start_app`]: together they need more than the shell's stack.
    #[inline(never)]
    pub(super) fn downloads(
        &self,
        id: &str,
        app: &str,
        keyboard: &Keyboard,
    ) -> Result<Option<Folder>, Failed> {
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        if !about(tfs, app)?.wants_downloads {
            return Ok(None);
        }
        // In English: it is the same folder when the user changes the language.
        let name = self.name_of(id, app, "en");
        downloads(tfs, id, name.as_str(), keyboard).map(Some)
    }

    /// The app's name for people, which is a stranger's text, or the last part of its id. In `language` (`sv`) if it
    /// has one there. `app`: where it is.
    #[inline(never)]
    pub(super) fn name_of(&self, id: &str, app: &str, language: &str) -> Name {
        let key = text(format_args!("Name[{language}]"));
        let key = key.as_ref().map_or("", Arguments::as_str);
        let mut own = None;
        let mut name = Search::new("Desktop Entry", "Name");
        let mut translated = Search::new("Desktop Entry", key);
        let found = self.look_in_entry(id, app, |part| {
            if let Some(name) = translated.look(part) {
                return Name::clean(name);
            }
            if own.is_none() {
                own = name.look(part).and_then(Name::clean);
            }
            // What has no language is in English.
            own.filter(|_| language == "en")
        });
        let last = || Name::clean(id.rsplit('.').next()?);
        found
            .or(own)
            .or_else(last)
            .or_else(|| Name::clean(id))
            .unwrap_or(Name::EMPTY)
    }

    /// The arguments with which the app opens a file, [`FILE`] in its place. `None`: it opens none.
    #[inline(never)]
    pub(super) fn file_arguments(&self, id: &str, app: &str) -> Option<Arguments> {
        let command = about(self.tfs?, app).ok()?.command;
        let command = command.as_str().rsplit('/').next()?;
        let mut exec = Search::new("Desktop Entry", "Exec");
        self.look_in_entry(id, app, |part| {
            let words = file_arguments(exec.look(part)?, command, FILE);
            let mut args = Arguments::EMPTY;
            let written = words.map(|mut words| words.try_for_each(|word| write!(args, "{word} ")));
            Some(
                written
                    .is_some_and(|written| written.is_ok())
                    .then_some(args),
            )
        })
        .flatten()
    }

    /// Go through the app's desktop file, whole lines at a time, until `look` has found something.
    fn look_in_entry<T>(
        &self,
        id: &str,
        app: &str,
        mut look: impl FnMut(&str) -> Option<T>,
    ) -> Option<T> {
        /// How far to look. The names in other languages can come first. One of GNOME's files has 23 KB.
        const FAR: u64 = 64 * 1024;
        let mut buf = [0; MAX_MESSAGE];
        let path = text(format_args!("{app}/files/share/applications/{id}.desktop")).ok()?;
        let tfs = self.tfs?;
        let mut at = 0;
        while at < FAR {
            let request = [&at.to_le_bytes(), path.as_str().as_bytes()];
            let (reply, _) = ask(tfs, &mut buf, protocol::READ, request).ok()?;
            let (size, part) = reply.split_first_chunk()?;
            let part = part.utf8_chunks().next()?.valid();
            // The next part starts with a whole line.
            let end = match at + part.len() as u64 >= u64::from_le_bytes(*size) {
                true => part.len(),
                false => part.rfind('\n')? + 1,
            };
            let found = look(part.get(..end)?);
            if found.is_some() || end == 0 {
                return found;
            }
            at += end as u64;
        }
        None
    }

    pub(super) fn start_app(
        &mut self,
        app: App<'_>,
        keyboard: &Keyboard,
        desktop: Option<Desktop<'_>>,
    ) -> Result<Programs, Failed> {
        let launcher = self.launcher.ok_or(Error::CapDenied)?;
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        let App {
            place: app,
            own,
            downloads,
            args,
            picks,
            document,
        } = app;
        // Its version is in the folder with its id.
        keyboard.set_app(app.rsplit('/').nth(1).unwrap_or_default());
        let mut about = about(tfs, app)?;
        about.runtime = installed(tfs, about.runtime)?;
        let folders = folders(tfs, own, app, about.runtime.as_str())?;
        if let Some(key) = picks {
            take_picks(folders[0].handle.handle(), key)?;
            if let Some((file, id)) = document {
                let brought = bring(file, key)?;
                keyboard.give_document(id, brought.path.as_str());
                self.remember(brought.ending, id);
            }
        }
        let has = app_rights::has(tfs, own, about.asks)?;
        let file = program_file(tfs, app, about.command.as_str())?;
        let name = text(format_args!("/app/{}", about.command.as_str()))?;
        let (files, home) = match about.asks & rights::FILES != 0 {
            true => Some(users_files(tfs, about.reads, has & rights::FILES != 0)?),
            false => None,
        }
        .unzip();
        let [root, data, app, runtime] = folders;
        let (alone, with_one, with_both);
        let folders: &[Folder] = match (downloads, files) {
            (None, None) => {
                alone = [root, data, app, runtime];
                &alone
            }
            (Some(one), None) | (None, Some(one)) => {
                with_one = [root, data, app, runtime, one];
                &with_one
            }
            (Some(downloads), Some(files)) => {
                with_both = [root, data, app, runtime, downloads, files];
                &with_both
            }
        };
        let program = Program {
            name: name.as_str(),
            args,
            file,
            folders,
            reach: (about.asks & (rights::INTERNET | rights::HOME) != 0).then(|| {
                // Only the desktop can ask.
                let asks = desktop.is_some() && app_rights::is_open(about.asks, has);
                reach(has, asks)
            }),
            home,
            plays: (about.asks & rights::SOUND != 0).then_some(has & rights::SOUND != 0),
            draws: about.draws,
            desktop,
        };
        self.start_program(launcher, program, keyboard)
    }

    /// Start the program in `file`, which is not installed, for the desktop. It gets no network and none of the user's files,
    /// but it may play sound.
    /// `number`: of the folder that it can write in, which no program uses now. What the last one left there goes first.
    pub(super) fn start_loose(
        &mut self,
        file: Handle,
        number: usize,
        keyboard: &Keyboard,
        desktop: Desktop<'_>,
    ) -> Result<Programs, Failed> {
        let launcher = self.launcher.ok_or(Error::CapDenied)?;
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        let file = read_given(file, LONGEST)?;
        let runtime = match needs_libraries((file.0.handle(), file.1))? {
            true => Some(any_runtime(tfs).map_err(|_| Failed::Libraries)?),
            false => None,
        };
        let own = text(format_args!("{LOOSE}/{number}"))?;
        let own = own.as_str();
        while !clear(tfs, own)? {}
        make_folders(tfs, format_args!("{own}"))?;
        let root = folder(tfs, "", format_args!("{own}/files"), false)?;
        let (alone, with_libraries);
        let folders: &[Folder] = match runtime {
            None => {
                alone = [root];
                &alone
            }
            Some(runtime) => {
                let home = folder(tfs, HOME, format_args!("{own}/home"), false)?;
                let files = format_args!("{}/files", runtime.as_str());
                with_libraries = [root, home, folder(tfs, RUNTIME, files, true)?];
                &with_libraries
            }
        };
        let program = Program {
            name: "/program",
            args: "",
            file,
            folders,
            reach: None,
            plays: Some(true),
            home: None,
            draws: false,
            desktop: Some(desktop),
        };
        self.start_program(launcher, program, keyboard)
    }

    fn start_packages(
        &self,
        launcher: Handle,
        net: Handle,
        command: &str,
        what: &str,
    ) -> Result<OwnedHandle, Failed> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (folder, root) = open_folder(self.tfs.ok_or(Error::CapDenied)?, FOLDER)?;
        let (image, length) = launch::image(launcher, PROGRAM)?;
        let grant = |name, handle| SpawnGrant {
            name,
            handle,
            rights: libtoren::rights::SEND,
            flags: 0,
        };
        let grants = [grant("net", net), grant("apps", folder.handle())];
        let mut line = Arguments::EMPTY;
        let language = self.lang.code();
        write!(line, "{root} {language} {command} {what}").map_err(|_| Error::InvalidArgument)?;
        let (image, line) = (image.handle(), line.as_str());
        let child = process_spawn(spawner, image, length, KILL_ON_CLOSE, &grants, line)?;
        let _ = process_label(child.handle(), PROGRAM);
        Ok(child)
    }

    /// Says why, from the exit code of `packages` (`exit`).
    fn apps_failed(&mut self, name: &str, code: u32) {
        let detail = code & exit::DETAIL;
        let text = match code & !exit::DETAIL {
            exit::SERVER if detail == why::ANSWER => Msg::AppsServer,
            exit::SERVER => return self.net_failed(name, detail),
            exit::REPOSITORY => Msg::AppsRepository,
            exit::OLD => Msg::AppsOld,
            exit::UNKNOWN => Msg::AppsUnknown,
            exit::NOT_INSTALLED => Msg::AppsNotInstalled,
            exit::INCOMPLETE => Msg::AppsIncomplete,
            exit::NO_MEMORY => Msg::AppsNoMemory,
            exit::NO_SPACE => {
                let text = self.t(Msg::AppsNoSpace);
                out!(self, "{RED}{name}: {text} {detail}{NORMAL}\n");
                return;
            }
            _ => {
                let (text, error) = (self.t(Msg::AppsDisk), protocol::error_text(detail));
                out!(self, "{RED}{name}: {text}: {error}{NORMAL}\n");
                return;
            }
        };
        out!(self, "{RED}{name}: {}{NORMAL}\n", self.t(text));
    }
}
