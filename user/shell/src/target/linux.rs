// SPDX-License-Identifier: MIT OR Apache-2.0
//! `linux [--home] [--listen] <program> [arguments]`: run a program that was made for Linux (ADR-0017), a boot module or,
//! with a path (from `/`, or `./program` from the shell's folder), a file. A file in the folder that Linux programs see is started by the runtime
//! (`linux_image::starter`), so it can be large, a script or a link.
//!
//! The process starts from a bundle of `linux-runtime` and the program (`linux-image`), and gets the
//! same bundle to read as the capability `program`, for the parts that are not code. It also gets a
//! page in which this shell puts what the user types (`input`), and the folder [`FOLDER`], which is its `/`
//! (`files`). It gets nothing else: no other file of the user's can be reached from there, also not
//! through a symbolic link. The network is the exception (`net`): the program reaches the internet, and the home
//! network only with `--home`. Others can connect to it only with `--listen` (ADR-0053).
//!
//! What the program shares with others that it starts is in a service of its own, a second process of
//! `linux-runtime`. It hears of what is typed first, and wakes the programs. It ends after the first program,
//! and the others with it.
//!
//! The shell is the keyboard side of the program's terminal: it shows what is typed and hands over whole
//! lines, or each key at once if the program wants that (`Mode`). The program writes to the console itself.

use super::apps::Asks;
use super::launch::program_and_args;
use super::{CHILD, DIM, NORMAL, PENDING, RED, Shell, app_rights};
use crate::line::{LINE_MAX, Line, Typing, key_bytes, keys, type_to_program};
use crate::text::Msg;
use core::fmt::{self, Write};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{
    Deadline, Endpoint, Error, Handle, KILL_ON_CLOSE, LINUX, Message, Notification, OwnedHandle,
    SpawnGrant, clock_get, flags, launch, mem_create, mem_map, mem_map_object, mem_unmap,
    process_bind, process_kill, process_label, process_spawn, process_spawn_as, process_status,
    random_fill, rights, window,
};
use linux_image::input::{Input, KEYS, Mode, Writer};
use linux_image::places::{self, GRANTS};
use linux_image::starter::{STARTER, can_start};
use linux_image::{Bundle, BundleError, PAGE, bundle, needs_loader, x_server};
use toren_gui_proto::installed::Colours;
use toren_gui_proto::installed::rights as installed;
use toren_gui_proto::windows::{MAX_ENCODED, Request};
use toren_net::{change, has_tried_home, limit, protocol as np};
use toren_settings::{Palette, Zone};

#[path = "../../../tfs-protocol.rs"]
#[allow(dead_code)] // Only reading is needed.
pub(super) mod protocol;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// Lets the program reach the home network too.
const HOME: &str = "--home";
/// Lets others connect to the program.
const LISTEN: &str = "--listen";
const RUNTIME: &str = "linux-runtime";
/// What Linux programs see as `/`.
const FOLDER: &str = "/linux";
/// Offsets in the mapping window, further apart than the largest memory object.
const RUNTIME_AT: u64 = 0x10_0000_0000;
const PROGRAM_AT: u64 = 0x11_0000_0000;
const BUNDLE_AT: u64 = 0x12_0000_0000;
const HEADER_AT: u64 = 0x13_0000_0000;
const INPUT_AT: u64 = 0x14_0000_0000;
/// The longest that the file service may take for an answer.
const FILE_TIME: u64 = 10_000_000_000;
/// The longest that the desktop may take for an answer. It does not answer under Ctrl+Alt+Del.
const DESKTOP_TIME: u64 = 1_000_000_000;
/// How soon to look again whether the program has read, when no more fits.
const FULL_TIME: u64 = 50_000_000;
/// How often programs get to know how much memory is left.
pub(super) const MEMORY_TIME: u64 = 1_000_000_000;
/// The longest arguments for the runtime, as long as a line can be, five numbers, the time zone and the colours.
const ARGUMENTS: usize = LINE_MAX + 176;

pub(super) enum Failed {
    Toren(Error),
    Program(BundleError),
    /// The file service's error number.
    File(u32),
    /// It needs libraries, and no runtime with them is installed.
    Libraries,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Failed::Toren(e) => return write!(f, "{e:?}"),
            Failed::Program(BundleError::Invalid) => "not a program for Linux on x86-64",
            Failed::Program(BundleError::Address) => "it needs addresses that are not free",
            Failed::Program(BundleError::Segments) => "it has too many parts",
            Failed::File(code) => protocol::error_text(*code),
            Failed::Libraries => "it needs libraries that are not installed",
        })
    }
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        Failed::Toren(e)
    }
}

/// Mapped pages of this process, until this is dropped.
pub(super) struct Mapping {
    at: u64,
    len: u64,
}

impl Mapping {
    pub(super) fn object(object: Handle, offset: u64, writable: bool) -> Result<Mapping, Error> {
        let at = window(offset);
        // SAFETY: each place in the window has one use in this program, one command at a time, and they
        // are further apart than an object is long.
        let pages = unsafe { mem_map_object(object, at, writable)? };
        let len = pages.checked_mul(PAGE).ok_or(Error::InvalidArgument)?;
        Ok(Mapping { at, len })
    }

    fn page(offset: u64) -> Result<Mapping, Error> {
        let at = window(offset);
        // SAFETY: as above.
        unsafe { mem_map(at, PAGE, 1)? };
        Ok(Mapping { at, len: PAGE })
    }

