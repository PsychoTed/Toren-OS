// SPDX-License-Identifier: MIT OR Apache-2.0
//! Windows programs (ADR-0038, and ADR-0045 section 8 for those from Files). Wine runs them, which is an installed app like others.
//! Each has a `C:` of its own: they get what Wine gets as an app, and nothing of the user's or of each other.
//!
//! | In [`FOLDER`] | |
//! |---|---|
//! | `<id>/about` | the file that it came as: SHA-256, and the name in a line of its own. The program cannot reach it |
//! | `<id>/engine` | what it runs in, if that is not Wine because of what it draws with, or the user has chosen: the [`Engine`]'s number |
//! | `<id>/rights` | what the user lets it do, if that is not what programs may do at first (`app_rights.rs`) |
//! | `<id>/desktop` | the shortcuts that its installer wanted on the desktop and that have been there, a line for each |
//! | `<id>/data/` | what it sees as its home, with Wine's folder and in that its `C:` |
//! | `<id>/cache/` | as other apps have it |
//! | `.old/` | those that the user removed, until their files are gone. |
//! | `.opens/<ending>` | the shortcut that opens files with that ending, which the user has chosen: its id in the list |
//! | `.new/` | the same for the `C:` that the next new one gets, which Wine makes before it is needed |
//!
//! The app's first program (`linux-runtime/src/wine.rs`) copies that one to a new program, and reads from its input what to
//! start, a line for each, so one can start while others run.

use super::apps::{clear, make_folders, text};
use super::linux::{Arguments, Failed, Mapping, ask, open_tree, protocol};
use crate::windows_file::{NEED_X11, file_name, is_shortcut, kind, make_id, needs_x11};
use crate::windows_graphics::{is_direct3d, libraries, unity_name};
use crate::windows_icon;
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{Error, Handle, OwnedHandle, mem_create};
use linux_image::BundleError;
use linux_image::places::{HOME, PREFIX, WINDOWS_VERSION};
use sha2::{Digest, Sha256};
use toren_gui_proto::installed::{Ending, Engine, ID, Name, WINDOWS};

/// Files of which a game made with Unity has one in its folder `<name>_Data`: those before Unity 5, those since, and those with all
/// in one compressed file.
const UNITY: [&str; 3] = ["mainData", "globalgamemanagers", "data.unity3d"];

pub(super) const FOLDER: &str = "/user/apps/windows";
/// Its name.
pub(super) const KIND: &str = "windows";
/// No id begins with a point.
pub(super) const NEW: &str = ".new";
const OLD: &str = ".old";
const OPENS: &str = ".opens";
const DATA: &str = "data";
const ABOUT: &str = "about";
const ENGINE: &str = "engine";
const HAD_DESKTOP: &str = "desktop";
/// So many shortcuts a program can put on the desktop, ever. An installer makes one or two, and the desktop is the user's.
const MOST_ON_DESKTOP: usize = 8;
const DRIVE: &str = "drive_c";
/// The name beside [`PREFIX`] of a `C:` that is about to take its place.
const TAKEN: &str = ".wine-new";
/// Where the file that a program came as is, in its `C:`. A program that is not installed finds there what it saves beside
/// itself, also the next time.
const DOWNLOADS: &str = "downloads";
/// Where installers put their shortcuts: for everybody, and in the folder of each user.
const SHARED: &str = "ProgramData/Microsoft/Windows/Start Menu/Programs";
const USERS: &str = "users";
const OWN: &str = "AppData/Roaming/Microsoft/Windows/Start Menu/Programs";
/// Where they put them if they are to be on the desktop.
const DESKTOP: &str = "Desktop";
/// The most of a file in one message to write it: before it come the message's own head, the file and the place in it.
const PIECE: usize = MAX_MESSAGE - HEADER_SIZE - 16;
/// Read by everybody, written by the owner, as on Linux.
const PERMISSIONS: u16 = 0o644;
const HASH: usize = 64;
/// Where an icon is in memory while it is read. Nothing else of the shell is there.
const ICON_AT: u64 = 0x17_0000_0000;

/// The user's Windows programs.
pub(super) struct Programs {
    tree: OwnedHandle,
    root: u64,
}

/// What to do with the path of a shortcut. `true`: there is no need to look at more.
type Each<'a> = &'a mut dyn FnMut(&str) -> Result<bool, Failed>;

/// Something in a folder.
struct Entry {
    node: u64,
    kind: u8,
}

impl Programs {
    /// The folder is made if it is missing.
    pub(super) fn open(tfs: Handle) -> Result<Self, Failed> {
        make_folders(tfs, format_args!("{FOLDER}"))?;
        let (tree, root) = open_tree(tfs, FOLDER, false)?;
        Ok(Self { tree, root })
    }

    #[inline(never)]
    fn ask(&self, op: u32, parts: [&[u8]; 2], out: &mut [u8]) -> Result<usize, Failed> {
        let mut buf = [0; MAX_MESSAGE];
        let (reply, _) = ask(self.tree.handle(), &mut buf, op, parts)?;
        let len = reply.len().min(out.len());
        out[..len].copy_from_slice(&reply[..len]);
        Ok(len)
    }