    pub(super) fn bytes(&self, len: u64) -> Result<&[u8], Error> {
        if len > self.len {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: mapped as long as `self`, and only `bytes_mut` writes to it. The kernel made the
        // object for this process, and nobody else has it (yet, or any more).
        Ok(unsafe { core::slice::from_raw_parts(self.at as *const u8, len as usize) })
    }

    /// Of a writable mapping.
    pub(super) fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and `self` is borrowed for writing.
        unsafe { core::slice::from_raw_parts_mut(self.at as *mut u8, self.len as usize) }
    }
}

/// A folder of the program's files.
pub(super) struct Folder {
    /// Where the program sees it, in the first folder, which is `/` and has no name.
    pub name: &'static str,
    pub handle: OwnedHandle,
    pub root: u64,
    pub to_read: bool,
}

/// What to start.
pub(super) struct Program<'a> {
    /// The program's own name for its file.
    pub name: &'a str,
    pub args: &'a str,
    /// The first process's file, and how long it is.
    pub file: (OwnedHandle, u64),
    /// At most [`places::MOST`].
    /// The first ones are there.
    pub folders: &'a [Option<Folder>],
    /// What the program may do in the network at first (`np::rights`). It can be more or less while it runs, unless it is `None`:
    /// nothing, and that stays.
    pub reach: Option<u64>,
    /// The same for sound: whether it is heard.
    pub plays: Option<bool>,
    /// Opens the folder with all of the user's files, which is one of `folders`.
    pub home: Option<Home>,
    /// It may draw with the graphics card, if there is one and it has windows.
    pub draws: bool,
    /// `None`: this shell asks the desktop, if it is in a terminal window.
    pub desktop: Option<Desktop<'a>>,
}

/// What a program that the desktop starts gets from it.
#[derive(Clone, Copy)]
pub(super) struct Desktop<'a> {
    /// The program's own way to ask for windows. `None`: it has none.
    pub windows: Option<Handle>,
    /// The keyboard layout's name.
    pub layout: &'a str,
    /// The user's language.
    pub language: &'a str,
    /// The user's time zone.
    pub zone: Zone,
    /// Of the user's theme, for programs that take them.
    pub colours: Colours,
    /// The system's font, to read.
    pub font: Option<Handle>,
    /// Whether the program's windows need an X server (ADR-0077).
    pub x11: bool,
}

/// All of the user's files as an app sees them, which are closed at first: the file service, and the key that opens them there.
#[derive(Clone, Copy)]
pub(super) struct Home(pub Handle, pub [u8; 16]);

impl Home {
    #[inline(never)]
    pub(super) fn open(&self, is_open: bool) -> Result<(), Failed> {
        let mut buf = [0; MAX_MESSAGE];
        let request = [&self.1[..], &[u8::from(is_open)]];
        ask(self.0, &mut buf, protocol::OPEN_HOME, request).map(drop)
    }
}

/// Both end when this is dropped.
pub(super) struct Programs {
    first: OwnedHandle,
    _service: OwnedHandle,
    home: Option<Home>,
    // Last, when nobody can use them any more.
    net: Reach,
    sound: Sound,
}

/// What programs may do in the network: the network service, and the badge that it knows them by. They have nothing until it is
/// told otherwise, and nothing again when this is dropped.
struct Reach(Option<(Endpoint, u64)>);

impl Reach {
    /// [`np::rights`].
    fn set(&self, rights: u64) -> Result<(), Failed> {
        let Some((service, badge)) = self.0 else {
            return Ok(());
        };
        change(service, badge, rights).map_err(|_| Error::PeerDead.into())
    }
}

impl Drop for Reach {
    fn drop(&mut self) {
        let _ = self.set(0);
    }
}

/// The same for the sound service, where they are heard until it is told otherwise.
struct Sound(Option<(Endpoint, u64)>);

impl Sound {
    fn set(&self, heard: bool) -> Result<(), Failed> {
        let Some((service, badge)) = self.0 else {
            return Ok(());
        };
        toren_sound::silence(service, badge, !heard).map_err(|_| Error::PeerDead.into())
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        let _ = self.set(true);
    }
}

/// What an app with these rights may do in the network (`np::rights`).
pub(super) fn reach(has: u8, asks: bool) -> u64 {
    let part = |own, right| if has & own != 0 { right } else { 0 };
    let known =
        part(installed::INTERNET, np::rights::CONNECT) | part(installed::HOME, np::rights::LOCAL);
    known | if asks { np::rights::ASK } else { 0 }
}

impl Programs {
    /// From now on they may do what is in `has`, of what they asked for.
    /// `asks`: the desktop asks the user when they try to reach the home network ([`Self::have_tried_home`]).
    pub(super) fn set_rights(&self, has: u8, asks: bool) -> Result<(), Failed> {
        let net = self.net.set(reach(has, asks));
        let sound = self.sound.set(has & installed::SOUND != 0);
        let files = self
            .home
            .map_or(Ok(()), |home| home.open(has & installed::FILES != 0));
        net.and(sound).and(files)
    }

    /// They have tried to, and wait for the user. `true` only once.
    pub(super) fn have_tried_home(&self) -> bool {
        self.net
            .0
            .is_some_and(|(service, badge)| has_tried_home(service, badge) == Ok(true))
    }

    /// The first process, with which the program ends.
    pub(super) fn first(&self) -> Handle {
        self.first.handle()
    }
}

/// The page that the program reads what the user types from.
pub(super) struct Keyboard {
    object: OwnedHandle,
    map: Mapping,
    /// Wakes the programs' service.
    wake: OwnedHandle,
    writer: Writer,
    /// Not finished yet.
    line: Line,
}

impl Keyboard {
    /// `memory` is what the programs are told ([`Shell::memory_for_programs`]), which they can ask for at once, and `processors` how
    /// many of them the machine has.
    pub(super) fn new(memory: [u64; 2], processors: u32) -> Result<Keyboard, Error> {
        let object = mem_create(1)?;
        let mut keyboard = Keyboard {
            map: Mapping::object(object.handle(), INPUT_AT, true)?,
            object,
            wake: Notification::create()?,
            writer: Writer::default(),
            line: Line::EMPTY,
        };
        keyboard.set_memory(memory);
        keyboard.parts().0.set_processors(processors);
        Ok(keyboard)
    }

    fn parts(&mut self) -> (&Input, &mut Writer) {
        // SAFETY: the page is zeroed, mapped as long as `self`, and has room for an `Input`, whose
        // fields can all be changed by others.
        (unsafe { &*(self.map.at as *const Input) }, &mut self.writer)
    }

    /// As [`Input::set_app`].
    pub(super) fn set_app(&self, id: &str) {
        // SAFETY: as in `parts`.
        unsafe { &*(self.map.at as *const Input) }.set_app(id);
    }

    /// As [`Input::set_downloads`].
    pub(super) fn set_downloads(&self, name: &str) {
        // SAFETY: as in `parts`.
        unsafe { &*(self.map.at as *const Input) }.set_downloads(name);
    }

    /// As [`Input::give_document`].
    pub(super) fn give_document(&self, id: &str, path: &str) -> bool {
        // SAFETY: as in `parts`.
        unsafe { &*(self.map.at as *const Input) }.give_document(id, path)
    }

    /// Nobody types to the program.
    pub(super) fn end(&mut self) {
        let (input, writer) = self.parts();
        writer.end(input);
    }

    /// For programs that a user does not type to.
    pub(super) fn into_input(self) -> ProgramInput {
        ProgramInput {
            page: self.object,
            wake: self.wake,
            writer: self.writer,
        }
    }

    /// One line for the program, with its line feed.
    pub(super) fn say(&mut self, line: &str) {
        let (input, writer) = self.parts();
        writer.write(input, line.as_bytes());
    }

    fn mode(&mut self) -> Mode {
        self.parts().0.mode()
    }

    /// Tell the programs about the machine's memory.
    fn set_memory(&mut self, memory: [u64; 2]) {
        self.parts().0.set_memory(memory);
    }

    /// Hand over one key, after what was typed before the program wanted that.
    fn send_key(&mut self, bytes: &[u8]) {
        if !self.line.is_empty() {
            self.send(false);
        }
        let (input, writer) = self.parts();
        writer.write(input, bytes);
        let _ = Notification(self.wake.handle()).signal(KEYS);
    }

    /// Whether the longest line fits.
    fn has_room(&mut self) -> bool {
        let (input, writer) = self.parts();
        writer.room(input) > LINE_MAX
    }

    /// Hand over the line, with a line feed or, if it is empty, as the end of the input.
    fn send(&mut self, line_feed: bool) {
        let line = core::mem::replace(&mut self.line, Line::EMPTY);
        let (input, writer) = self.parts();
        if line_feed || !line.is_empty() {
            writer.write(input, line.as_str().as_bytes());
        } else {
            writer.end(input);
        }
        if line_feed {
            writer.write(input, b"\n");
        }
        let _ = Notification(self.wake.handle()).signal(KEYS);
    }
}

/// A [`Keyboard`] without a user, mapped only while something is written.
pub(super) struct ProgramInput {
    page: OwnedHandle,
    wake: OwnedHandle,
    writer: Writer,
}

impl ProgramInput {
    /// As [`Keyboard::set_memory`].
    pub(super) fn tell_memory(&self, memory: [u64; 2]) -> Result<(), Error> {
        let map = Mapping::object(self.page.handle(), INPUT_AT, true)?;
        // SAFETY: as in `Keyboard::parts`; `map` lives to the end of this function.
        unsafe { &*(map.at as *const Input) }.set_memory(memory);
        Ok(())
    }

    /// As [`Input::give_document`], while the app runs.
    pub(super) fn give_document(&self, id: &str, path: &str) -> Result<bool, Error> {
        let map = Mapping::object(self.page.handle(), INPUT_AT, true)?;
        // SAFETY: as above.
        let is_given = unsafe { &*(map.at as *const Input) }.give_document(id, path);
        Notification(self.wake.handle()).signal(KEYS)?;
        Ok(is_given)
    }

    /// As [`Keyboard::say`], while the program runs. `false`: it has not read the last ones, and there is no room.
    pub(super) fn say(&mut self, line: &str) -> Result<bool, Error> {
        let map = Mapping::object(self.page.handle(), INPUT_AT, true)?;
        // SAFETY: as above.
        let input = unsafe { &*(map.at as *const Input) };
        let fits = self.writer.write(input, line.as_bytes());
        Notification(self.wake.handle()).signal(KEYS)?;
        Ok(fits)
    }
}