    /// `None`: nothing has that name, or it is no folder where one has to be.
    fn look(&self, folder: u64, name: &str) -> Result<Option<Entry>, Failed> {
        let mut meta = [0; protocol::META_SIZE];
        let parts = [&folder.to_le_bytes()[..], name.as_bytes()];
        match self.ask(protocol::TREE_LOOKUP, parts, &mut meta) {
            Ok(_) => Ok(Some(entry(&meta))),
            Err(Failed::File(protocol::ERR_NOT_FOUND | protocol::ERR_NOT_A_DIRECTORY)) => Ok(None),
            Err(why) => Err(why),
        }
    }

    /// What is at `path`, below `folder`. A link leads nowhere.
    fn walk(&self, folder: u64, path: &str) -> Result<Option<Entry>, Failed> {
        let mut at = Entry {
            node: folder,
            kind: protocol::KIND_DIR,
        };
        for name in path.split('/') {
            match self.look(at.node, name)? {
                Some(next) => at = next,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    /// As [`Self::walk`], where names that differ only in capital letters are the same, as in Windows. (Of the letters in
    /// ASCII: a program is almost always asked for as it is written.)
    fn walk_as_windows(&self, folder: u64, path: &str) -> Result<Option<Entry>, Failed> {
        let mut at = Entry {
            node: folder,
            kind: protocol::KIND_DIR,
        };
        'names: for name in path.split('/') {
            if let Some(next) = self.look(at.node, name)? {
                at = next;
                continue;
            }
            for index in 0.. {
                let Some((_, other)) = self.at(at.node, index)? else {
                    break;
                };
                if other.as_str().eq_ignore_ascii_case(name)
                    && let Some(next) = self.look(at.node, other.as_str())?
                {
                    at = next;
                    continue 'names;
                }
            }
            return Ok(None);
        }
        Ok(Some(at))
    }

    fn create(&self, folder: u64, name: &str, kind: u8) -> Result<u64, Failed> {
        let permissions = match kind {
            protocol::KIND_DIR => 0o755,
            _ => PERMISSIONS,
        };
        let mut head = [0; 11];
        head[..8].copy_from_slice(&folder.to_le_bytes());
        head[8] = kind;
        head[9..].copy_from_slice(&permissions.to_le_bytes());
        let mut meta = [0; protocol::META_SIZE];
        self.ask(protocol::TREE_CREATE, [&head, name.as_bytes()], &mut meta)?;
        Ok(entry(&meta).node)
    }

    fn remove(&self, folder: u64, name: &str) -> Result<(), Failed> {
        let parts = [&folder.to_le_bytes()[..], name.as_bytes()];
        self.ask(protocol::TREE_REMOVE, parts, &mut []).map(drop)
    }

    /// The folder at `path`, below `folder`, and those on the way, made where they are missing.
    fn folder(&self, folder: u64, path: &str) -> Result<u64, Failed> {
        let mut at = folder;
        for name in path.split('/') {
            at = match self.look(at, name)? {
                Some(there) if there.kind == protocol::KIND_DIR => there.node,
                Some(_) => return Err(Failed::File(protocol::ERR_NOT_A_DIRECTORY)),
                None => self.create(at, name, protocol::KIND_DIR)?,
            };
        }
        Ok(at)
    }

    /// What is at `index` in the folder: its kind and its name. `None`: there are no more.
    fn at(&self, folder: u64, index: u32) -> Result<Option<(u8, Arguments)>, Failed> {
        /// Before each name: the node, the kind, and how long the name is.
        const HEAD: usize = 10;
        let mut reply = [0; 4 + HEAD + 255];
        let parts = [&folder.to_le_bytes()[..], &index.to_le_bytes()[..]];
        let len = self.ask(protocol::TREE_LIST, parts, &mut reply)?;
        let Some((head, rest)) = reply[..len].get(4..).and_then(|r| r.split_at_checked(HEAD))
        else {
            return Ok(None);
        };
        let name = rest.get(..usize::from(head[9])).unwrap_or_default();
        // One that is no text is none of ours.
        let name = core::str::from_utf8(name).unwrap_or_default();
        Ok(Some((head[8], text(format_args!("{name}"))?)))
    }

    /// The first bytes of a file.
    fn head(&self, file: u64, out: &mut [u8]) -> Result<usize, Failed> {
        self.read(file, 0, out)
    }

    fn read(&self, file: u64, at: u64, out: &mut [u8]) -> Result<usize, Failed> {
        let mut place = [0; 20];
        place[..8].copy_from_slice(&file.to_le_bytes());
        place[8..16].copy_from_slice(&at.to_le_bytes());
        place[16..].copy_from_slice(&(out.len() as u32).to_le_bytes());
        self.ask(protocol::TREE_READ, [&place, &[]], out)
    }

    #[inline(never)]
    fn write(&self, file: u64, at: u64, data: &[u8]) -> Result<(), Failed> {
        let mut place = [0; 16];
        place[..8].copy_from_slice(&file.to_le_bytes());
        place[8..].copy_from_slice(&at.to_le_bytes());
        self.ask(protocol::TREE_WRITE, [&place, data], &mut [])
            .map(drop)
    }

    /// Take a program away with its `C:`. That is done at once, and [`clear_removed`] frees the room.
    pub(super) fn remove_program(&self, program: &str) -> Result<(), Failed> {
        // Not one of the other folders here, nor what is in a program's.
        if program.starts_with('.') || program.contains('/') {
            return Err(Error::InvalidArgument.into());
        }
        self.discard(self.root, program)
    }

    /// Move `name` out of `folder`, to where [`clear_removed`] finds it.
    fn discard(&self, folder: u64, name: &str) -> Result<(), Failed> {
        let old = self.folder(self.root, OLD)?;
        // What is left of one that had the same id can still be there.
        for number in 0..u32::MAX {
            let free = text(format_args!("{number}"))?;
            if self.look(old, free.as_str())?.is_none() {
                return self.rename(folder, name, old, free.as_str());
            }
        }
        Err(Failed::File(protocol::ERR_EXISTS))
    }

    fn rename(&self, from: u64, name: &str, to: u64, new: &str) -> Result<(), Failed> {
        let mut head = [0; 17];
        head[..8].copy_from_slice(&from.to_le_bytes());
        head[8..16].copy_from_slice(&to.to_le_bytes());
        head[16] = u8::try_from(name.len()).map_err(|_| Error::InvalidArgument)?;
        let names = text(format_args!("{name}{new}"))?;
        let parts = [&head[..], names.as_str().as_bytes()];
        self.ask(protocol::TREE_RENAME, parts, &mut []).map(drop)
    }

    /// Which program is the one at `index`. It may be something else that has no name here: an empty one.
    fn program(&self, index: u32) -> Result<Option<Arguments>, Failed> {
        let found = self.at(self.root, index)?;
        Ok(found.map(|(kind, name)| {
            let is_one = kind == protocol::KIND_DIR && !name.as_str().starts_with('.');
            if is_one { name } else { Arguments::EMPTY }
        }))
    }

    /// The program that came as the file with this hash.
    fn find(&self, hash: &str) -> Result<Option<Arguments>, Failed> {
        for index in 0.. {
            let Some(program) = self.program(index)? else {
                break;
            };
            let mut own = [0; HASH];
            if !program.as_str().is_empty()
                && let Some(about) = self.about(program.as_str())?
                && self.head(about, &mut own)? == HASH
                && own == *hash.as_bytes()
            {
                return Ok(Some(program));
            }
        }
        Ok(None)
    }

    fn about(&self, program: &str) -> Result<Option<u64>, Failed> {
        let path = text(format_args!("{program}/{ABOUT}"))?;
        let about = self.walk(self.root, path.as_str())?;
        Ok(about.map(|about| about.node))
    }

    /// The program that the file is: the one that came as the same file, or a new one, with the file in its `C:`. Its id, and the
    /// line that starts it.
    #[inline(never)]
    pub(super) fn bring(&self, file: Handle, name: Name) -> Result<(Arguments, Arguments), Failed> {
        let mut head = [0; 8];
        let (_, len) = read(file, 0, &mut head)?;
        let kind = kind(&head[..len]);
        let kind = kind.ok_or(Failed::Program(BundleError::Invalid))?;
        let mut own = Arguments::EMPTY;
        file_name(&mut own, name.as_str(), kind).map_err(|_| Error::InvalidArgument)?;
        let hash = hash(file)?;
        let hash = core::str::from_utf8(&hash).unwrap_or_default();
        let (program, about) = match self.find(hash)? {
            Some(program) => (program, None),
            None => {
                let program = self.new_id(own.as_str())?;
                let folder = self.folder(self.root, program.as_str())?;
                let about = self.create(folder, ABOUT, protocol::KIND_FILE)?;
                (program, Some(about))
            }
        };
        let path = text(format_args!(
            "{}/{DATA}/{PREFIX}/{DRIVE}/{DOWNLOADS}",
            program.as_str()
        ))?;
        let folder = self.folder(self.root, path.as_str())?;
        // What is there may have changed since: some programs renew themselves.
        if self.look(folder, own.as_str())?.is_none() {
            let to = self.create(folder, own.as_str(), protocol::KIND_FILE)?;
            if let Err(why) = self.copy(file, to) {
                // It would take room on the disk for nothing, perhaps the last there was.
                let _ = self.remove(folder, own.as_str());
                return Err(why);
            }
        }
        // Last, so that one that is not whole is not found again.
        if let Some(about) = about {
            let what = text(format_args!("{hash}\n{}\n", own.as_str()))?;
            self.write(about, 0, what.as_str().as_bytes())?;
        }
        let line = line(format_args!("{DOWNLOADS}/{}", own.as_str()))?;
        Ok((program, line))
    }

    /// An id that no program has.
    fn new_id(&self, name: &str) -> Result<Arguments, Failed> {
        for number in 1..u32::MAX {
            let mut id = Arguments::EMPTY;
            make_id(&mut id, name, number).map_err(|_| Error::InvalidArgument)?;
            if self.look(self.root, id.as_str())?.is_none() {
                return Ok(id);
            }
        }
        Err(Failed::File(protocol::ERR_EXISTS))
    }

    #[inline(never)]
    fn copy(&self, from: Handle, to: u64) -> Result<(), Failed> {
        let mut at = 0;
        loop {
            let mut data = [0; PIECE];
            let (size, len) = read(from, at, &mut data)?;
            if len == 0 {
                return Ok(());
            }
            self.write(to, at, &data[..len])?;
            at += len as u64;
            if at >= size {
                return Ok(());
            }
        }
    }

    /// Whether the program has its `C:`, for any version of Wine.
    pub(super) fn is_ready(&self, program: &str) -> Result<bool, Failed> {
        let path = text(format_args!("{program}/{DATA}/{PREFIX}/{WINDOWS_VERSION}"))?;
        Ok(self.walk(self.root, path.as_str())?.is_some())
    }

    /// Whether the `C:` for new programs is there, for this version of Wine.
    pub(super) fn has_new(&self, version: &str) -> Result<bool, Failed> {
        let path = text(format_args!("{NEW}/{DATA}/{PREFIX}/{WINDOWS_VERSION}"))?;
        let Some(file) = self.walk(self.root, path.as_str())? else {
            return Ok(false);
        };
        let mut own = [0; 80];
        let len = self.head(file.node, &mut own)?;
        Ok(own[..len].trim_ascii_end() == version.as_bytes())
    }

    /// Give the program the `C:` that is ready for a new one, with what [`Self::bring`] has put in its place. Nothing is copied, so
    /// it takes no time however slow the disk is. If it is interrupted, the next time goes on with the same one.
    #[inline(never)]
    pub(super) fn take_new(&self, program: &str) -> Result<(), Failed> {
        let data = self.folder(self.root, text(format_args!("{program}/{DATA}"))?.as_str())?;
        let new = match self.look(data, TAKEN)? {
            Some(new) => new.node,
            None => {
                let from = self.folder(self.root, text(format_args!("{NEW}/{DATA}"))?.as_str())?;
                self.rename(from, PREFIX, data, TAKEN)?;
                self.folder(data, TAKEN)?
            }
        };
        let old = self.look(data, PREFIX)?;
        if let Some(old) = &old {
            let drive = self.folder(new, DRIVE)?;
            if let Some(from) = self.walk(old.node, DRIVE)?
                && self.look(from.node, DOWNLOADS)?.is_some()
                && self.look(drive, DOWNLOADS)?.is_none()
            {
                self.rename(from.node, DOWNLOADS, drive, DOWNLOADS)?;
            }
            self.discard(data, PREFIX)?;
        }
        self.rename(data, TAKEN, data, PREFIX)
    }

    /// The program's shortcut at `number`, the path in its `C:`: first those in the Start menu, and then those that are only on the
    /// desktop.
    #[inline(never)]
    fn shortcut(&self, program: &str, mut number: u32) -> Result<Option<Arguments>, Failed> {
        let Some(drive) = self.drive(program)? else {
            return Ok(None);
        };
        let mut found = None;
        let mut pass = |path: &str| {
            if number == 0 {
                found = Some(text(format_args!("{path}"))?);
                return Ok(true);
            }
            number -= 1;
            Ok(false)
        };
        if !self.in_menu(drive, &mut pass)? {
            self.on_desktop(drive, &mut |path| {
                // One to a place that is not in the `C:` starts nothing.
                let is_more = self.entry_of(drive, path)?.is_none()
                    && self.program_of(drive, path)?.is_some();
                if is_more { pass(path) } else { Ok(false) }
            })?;
        }
        Ok(found)
    }

    fn drive(&self, program: &str) -> Result<Option<u64>, Failed> {
        let drive = text(format_args!("{program}/{DATA}/{PREFIX}/{DRIVE}"))?;
        Ok(self
            .walk(self.root, drive.as_str())?
            .map(|drive| drive.node))
    }

    /// Give `each` the shortcuts of the Start menu and of the folders right in it, until it says `true`. Whether it did.
    fn in_menu(&self, drive: u64, each: Each) -> Result<bool, Failed> {
        Ok(self.shortcuts_in(drive, SHARED, true, each)?
            || self.for_users(drive, OWN, true, each)?)
    }

    /// The same for the desktop. The folder of all users is that of a user called `Public`.
    fn on_desktop(&self, drive: u64, each: Each) -> Result<bool, Failed> {
        self.for_users(drive, DESKTOP, false, each)
    }

    fn for_users(&self, drive: u64, own: &str, deep: bool, each: Each) -> Result<bool, Failed> {
        let Some(users) = self.look(drive, USERS)? else {
            return Ok(false);
        };
        for index in 0.. {
            let Some((_, user)) = self.at(users.node, index)? else {
                break;
            };
            if user.as_str().is_empty() {
                continue;
            }
            let own = text(format_args!("{USERS}/{}/{own}", user.as_str()))?;
            if self.shortcuts_in(drive, own.as_str(), deep, each)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `deep`: also those in the folders there.
    fn shortcuts_in(&self, drive: u64, path: &str, deep: bool, each: Each) -> Result<bool, Failed> {
        let Some(folder) = self.walk(drive, path)? else {
            return Ok(false);
        };
        for index in 0.. {
            let Some((kind, name)) = self.at(folder.node, index)? else {
                break;
            };
            // A path that is too long for a line is none that could start.
            let own = text(format_args!("{path}/{}", name.as_str()));
            let Some(own) = own.ok().filter(|_| !name.as_str().is_empty()) else {
                continue;
            };
            let is_found = if kind == protocol::KIND_DIR {
                deep && self.shortcuts_in(drive, own.as_str(), false, each)?
            } else {
                is_shortcut(name.as_str()) && each(own.as_str())?
            };
            if is_found {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The shortcut in the Start menu to the same program as this one on the desktop: the one with its name, or else the first one
    /// that starts the same file.
    #[inline(never)]
    fn entry_of(&self, drive: u64, path: &str) -> Result<Option<Arguments>, Failed> {
        let mut found = None;
        let by_name = self.in_menu(drive, &mut |entry| {
            let is_same = file_of(entry).eq_ignore_ascii_case(file_of(path));
            if is_same {
                found = Some(text(format_args!("{entry}"))?);
            }
            Ok(is_same)
        })?;
        if by_name {
            return Ok(found);
        }
        let Some(program) = self.program_of(drive, path)? else {
            return Ok(None);
        };
        self.in_menu(drive, &mut |entry| {
            let own = self.program_of(drive, entry)?;
            let is_same = own.is_some_and(|own| own.path().eq_ignore_ascii_case(program.path()));
            if is_same {
                found = Some(text(format_args!("{entry}"))?);
            }
            Ok(is_same)
        })?;
        Ok(found)
    }

    /// Which program the shortcut at `path` starts.
    fn program_of(&self, drive: u64, path: &str) -> Result<Option<windows_icon::Place>, Failed> {
        match self.walk(drive, path)? {
            Some(link) => self.target(link.node),
            None => Ok(None),
        }
    }

    /// Whether the installer has put the program with this id ([`Self::next`]) on the desktop too, and it has not been on Toren's yet.
    #[inline(never)]
    pub(super) fn wants_desktop(&self, id: &str) -> Result<bool, Failed> {
        let (program, path) = shortcut_of(id)?;
        let Some(drive) = self.drive(program)? else {
            return Ok(false);
        };
        let mut had = [0; PIECE];
        let had = self.had_desktop(program, &mut had)?;
        if had.lines().any(|own| own == path) || had.lines().count() >= MOST_ON_DESKTOP {
            return Ok(false);
        }
        self.on_desktop(drive, &mut |own| {
            Ok(own == path
                || self
                    .entry_of(drive, own)?
                    .is_some_and(|entry| entry.as_str() == path))
        })
    }

    /// The shortcuts that have been on Toren's desktop, a line for each.
    fn had_desktop<'a>(&self, program: &str, out: &'a mut [u8]) -> Result<&'a str, Failed> {
        let path = text(format_args!("{program}/{HAD_DESKTOP}"))?;
        let Some(file) = self.walk(self.root, path.as_str())? else {
            return Ok("");
        };
        let len = self.head(file.node, out)?;
        Ok(core::str::from_utf8(&out[..len]).unwrap_or_default())
    }

    /// The program with this id gets its shortcut on Toren's desktop now, and [`Self::wants_desktop`] says no from now on.
    #[inline(never)]
    pub(super) fn set_on_desktop(&self, id: &str) -> Result<(), Failed> {
        if !self.wants_desktop(id)? {
            return Err(Failed::File(protocol::ERR_NOT_FOUND));
        }
        let (program, path) = shortcut_of(id)?;
        let folder = self.folder(self.root, program)?;
        let (file, end) = match self.look(folder, HAD_DESKTOP)? {
            Some(file) => {
                let mut had = [0; PIECE];
                (file.node, self.head(file.node, &mut had)?)
            }
            None => (self.create(folder, HAD_DESKTOP, protocol::KIND_FILE)?, 0),
        };
        let line = text(format_args!("{path}\n"))?;
        self.write(file, end as u64, line.as_str().as_bytes())
    }

    /// The next entry for the Apps menu, from `index` on: where to look for the one after it, the id and the shortcut's name.
    pub(super) fn next(&self, index: u32) -> Result<Option<(u32, Arguments, Name)>, Failed> {
        /// The bits for which of a program's shortcuts.
        const SHORTCUTS: u32 = 8;
        let first = index >> SHORTCUTS;
        for program in first.. {
            let Some(own) = self.program(program)? else {
                break;
            };
            if own.as_str().is_empty() {
                continue;
            }
            let from = if program == first { index & 0xff } else { 0 };
            for number in from..0xff {
                let Some(path) = self.shortcut(own.as_str(), number)? else {
                    break;
                };
                let id = text(format_args!("{WINDOWS}{}/{}", own.as_str(), path.as_str()))?;
                if id.as_str().len() <= ID
                    && let Some(name) = name_of(path.as_str())
                {
                    return Ok(Some((program << SHORTCUTS | (number + 1), id, name)));
                }
            }
        }
        Ok(None)
    }

    /// What the Apps menu calls the program's shortcut at `number`.
    #[inline(never)]
    pub(super) fn menu_name(&self, program: &str, number: u32) -> Option<Name> {
        name_of(self.shortcut(program, number).ok()??.as_str())
    }

    /// The id of the app or the program that the user has chosen for files with this ending.
    #[inline(never)]
    pub(super) fn opener(&self, ending: Ending) -> Result<Option<Arguments>, Failed> {
        let path = text(format_args!("{OPENS}/{}", ending.as_str()))?;
        let Some(file) = self.walk(self.root, path.as_str())? else {
            return Ok(None);
        };
        let mut id = [0; ID];
        let len = self.head(file.node, &mut id)?;
        let id = core::str::from_utf8(&id[..len]).unwrap_or_default();
        text(format_args!("{id}")).map(Some)
    }

    /// The name of the program with this id. `None` if it is gone.
    #[inline(never)]
    pub(super) fn name(&self, id: &str) -> Option<Name> {
        name_of(id).filter(|_| self.installed(id).is_ok())
    }

    /// From now on this program opens files with this ending, or none does.
    #[inline(never)]
    pub(super) fn set_opener(&self, ending: Ending, id: Option<&str>) -> Result<(), Failed> {
        let folder = self.folder(self.root, OPENS)?;
        let ending = ending.as_str();
        if self.look(folder, ending)?.is_some() {
            self.remove(folder, ending)?;
        }
        let Some(id) = id else { return Ok(()) };
        let file = self.create(folder, ending, protocol::KIND_FILE)?;
        self.write(file, 0, id.as_bytes())
    }

    /// The icon of an id from [`Self::next`], as it is in the program's file, in memory, and how long it is.
    #[inline(never)]
    pub(super) fn icon(&self, id: &str, most: u64) -> Result<(OwnedHandle, u64), Failed> {
        let gone = || Failed::File(protocol::ERR_NOT_FOUND);
        let (program, path) = shortcut_of(id)?;
        let drive = text(format_args!("{program}/{DATA}/{PREFIX}/{DRIVE}"))?;
        let drive = self.walk(self.root, drive.as_str())?.ok_or_else(gone)?;
        let link = self.walk(drive.node, path)?.ok_or_else(gone)?;
        let place = self.place(link.node)?.ok_or_else(gone)?;
        let file = self.walk_as_windows(drive.node, place.path())?;
        let mut file = self.file(file.ok_or_else(gone)?.node);
        let icon = windows_icon::icon(&mut file, place.index).ok_or_else(gone)?;
        let len = icon.end - icon.start;
        if len == 0 || len > most {
            return Err(Failed::File(protocol::ERR_TOO_LARGE));
        }
        let object = mem_create(len.div_ceil(linux_image::PAGE))?;
        let mut map = Mapping::object(object.handle(), ICON_AT, true)?;
        let out = map.bytes_mut().get_mut(..len as usize);
        let mut at = icon.start;
        for part in out.ok_or(Error::InvalidArgument)?.chunks_mut(PIECE) {
            if self.read(file.node, at, part)? != part.len() {
                return Err(gone());
            }
            at += part.len() as u64;
        }
        drop(map);
        Ok((object, len))
    }

    fn file(&self, node: u64) -> File<'_> {
        File {
            programs: self,
            node,
            begins: 0,
            len: 0,
            bytes: [0; _],
        }
    }

    /// Whether the windows of the program, or of what is on its `C:`, need an X server ([`needs_x11`]). Wine has one kind of window for
    /// all that is on a `C:`.
    #[inline(never)]
    pub(super) fn needs_x11(&self, program: &str) -> Result<bool, Failed> {
        if let Some(about) = self.about(program)? {
            // After the hash.
            let mut said = [0; HASH + 1 + 255];
            let len = self.head(about, &mut said)?;
            let name = said[..len].get(HASH + 1..).unwrap_or_default();
            if core::str::from_utf8(name).is_ok_and(|name| needs_x11(name.trim_end())) {
                return Ok(true);
            }
        }
        let drive = text(format_args!("{program}/{DATA}/{PREFIX}/{DRIVE}"))?;
        let Some(drive) = self.walk(self.root, drive.as_str())? else {
            return Ok(false);
        };
        for path in NEED_X11 {
            if self.walk_as_windows(drive.node, path)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What the program runs in, if that is decided.
    #[inline(never)]
    pub(super) fn engine(&self, program: &str) -> Result<Option<Engine>, Failed> {
        let path = text(format_args!("{program}/{ENGINE}"))?;
        let Some(file) = self.walk(self.root, path.as_str())? else {
            return Ok(None);
        };
        let mut number = [0];
        self.head(file.node, &mut number)?;
        let all = [Engine::Wine, Engine::Proton];
        Ok(all.into_iter().find(|engine| *engine as u8 == number[0]))
    }

    /// From now on the program runs in it.
    #[inline(never)]
    pub(super) fn set_engine(&self, program: &str, engine: Engine) -> Result<(), Failed> {
        let folder = self.look(self.root, program)?;
        let folder = folder.ok_or(Failed::File(protocol::ERR_NOT_FOUND))?.node;
        let file = match self.look(folder, ENGINE)? {
            Some(file) => file.node,
            None => self.create(folder, ENGINE, protocol::KIND_FILE)?,
        };
        self.write(file, 0, &[engine as u8])
    }

    /// Whether the program at `path` in the `C:` of `program` draws with Direct3D: it, or a library beside it that it names. Many games
    /// are a small program and one large library. Those made with Unity are known by their folder.
    #[inline(never)]
    pub(super) fn has_direct3d(&self, program: &str, path: &str) -> Result<bool, Failed> {
        let drive = text(format_args!("{program}/{DATA}/{PREFIX}/{DRIVE}"))?;
        let Some(drive) = self.walk(self.root, drive.as_str())? else {
            return Ok(false);
        };
        let target = match is_shortcut(path) {
            true => match self.walk(drive.node, path)? {
                Some(link) => match self.target(link.node)? {
                    Some(target) => text(format_args!("{}", target.path()))?,
                    None => return Ok(false),
                },
                None => return Ok(false),
            },
            false => text(format_args!("{path}"))?,
        };
        let Some(file) = self.walk_as_windows(drive.node, target.as_str())? else {
            return Ok(false);
        };
        let (folder, name) = match target.as_str().rsplit_once('/') {
            Some((folder, name)) => (self.walk_as_windows(drive.node, folder)?, name),
            None => (Some(drive), target.as_str()),
        };
        if let Some(folder) = &folder
            && self.is_unity(folder.node, name)?
        {
            return Ok(true);
        }
        let beside = |name: &str| {
            let file = self.walk_as_windows(folder.as_ref()?.node, name).ok()??;
            self.names_direct3d(file.node, |_| false)
        };
        // One that cannot be read has none that is known.
        let found = self.names_direct3d(file.node, |name| beside(name).unwrap_or(false));
        Ok(found.unwrap_or(false))
    }

    /// Whether the program `name` in `folder` is a game made with Unity.
    #[inline(never)]
    fn is_unity(&self, folder: u64, name: &str) -> Result<bool, Failed> {
        let Some(name) = unity_name(name) else {
            return Ok(false);
        };
        let data = text(format_args!("{name}_Data"))?;
        let Some(data) = self.walk_as_windows(folder, data.as_str())? else {
            return Ok(false);
        };
        if data.kind != protocol::KIND_DIR {
            return Ok(false);
        }
        for file in UNITY {
            if self.look(data.node, file)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether the file names Direct3D, or a library that `other` says yes to.
    #[inline(never)]
    fn names_direct3d(&self, node: u64, other: impl Fn(&str) -> bool) -> Option<bool> {
        let mut file = self.file(node);
        libraries(&mut file, |name| is_direct3d(name) || other(name))
    }

    /// Which program the shortcut starts.
    #[inline(never)]
    fn target(&self, link: u64) -> Result<Option<windows_icon::Place>, Failed> {
        let mut bytes = [0; PIECE];
        let len = self.head(link, &mut bytes)?;
        Ok(windows_icon::program(&bytes[..len]))
    }

    /// Where the shortcut has its icon. Its own function, so that the shortcut is not on the stack for longer.
    #[inline(never)]
    fn place(&self, link: u64) -> Result<Option<windows_icon::Place>, Failed> {
        // They have some hundred bytes. What comes last is not looked at.
        let mut bytes = [0; PIECE];
        let len = self.head(link, &mut bytes)?;
        Ok(windows_icon::place(&bytes[..len]))
    }

    /// The program, and the line that starts it, of an id from [`Self::next`].
    /// Also of one that [`own_file`] gave.
    pub(super) fn installed(&self, id: &str) -> Result<(Arguments, Arguments), Failed> {
        let gone = || Failed::File(protocol::ERR_NOT_FOUND);
        let (program, path) = shortcut_of(id)?;
        let place = text(format_args!("{program}/{DATA}/{PREFIX}/{DRIVE}/{path}"))?;
        self.walk(self.root, place.as_str())?.ok_or_else(gone)?;
        Ok((
            text(format_args!("{program}"))?,
            line(format_args!("{path}"))?,
        ))
    }
}

/// Whether there is a program with this id.
#[inline(never)]
pub(super) fn is_there(tfs: Handle, id: &str) -> Result<bool, Failed> {
    let programs = Programs::open(tfs)?;
    let program = id.strip_prefix(WINDOWS).unwrap_or_default();
    Ok(programs.look(programs.root, program)?.is_some())
}

/// Remove a part of the files of the programs that were removed. `true`: there are no more.
#[inline(never)]
pub(super) fn clear_removed(tfs: Handle) -> Result<bool, Failed> {
    let programs = Programs::open(tfs)?;
    let Some(old) = programs.look(programs.root, OLD)? else {
        return Ok(true);
    };
    let Some((_, name)) = programs.at(old.node, 0)? else {
        programs.remove(programs.root, OLD)?;
        return Ok(true);
    };
    clear(
        tfs,
        text(format_args!("{FOLDER}/{OLD}/{}", name.as_str()))?.as_str(),
    )?;
    Ok(false)
}

/// The id with which the program starts again without the file that it came as: what it runs in is to be chosen first. `line`: as
/// from [`Programs::bring`].
pub(super) fn own_file(program: &str, line: &str) -> Result<Arguments, Failed> {
    text(format_args!("{WINDOWS}{program}/{}", path_in(line)))
}

/// The path in the `C:` that is in a line from [`line`].
pub(super) fn path_in(line: &str) -> &str {
    let mut names = line.trim_end().splitn(5, '/');
    names.nth(4).unwrap_or_default()
}

/// The program in an id from [`Programs::next`], and the shortcut's path in its `C:`.
fn shortcut_of(id: &str) -> Result<(&str, &str), Failed> {
    let parts = id.strip_prefix(WINDOWS).and_then(|id| id.split_once('/'));
    let is_own = |path: &str| {
        let file = path
            .strip_prefix(DOWNLOADS)
            .and_then(|rest| rest.strip_prefix('/'));
        file.is_some_and(|name| !name.contains(['/', '\\', '\n']) && name != "..")
    };
    let parts = parts
        .filter(|(program, path)| !program.starts_with('.') && (is_shortcut(path) || is_own(path)));
    parts.ok_or(Failed::File(protocol::ERR_NOT_FOUND))
}

fn file_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// What the user knows a shortcut by.
fn name_of(path: &str) -> Option<Name> {
    let name = file_of(path);
    Name::clean(name.rsplit_once('.').map_or(name, |(name, _)| name))
}

/// A file of a program that is read in many places, a few bytes in each. It keeps the last part that it read.
struct File<'a> {
    programs: &'a Programs,
    node: u64,
    begins: u64,
    len: usize,
    bytes: [u8; 1024],
}

impl windows_icon::Read for File<'_> {
    fn read(&mut self, at: u64, out: &mut [u8]) -> Option<()> {
        let kept = at.checked_sub(self.begins).map(|at| at as usize);
        let has = kept.is_some_and(|at| at <= self.len && out.len() <= self.len - at);
        if !has {
            self.len = 0;
            self.len = self.programs.read(self.node, at, &mut self.bytes).ok()?;
            self.begins = at;
        }
        let from = (at - self.begins) as usize;
        out.copy_from_slice(self.bytes[..self.len].get(from..)?.get(..out.len())?);
        Some(())
    }
}

/// What the runtime reads to start the file at `path` in the `C:`.
fn line(path: core::fmt::Arguments<'_>) -> Result<Arguments, Failed> {
    text(format_args!("/{HOME}/{PREFIX}/{DRIVE}/{path}\n"))
}

fn entry(meta: &[u8; protocol::META_SIZE]) -> Entry {
    let node = meta.first_chunk().copied().unwrap_or_default();
    Entry {
        node: u64::from_le_bytes(node),
        kind: meta[30],
    }
}

/// A part of the file that the user chose: how long the file is, and how much of it was read.
#[inline(never)]
fn read(file: Handle, at: u64, out: &mut [u8]) -> Result<(u64, usize), Failed> {
    let mut buf = [0; MAX_MESSAGE];
    let (reply, _) = ask(file, &mut buf, protocol::READ_AT, [&at.to_le_bytes(), &[]])?;
    let (size, data) = reply.split_first_chunk().ok_or(Error::InvalidArgument)?;
    let size = u64::from_le_bytes(*size);
    let len = data.len().min(out.len());
    out[..len].copy_from_slice(&data[..len]);
    // Somebody writes to the file meanwhile.
    if len == 0 && at < size {
        return Err(Failed::File(protocol::ERR_BUSY));
    }
    Ok((size, len))
}

/// SHA-256 of the file, in hexadecimal digits.
#[inline(never)]
fn hash(file: Handle) -> Result<[u8; HASH], Failed> {
    let mut sum = Sha256::new();
    let mut at = 0;
    loop {
        let mut data = [0; PIECE];
        let (size, len) = read(file, at, &mut data)?;
        sum.update(&data[..len]);
        at += len as u64;
        if at >= size {
            break;
        }
    }
    let mut out = [0; HASH];
    for (pair, byte) in out.as_chunks_mut::<2>().0.iter_mut().zip(sum.finalize()) {
        let digit = |half: u8| b"0123456789abcdef"[usize::from(half)];
        *pair = [digit(byte >> 4), digit(byte & 15)];
    }
    Ok(out)
}

/// Nothing here allocates, but `sha2` is built with the features that other programs want of it, one of which is `alloc`. This
/// refuses everything, so an allocation would stop the program.
struct NoHeap;

// SAFETY: `alloc` never returns memory, so no block can be misused; `dealloc` is never called with a pointer from here.
unsafe impl core::alloc::GlobalAlloc for NoHeap {
    unsafe fn alloc(&self, _: core::alloc::Layout) -> *mut u8 {
        core::ptr::null_mut()
    }
    unsafe fn dealloc(&self, _: *mut u8, _: core::alloc::Layout) {}
}

#[global_allocator]
static HEAP: NoHeap = NoHeap;