/// Ask the file service. Returns what it answers with, if that is not an error.
pub(super) fn ask<'a>(
    tfs: Handle,
    buf: &'a mut [u8; MAX_MESSAGE],
    op: u32,
    parts: [&[u8]; 2],
) -> Result<(&'a [u8], Option<OwnedHandle>), Failed> {
    let len = parts[0].len() + parts[1].len();
    let size = protocol::encode(buf, op, len).map_err(|_| Error::InvalidArgument)?;
    let request = buf[HEADER_SIZE..size].split_at_mut(parts[0].len());
    request.0.copy_from_slice(parts[0]);
    request.1.copy_from_slice(parts[1]);
    let mut message = Message::new(buf)?;
    message.set_len(size)?;
    let deadline = clock_get()?.saturating_add(FILE_TIME);
    Endpoint(tfs).call(&mut message, Deadline::At(deadline))?;
    let mut capability = None;
    for handle in message.caps() {
        capability = Some(OwnedHandle::from_received(handle));
    }
    let len = message.bytes().len();
    let reply = protocol::decode(&buf[..len]).map_err(|_| Error::InvalidArgument)?;
    if reply.op != op {
        let code = reply.payload.first_chunk().map(|c| u32::from_le_bytes(*c));
        return Err(Failed::File(code.unwrap_or(protocol::ERR_INTERNAL)));
    }
    Ok((reply.payload, capability))
}

/// Whether there is a folder at `path` that this shell may look into, or why not. Its own function, as
/// [`read_file`].
#[inline(never)]
pub(super) fn check_folder(tfs: Handle, path: &str) -> Result<(), &'static str> {
    let mut buf = [0; MAX_MESSAGE];
    match ask(tfs, &mut buf, protocol::LIST, [&[0; 4], path.as_bytes()]) {
        Ok(_) => Ok(()),
        Err(Failed::File(code)) => Err(protocol::error_text(code)),
        Err(_) => Err("the file service does not answer"),
    }
}

/// Make the folder at `path` if it is not there. Its own function, as [`read_file`].
#[inline(never)]
pub(super) fn make_folder(tfs: Handle, path: &str) -> Result<(), Failed> {
    let mut buf = [0; MAX_MESSAGE];
    match ask(tfs, &mut buf, protocol::MKDIR, [path.as_bytes(), &[]]) {
        Ok(_) | Err(Failed::File(protocol::ERR_EXISTS)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// The folder at `path`, made if it is not there, and its object number.
pub(super) fn open_folder(tfs: Handle, path: &str) -> Result<(OwnedHandle, u64), Failed> {
    make_folder(tfs, path)?;
    open_tree(tfs, path, false)
}

/// The folder at `path`, for whoever gets it to change, or only to read. Its own function, as [`read_file`].
#[inline(never)]
pub(super) fn open_tree(
    tfs: Handle,
    path: &str,
    to_read: bool,
) -> Result<(OwnedHandle, u64), Failed> {
    let op = match to_read {
        true => protocol::TREE_TO_READ,
        false => protocol::TREE,
    };
    open(tfs, op, [path.as_bytes(), &[]])
}

#[inline(never)]
fn open(tfs: Handle, op: u32, parts: [&[u8]; 2]) -> Result<(OwnedHandle, u64), Failed> {
    let mut buf = [0; MAX_MESSAGE];
    let (reply, folder) = ask(tfs, &mut buf, op, parts)?;
    let node = reply.first_chunk().ok_or(Error::InvalidArgument)?;
    let folder = folder.ok_or(Error::InvalidArgument)?;
    Ok((folder, u64::from_le_bytes(*node)))
}

/// As [`open_tree`], for the app that has the folder `app`: what it reads is there the next time, and no other app finds out.
#[inline(never)]
pub(super) fn open_for_app(
    tfs: Handle,
    app: &str,
    path: &str,
    to_read: bool,
) -> Result<(OwnedHandle, u64), Failed> {
    let mut head = [0; 1 + u8::MAX as usize + 1];
    let Ok(len) = u8::try_from(app.len()) else {
        return open_tree(tfs, path, to_read);
    };
    let end = 1 + app.len();
    head[0] = len;
    head[1..end].copy_from_slice(app.as_bytes());
    head[end] = to_read.into();
    open(
        tfs,
        protocol::TREE_FOR_APP,
        [&head[..=end], path.as_bytes()],
    )
}

/// Read a whole file from the file service into a new memory object. `most`: how long it may be.
pub(super) fn read_file(tfs: Handle, path: &str, most: u64) -> Result<(OwnedHandle, u64), Failed> {
    read_whole(tfs, protocol::READ, path, most)
}

/// As [`read_file`], for a file that somebody else gave this process.
pub(super) fn read_given(file: Handle, most: u64) -> Result<(OwnedHandle, u64), Failed> {
    read_whole(file, protocol::READ_AT, "", most)
}

/// Its own function, so that the message is not on the stack while the program starts.
#[inline(never)]
fn read_whole(from: Handle, op: u32, path: &str, most: u64) -> Result<(OwnedHandle, u64), Failed> {
    let mut file: Option<(OwnedHandle, Mapping, u64)> = None;
    let mut at = 0;
    loop {
        let mut buf = [0; MAX_MESSAGE];
        let offset = u64::to_le_bytes(at);
        let request = [&offset[..], path.as_bytes()];
        let (reply, _) = ask(from, &mut buf, op, request)?;
        let (size, data) = reply.split_first_chunk().ok_or(Error::InvalidArgument)?;
        let size = u64::from_le_bytes(*size);
        if file.is_none() {
            if size > most {
                return Err(Failed::File(protocol::ERR_TOO_LARGE));
            }
            let object = mem_create(size.div_ceil(PAGE).max(1))?;
            let map = Mapping::object(object.handle(), PROGRAM_AT, true)?;
            file = Some((object, map, size));
        }
        let Some((_, map, first_size)) = &mut file else {
            return Err(Failed::File(protocol::ERR_INTERNAL));
        };
        let room = map.bytes_mut().get_mut(at as usize..);
        let room = room.and_then(|r| r.get_mut(..data.len()));
        // Somebody writes to the file meanwhile.
        if size != *first_size || (data.is_empty() && at < size) {
            return Err(Failed::File(protocol::ERR_BUSY));
        }
        room.ok_or(Error::InvalidArgument)?.copy_from_slice(data);
        at += data.len() as u64;
        if at >= size {
            break;
        }
    }
    let (object, _, size) = file.ok_or(Error::InvalidArgument)?;
    Ok((object, size))
}

/// Whether the program needs a loader and libraries from the disk.
pub(super) fn needs_libraries((file, len): (Handle, u64)) -> Result<bool, Failed> {
    let map = Mapping::object(file, PROGRAM_AT, false)?;
    needs_loader(map.bytes(len)?).ok_or(Failed::Program(BundleError::Invalid))
}

/// The first program for a file that Linux programs can see: it starts that file. What is not there or is no program is
/// found here, so that the user hears which it is. Its own function, as [`read_file`].
#[inline(never)]
pub(super) fn starter(tfs: Handle, path: &str) -> Result<(OwnedHandle, u64), Failed> {
    let mut buf = [0; MAX_MESSAGE];
    match ask(tfs, &mut buf, protocol::READ, [&[0; 8], path.as_bytes()]) {
        Ok((reply, _)) => {
            let (_, head) = reply
                .split_first_chunk::<8>()
                .ok_or(Error::InvalidArgument)?;
            if !can_start(head) {
                return Err(Failed::Program(BundleError::Invalid));
            }
        }
        // Only Linux programs know where it leads.
        Err(Failed::File(protocol::ERR_IS_A_LINK)) => {}
        Err(e) => return Err(e),
    }
    let object = mem_create(1)?;
    let mut map = Mapping::object(object.handle(), PROGRAM_AT, true)?;
    let room = map.bytes_mut().first_chunk_mut();
    *room.ok_or(Error::InvalidArgument)? = STARTER;
    Ok((object, STARTER.len() as u64))
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the references to it cannot live longer than `self`.
        let _ = unsafe { mem_unmap(self.at, self.len) };
    }
}

/// A fixed buffer for the arguments.
pub(super) struct Arguments {
    bytes: [u8; ARGUMENTS],
    len: usize,
}

impl Arguments {
    pub(super) const EMPTY: Arguments = Arguments {
        bytes: [0; ARGUMENTS],
        len: 0,
    };

    pub(super) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

impl Write for Arguments {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        room.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// What a process gets. Every list here is shorter than this.
struct Grants<'a> {
    list: [SpawnGrant<'a>; 16],
    len: usize,
}

impl<'a> Grants<'a> {
    fn new<const N: usize>(first: [SpawnGrant<'a>; N]) -> Grants<'a> {
        let mut grants = Grants {
            list: [first[0]; 16],
            len: 0,
        };
        grants.add(first);
        grants
    }

    fn add(&mut self, more: impl IntoIterator<Item = SpawnGrant<'a>>) {
        for grant in more {
            self.list[self.len] = grant;
            self.len += 1;
        }
    }

    fn as_slice(&self) -> &[SpawnGrant<'a>] {
        &self.list[..self.len]
    }
}

/// Bundle the two files.
fn make_bundle(
    runtime: (Handle, u64),
    program: (Handle, u64),
) -> Result<(OwnedHandle, Bundle), Failed> {
    let mut random = [0; 16];
    random_fill(&mut random)?;
    let random = u128::from_le_bytes(random);
    let random = [random as u64, (random >> 64) as u64];

    let runtime_map = Mapping::object(runtime.0, RUNTIME_AT, false)?;
    let program_map = Mapping::object(program.0, PROGRAM_AT, false)?;
    let (runtime, program) = (runtime_map.bytes(runtime.1)?, program_map.bytes(program.1)?);
    let mut header = Mapping::page(HEADER_AT)?;
    let page = header.bytes_mut();
    let page = page.first_chunk_mut().ok_or(Error::InvalidArgument)?;
    let plan = bundle(runtime, program, random, page).map_err(Failed::Program)?;

    let object = mem_create(plan.len.div_ceil(PAGE))?;
    let mut out = Mapping::object(object.handle(), BUNDLE_AT, true)?;
    let parts: [(u64, &[u8]); 3] = [
        (0, page),
        (plan.runtime_at, runtime),
        (plan.program_at, program),
    ];
    for (at, data) in parts {
        let room = out.bytes_mut().get_mut(at as usize..);
        let room = room.and_then(|r| r.get_mut(..data.len()));
        room.ok_or(Error::InvalidArgument)?.copy_from_slice(data);
    }
    Ok((object, plan))
}

/// The two programs that are an app's own X server (`linux_image::x_server`), in one object. This image of Toren may have been built
/// without them.
#[inline(never)]
fn x_server(launcher: Handle) -> Result<OwnedHandle, Failed> {
    let mut end = x_server::HEAD;
    let mut parts = [[0; 2]; 2];
    let mut files = [None, None];
    for ((name, part), file) in x_server::NAMES.iter().zip(&mut parts).zip(&mut files) {
        let (image, len) = launch::image(launcher, name)?;
        *part = [end, len];
        *file = Some(image);
        end += len;
    }
    let object = mem_create(end.div_ceil(PAGE))?;
    let mut out = Mapping::object(object.handle(), BUNDLE_AT, true)?;
    out.bytes_mut()[..x_server::HEAD as usize].copy_from_slice(&x_server::head(parts));
    for (file, [at, len]) in files.iter().flatten().zip(parts) {
        let from = Mapping::object(file.handle(), PROGRAM_AT, false)?;
        out.bytes_mut()[at as usize..][..len as usize].copy_from_slice(from.bytes(len)?);
    }
    Ok(object)
}

/// This command's own way to ask the desktop for windows. The first of them gets the focus if the user has just typed
/// the command and does nothing else meanwhile (ADR-0055). `None`: it gets the shell's, and no focus.
fn start_command(windows: Handle, read: u64) -> Option<OwnedHandle> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage).ok()?;
    let len = Request::Start { read }.encode(message.buffer_mut()).ok()?;
    message.set_len(len).ok()?;
    let until = Deadline::At(clock_get().ok()?.checked_add(DESKTOP_TIME)?);
    Endpoint(windows).call(&mut message, until).ok()?;
    message.caps().map(OwnedHandle::from_received).next()
}

impl Shell {
    pub(super) fn linux(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let (mut name, mut rest) = program_and_args(args.trim());
        let mut reach = np::rights::CONNECT;
        while let Some(right) = match name {
            HOME => Some(np::rights::LOCAL),
            LISTEN => Some(np::rights::LISTEN),
            _ => None,
        } {
            reach |= right;
            (name, rest) = program_and_args(rest);
        }
        if name.is_empty() || name.starts_with('-') {
            let (usage, program) = (self.t(Msg::Usage), self.t(Msg::ArgLinux));
            out!(self, "{usage} linux {program}\n");
            return;
        }
        // `./program` and `bin/program` are files from here; a plain name is a boot module.
        let here = match name.contains('/') {
            true => self.folder.join(name),
            false => None,
        };
        let name = here.as_ref().map_or(name, |path| path.as_str());
        let names = [RUNTIME, name];
        let from_disk = name.starts_with('/');
        if !self.known(&programs, if from_disk { &names[..1] } else { &names }) {
            return;
        }
        let name = programs.find(name).unwrap_or(name);
        self.out.flush();
        let started = self
            .new_keyboard()
            .map_err(Failed::Toren)
            .and_then(|k| Ok((self.start_linux(launcher, name, rest, reach, &k)?, k)));
        match started {
            Ok((programs, keyboard)) => self.wait_linux(programs, keyboard, None),
            Err(e) => self.linux_failed(e),
        }
    }

    pub(super) fn linux_failed(&mut self, why: Failed) {
        let text = self.t(Msg::LinuxFailed);
        out!(self, "{RED}{text}: {why}{NORMAL}\n");
    }

    /// Hand the program what is typed until it ends. Ctrl+C ends it. `app`: its own folder and what it asks for, if the user can
    /// decide what it may do.
    pub(super) fn wait_linux(
        &mut self,
        programs: Programs,
        mut keyboard: Keyboard,
        app: Option<(&str, Asks)>,
    ) {
        let child = &programs.first;
        let bound = process_bind(child.handle(), Some((self.wake, CHILD)));
        if bound.is_err() {
            let _ = process_kill(child.handle());
        }
        let mut interrupted = false;
        let status = loop {
            if let Ok(Some(status)) = process_status(child.handle()) {
                break status;
            }
            while self.count > 0 && keyboard.has_room() {
                let key = self.next_key();
                self.typed(&mut keyboard, key);
            }
            self.out.flush();
            keyboard.set_memory(self.memory_for_programs());
            let longest = if self.count > 0 {
                FULL_TIME
            } else {
                MEMORY_TIME
            };
            let wait = clock_get().map_or(Deadline::Never, |now| {
                Deadline::At(now.saturating_add(longest))
            });
            let waited = self.wake.wait(wait);
            // The user decides at the desktop, whose worker knows only of its own programs.
            if waited.is_err()
                && self.count == 0
                && let (Some((own, asks)), Some(tfs)) = (app, self.tfs)
            {
                let has = app_rights::has(tfs, own, asks).unwrap_or(0);
                // Nobody can be asked here.
                let _ = programs.set_rights(has, false);
            }
            let interrupts = !keyboard.mode().no_interrupt;
            if self.read_keys_with(interrupts).1 {
                interrupted = true;
                let _ = process_kill(child.handle());
                out!(self, "{DIM}^C{NORMAL}\n");
            }
        };
        // With it all programs that are left.
        drop(programs);
        // Ctrl+C also cancels what was typed before it, as on Linux.
        if !interrupted {
            self.take_back(keyboard);
        }
        self.show_status(status);
    }

    fn typed(&mut self, keyboard: &mut Keyboard, key: u32) {
        let mode = keyboard.mode();
        if mode.raw {
            match (key, char::from_u32(key)) {
                _ if mode.silent => {}
                (keys::ENTER, _) => out!(self, "\n"),
                (_, Some(c)) => out!(self, "{c}"),
                _ => {}
            }
            self.out.flush();
            keyboard.send_key(key_bytes(key, mode.enter_return, &mut [0; 4]));
            return;
        }
        match type_to_program(&mut keyboard.line, key) {
            Typing::None => {}
            Typing::Echo(_) | Typing::Erase if mode.silent => {}
            Typing::Echo(c) => out!(self, "{c}"),
            Typing::Erase => out!(self, "\x08"),
            Typing::Line => {
                if !mode.silent {
                    out!(self, "\n");
                }
                // Before the program can answer.
                self.out.flush();
                keyboard.send(true);
            }
            Typing::Send => {
                // The program's output gets a line of its own, and what it got cannot be erased.
                if !keyboard.line.is_empty() && !mode.silent {
                    out!(self, "\n");
                    self.out.flush();
                }
                keyboard.send(false);
            }
        }
    }

    /// What the program did not read was meant for the shell, and comes before the keys that wait.
    fn take_back(&mut self, mut keyboard: Keyboard) {
        let mut text = [0; PENDING];
        let (input, writer) = keyboard.parts();
        let len = writer.take_back(input, &mut text);
        // A character cut by the end of the buffer is dropped.
        let text = text[..len].utf8_chunks().next().map_or("", |c| c.valid());
        let key = |c| match c {
            '\n' => keys::ENTER,
            '\t' => keys::TAB,
            c => c.into(),
        };
        let mut all = [0; PENDING];
        let mut count = 0;
        let typed = text.chars().chain(keyboard.line.as_str().chars()).map(key);
        let waiting = (0..self.count).map(|i| self.pending[(self.head + i) % PENDING]);
        for (to, key) in all.iter_mut().zip(typed.chain(waiting)) {
            *to = key;
            count += 1;
        }
        (self.pending, self.head, self.count) = (all, 0, count);
    }

    fn start_linux(
        &mut self,
        launcher: Handle,
        name: &str,
        args: &str,
        reach: u64,
        keyboard: &Keyboard,
    ) -> Result<Programs, Failed> {
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        // The program knows its own file by the path that it can see, if there is one.
        let inside = name.strip_prefix(FOLDER);
        let inside = inside.filter(|n| n.starts_with('/'));
        let file = if inside.is_some() {
            starter(tfs, name)?
        } else if name.starts_with('/') {
            read_file(tfs, name, u64::MAX)?
        } else {
            launch::image(launcher, name)?
        };
        let (handle, root) = open_folder(tfs, FOLDER)?;
        let folder = Folder {
            name: "",
            handle,
            root,
            to_read: false,
        };
        let program = Program {
            name: inside.unwrap_or(name),
            args,
            file,
            folders: &[Some(folder)],
            reach: Some(reach),
            plays: Some(true),
            home: None,
            draws: false,
            desktop: None,
        };
        self.start_program(launcher, program, keyboard)
    }

    pub(super) fn start_program(
        &mut self,
        launcher: Handle,
        program: Program<'_>,
        keyboard: &Keyboard,
    ) -> Result<Programs, Failed> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let new_code = self.new_code.ok_or(Error::CapDenied)?;
        let copier = self.copier.ok_or(Error::CapDenied)?;
        let (runtime, runtime_len) = launch::image(launcher, RUNTIME)?;
        let Program {
            name,
            args,
            file: (program, len),
            folders,
            reach,
            plays,
            home,
            draws,
            desktop,
        } = program;
        let (image, plan) = make_bundle((runtime.handle(), runtime_len), (program.handle(), len))?;
        let mut line = Arguments::EMPTY;
        let mut others = folders.iter().flatten();
        let first = others.next().ok_or(Error::InvalidArgument)?;
        let mut places = Arguments::EMPTY;
        write!(places, "{:x}", first.root).map_err(|_| Error::InvalidArgument)?;
        for folder in others {
            let (name, root, to_read) = (folder.name, folder.root, folder.to_read);
            let place = places::Place {
                name,
                root,
                to_read,
            };
            write!(places, "{place}").map_err(|_| Error::InvalidArgument)?;
        }
        let places = places.as_str();
        let (base, at) = (plan.program_base, plan.program_at);
        let windows = desktop.map_or(self.windows, |desktop| desktop.windows);
        // Without the sound service the program runs too, and finds no sound server.
        let service = self.sound.zip(plays);
        let sound = service.and_then(|(service, heard)| {
            let service = Endpoint(service);
            let (badge, player) = toren_sound::player(service).ok()?;
            let own = Sound(Some((service, badge)));
            own.set(heard).ok().map(|()| (own, player))
        });
        let (own_sound, sound) = sound.unzip();
        let own_sound = own_sound.unwrap_or(Sound(None));
        let card = self.graphics.filter(|_| draws && windows.is_some());
        let card = card.and_then(super::graphics::for_program);
        let has = |there, what| if there { what } else { 0 };
        let servers =
            has(windows.is_some(), places::HAS_WINDOWS) | has(sound.is_some(), places::HAS_SOUND);
        let language = desktop.map_or(self.lang.code(), |desktop| desktop.language);
        let zone = desktop.map_or_else(|| self.zone(), |desktop| desktop.zone);
        let zone = zone.name();
        write!(
            line,
            "{base:x} {at:x} {len:x} {places} {servers:x} {language} {zone} "
        )
        .map_err(|_| Error::InvalidArgument)?;
        match desktop {
            Some(desktop) => desktop
                .colours
                .iter()
                .try_for_each(|byte| write!(line, "{byte:02x}")),
            None => line.write_char('-'),
        }
        .and_then(|_| write!(line, " {name} {args}"))
        .map_err(|_| Error::InvalidArgument)?;
        let line = line.as_str();
        // The program's copies of itself get them too.
        let shared = |name, handle, rights| SpawnGrant {
            name,
            handle,
            rights,
            flags: flags::TRANSFERABLE,
        };
        let own = |name, handle: &OwnedHandle, rights| SpawnGrant {
            name,
            handle: handle.handle(),
            rights,
            flags: 0,
        };
        let requests = Endpoint::create()?;
        // The number of the first process, plus one.
        let ask = rights::SEND | rights::GRANT;
        let service = Endpoint(requests.handle()).mint(ask, flags::TRANSFERABLE, 1)?;
        let wake = Notification::create()?;
        let hear = rights::RECEIVE | rights::SEND;
        let mut service_text = Arguments::EMPTY;
        let mut keymap = [0; 8];
        let keymap = match desktop {
            Some(desktop) => desktop.layout,
            None => {
                let len = launch::keymap(launcher, None, &mut keymap).unwrap_or(0);
                core::str::from_utf8(&keymap[..len]).unwrap_or_default()
            }
        };
        // What the programs hear when they ask how the desktop looks. In a terminal it is not known, and they decide.
        let scheme = match desktop.map(|desktop| Palette::from_bytes(&desktop.colours).is_dark()) {
            None => "-",
            Some(true) => "dark",
            Some(false) => "light",
        };
        // Never empty, so that the word after it is the next one.
        let keymap = if keymap.is_empty() { "-" } else { keymap };
        write!(service_text, "{places} {keymap} {scheme}").map_err(|_| Error::InvalidArgument)?;
        let service_line = service_text.as_str();
        let own_windows = match desktop {
            Some(_) => None,
            None => self.windows.and_then(|w| start_command(w, self.entered)),
        };
        let own_windows = own_windows.as_ref().map(OwnedHandle::handle);
        let windows = own_windows.or(windows).map(|handle| SpawnGrant {
            name: "windows",
            handle,
            rights: rights::SEND,
            flags: 0,
        });
        let named = || GRANTS.into_iter().zip(folders.iter().flatten());
        let mut grants = Grants::new([
            // It makes the ways to ask for the other programs.
            shared("requests", requests.handle(), rights::RECEIVE | ask),
            own("events", &keyboard.wake, hear),
            // It gives a copy to programs that share the memory of a pipe with the first one.
            shared("wake", wake.handle(), rights::SEND),
        ]);
        grants.add(named().map(|(name, folder)| own(name, &folder.handle, ask)));
        // The way to the desktop (ADR-0055), for the service alone, and only if there is one.
        grants.add(windows);
        // Its programs' sound goes through it alone, too.
        let sound = sound.as_ref();
        grants.add(sound.map(|sound| own("sound", sound, rights::SEND | rights::GRANT)));
        // And what they draw with the graphics card.
        let card = card.as_ref();
        grants.add(card.map(|card| own("graphics", card, rights::SEND | rights::GRANT)));
        // Files for a running app come there.
        let page = rights::READ | rights::WRITE | rights::MAP;
        grants.add([own("input", &keyboard.object, page)]);
        let service_process = process_spawn(
            spawner,
            runtime.handle(),
            runtime_len,
            KILL_ON_CLOSE,
            grants.as_slice(),
            service_line,
        )?;
        let _ = process_label(service_process.handle(), RUNTIME);
        // Without a network service the program runs too, and has no network.
        let net = self.net.zip(reach).and_then(|(net, rights)| {
            let service = Endpoint(net);
            let (badge, limited) = limit(service, 0).ok()?;
            let own = Reach(Some((service, badge)));
            own.set(rights).ok().map(|()| (own, limited))
        });
        let (own_net, net) = net.unzip();
        let mut grants = Grants::new([
            own("program", &image, rights::READ | rights::MAP),
            own("service", &service, ask),
            // Transferable: the network service gets a copy.
            shared("wake", wake.handle(), hear),
            shared("input", keyboard.object.handle(), page),
            shared("new-code", new_code, rights::EXECUTE),
            shared("copier", copier, rights::EXECUTE),
        ]);
        let console = self.out.console;
        grants.add(console.map(|console| shared("console", console, rights::WRITE)));
        grants.add(named().map(|(name, folder)| shared(name, folder.handle.handle(), ask)));
        // For the runtime itself, while it prepares the start.
        let font = desktop.and_then(|desktop| desktop.font);
        grants.add(font.map(|handle| SpawnGrant {
            name: "font-regular",
            handle,
            rights: rights::READ | rights::MAP,
            flags: 0,
        }));
        let server = match desktop {
            // Without it the program has windows too, as far as it can do without.
            Some(desktop) if desktop.x11 => x_server(launcher).ok(),
            _ => None,
        };
        let server = server.as_ref();
        grants.add(server.map(|server| own("x-server", server, rights::READ | rights::MAP)));
        let net = net.as_ref().map(OwnedHandle::handle);
        grants.add(net.map(|net| shared("net", net, rights::SEND)));
        let first = process_spawn_as(
            LINUX,
            spawner,
            image.handle(),
            plan.len,
            KILL_ON_CLOSE,
            grants.as_slice(),
            line,
        )?;
        Ok(Programs {
            first,
            _service: service_process,
            home,
            net: own_net.unwrap_or(Reach(None)),
            sound: own_sound,
        })
    }
}
