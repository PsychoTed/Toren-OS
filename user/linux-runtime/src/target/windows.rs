// SPDX-License-Identifier: MIT OR Apache-2.0
//! Linux programs' windows on Toren's desktop (ADR-0055): the window server that they connect to, in the service
//! that they share. A thread of its own, which starts with the first program that connects: what the compositor takes
//! time for keeps no program from its system calls.
//!
//! It has the library for the protocol (`linux/wayland`) for each connection, and copies the pictures that programs
//! draw into memory that only it and the compositor can reach. So a program can change neither what the compositor
//! reads nor how much of it. The programs get no capability for any of this.

use super::PAGE;
use super::host::bring;
use super::lock::new_notification;
use super::ranges::Range;
use super::service::{SERVICE, Service, start_thread};
use super::window::{Picked, ToplevelWindow, Wanted};
use crate::app;
use crate::pace::{PACE, REFRESH, Steps};
use crate::picks::{self, Pick};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, clock_get, debug_write};
use toren_bus::portal::Answer;
use toren_gui_proto::windows::{MAX_ENCODED, Request, Screen};
use toren_linux::Server;
use toren_linux::shared::{FromProgram, SentFile, Served};
use toren_wayland::{Client, Content, Host, PointerShape, Rect, States, Types, Window, Wish};

/// In the notification that the thread waits for: a program did something.
pub const PROGRAMS: u64 = 1;
/// The compositor did.
const DESKTOP: u64 = 2;
/// So often in a row a program is read before the others get their turn.
const TURNS: usize = 16;

libtoren::thread_entry!("linux_windows_entry", serve);

unsafe extern "C" {
    fn linux_windows_entry();
}

/// Start the thread. The answer is what to raise when [`PROGRAMS`] did something.
pub fn start(server: Endpoint) -> Result<Notification, Error> {
    let events = new_notification()?;
    let arg = u64::from(server.0.raw()) | u64::from(events.0.raw()) << 32;
    // SAFETY: the service has no other thread in this place, and this one never ends.
    unsafe { start_thread(1, linux_windows_entry as *const () as u64, arg)? };
    Ok(events)
}

/// Work with what the programs share.
fn with_service<R>(work: impl FnOnce(&mut Service) -> R) -> R {
    let mut service = SERVICE.take();
    let result = work(&mut service);
    service.wake_others();
    result
}

fn log(what: &str) {
    let _ = debug_write(&format!("linux: {what}\n"));
}

fn ask_screen(server: Endpoint) -> Result<Screen, Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let len = Request::Screen.encode(message.buffer_mut());
    message.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
    server.call(&mut message, Deadline::Never)?;
    Screen::decode(message.bytes()).map_err(|_| Error::InvalidArgument)
}

/// Tell the desktop that the app did not take the file that the user wanted to open.
pub fn refuse(server: Endpoint) {
    let mut storage = [0; MAX_ENCODED];
    let Ok(mut message) = Message::new(&mut storage) else {
        return;
    };
    if let Ok(len) = Request::Refused.encode(message.buffer_mut())
        && message.set_len(len).is_ok()
    {
        // Without a desktop nobody has to know.
        let _ = server.call(&mut message, Deadline::Never);
    }
}

extern "C" fn serve(arg: u64) -> ! {
    let handles = [arg as u32, (arg >> 32) as u32].map(Handle::from_raw);
    let [Ok(server), Ok(events)] = handles else {
        super::fail("the window server has no capabilities");
    };
    let (server, events) = (Endpoint(server), Notification(events));
    let mut programs: Vec<Program> = Vec::new();
    let mut clipboard = Clipboard::default();
    let mut dialog = None;
    loop {
        while let Some(connection) =
            with_service(|service| service.group.accept_for(Server::Windows))
        {
            match ask_screen(server) {
                Ok(screen) => {
                    let mut program = Program::new(connection, screen, server, events);
                    program.number = clipboard.next_program();
                    program.client.set_clipboard(clipboard.types.clone());
                    programs.push(program);
                }
                Err(e) => {
                    log(&format!("no windows, the desktop does not answer ({e:?})"));
                    with_service(|service| service.group.disconnect(connection));
                }
            }
        }
        let now = clock_get().unwrap_or(0);
        let mut again = None::<u64>;
        let mut i = 0;
        while let Some(program) = programs.get_mut(i) {
            let served = program.serve(now);
            let number = program.number;
            let news = match served {
                Ok(at) => {
                    again = again.into_iter().chain(at).min();
                    i += 1;
                    core::mem::take(&mut program.desk.clipboard)
                }
                Err(Gone) => programs.swap_remove(i).end(),
            };
            clipboard.serve(number, news, &mut programs);
        }
        serve_dialog(&mut dialog, &mut programs);
        let until = again.map_or(Deadline::Never, |at| Deadline::At(at.min(u64::MAX - 1)));
        // It stays raised for what came since.
        let _ = events.wait(until);
    }
}

/// The dialog for files that is open.
struct Dialog {
    /// The question that it is for.
    question: u32,
    /// The window that it is over.
    program: u64,
    window: Window,
}

/// Ask the user for the files that programs want, and tell them what came of it.
fn serve_dialog(dialog: &mut Option<Dialog>, programs: &mut [Program]) {
    if let Some(open) = dialog {
        let program = programs.iter_mut().find(|p| p.number == open.program);
        let window = program.and_then(|program| program.desk.get(open.window));
        let shown = window.filter(|open| open.window.is_some());
        // The dialog closes with the window.
        let picked = shown.map_or(Some(Picked::Cancelled), |open| open.picked.take());
        if let Some(picked) = picked {
            tell(open.question, picked);
            *dialog = None;
        }
    }
    while let Some(question) = with_service(Service::question) {
        let pick = Pick::new(&question).filter(|_| dialog.is_none());
        let opened = pick.and_then(|pick| open_dialog(&pick, programs));
        match opened {
            Some((program, window)) => {
                *dialog = Some(Dialog {
                    question: question.number,
                    program,
                    window,
                });
            }
            None => tell(question.number, Picked::Failed),
        }
    }
    while let Some(shown) = with_service(Service::shown) {
        // The user has no way to the others.
        let mut fetched = shown.paths.iter().filter_map(|path| app::fetched(path));
        let fetched = fetched.next();
        let name = with_service(|service| service.downloads.clone()).filter(|_| fetched.is_some());
        let does = name.is_some_and(|name| {
            // If the window is lost, the next look says so.
            let window = in_front(programs).and_then(|(_, _, open)| open.window.as_mut());
            window.is_some_and(|window| {
                let file = fetched.filter(|file| shown.opens && !file.is_empty());
                let file = file.and_then(|file| core::str::from_utf8(file).ok());
                let path = file.map(|file| format!("{name}/{file}"));
                // One that no program is for is at least shown where it is.
                path.is_some_and(|path| window.open_file(&path).unwrap_or(false))
                    || window.show_folder(&name).unwrap_or(false)
            })
        });
        with_service(|service| service.has_shown(shown, does));
    }
}

/// Over the window that the user works in.
fn open_dialog(pick: &Pick, programs: &mut [Program]) -> Option<(u64, Window)> {
    let (program, name, open) = in_front(programs)?;
    open.picked = None;
    // If the window is lost, the next look says so.
    let opened = open.window.as_mut()?.pick(pick).unwrap_or(false);
    opened.then_some((program, name))
}

/// The window that the user works in: its program, its name there and itself.
fn in_front(programs: &mut [Program]) -> Option<(u64, Window, &mut Open)> {
    programs.iter_mut().find_map(|program| {
        let mut open = program.desk.open.iter_mut();
        let has_focus = |open: &Open| open.window.as_ref().is_some_and(|w| w.has_focus());
        let (name, open) = open.find(|(_, open)| has_focus(open))?;
        Some((program.number, *name, open))
    })
}

/// Bring the files to the app, and tell it where they are.
fn tell(question: u32, picked: Picked) {
    let key = with_service(|service| service.picks);
    let paths: Vec<Vec<u8>> = match (&picked, key) {
        (Picked::Files(files), Some(key)) => {
            let answers = files.iter().map(|file| bring(file, &key).ok());
            answers.filter_map(|a| picks::path(&a?)).collect()
        }
        _ => Vec::new(),
    };
    let files: Vec<&[u8]> = paths.iter().map(Vec::as_slice).collect();
    let answer = match picked {
        Picked::Cancelled => Answer::Cancelled,
        _ if files.is_empty() => Answer::Failed,
        _ => Answer::Files(&files),
    };
    with_service(|service| service.answer_question(question, answer));
}

/// What the programs of the command have copied. It is theirs alone: Toren's own windows do not see it.
#[derive(Default)]
struct Clipboard {
    types: Option<Types>,
    /// The program that has it.
    owner: u64,
    programs: u64,
}

/// What a program did with the clipboard since the last look.
#[derive(Default)]
struct Copies {
    /// It has something new for it, or takes its own away.
    copied: Option<Option<Types>>,
    /// The forms that it wants, and where to write them.
    wanted: Vec<(String, File)>,
}

impl Clipboard {
    fn next_program(&mut self) -> u64 {
        self.programs += 1;
        self.programs
    }

    fn serve(&mut self, number: u64, news: Copies, programs: &mut [Program]) {
        for (form, file) in news.wanted {
            // Without the program the file is closed, and the reader sees the end.
            if let Some(owner) = programs.iter_mut().find(|p| p.number == self.owner) {
                owner.client.write_clipboard(&form, Some(file));
                // If it is gone, its own turn shows that.
                let _ = owner.send();
            }
        }
        let Some(types) = news.copied else {
            return;
        };
        if types.is_none() && self.owner != number {
            return;
        }
        for program in programs.iter_mut() {
            if program.number == self.owner && number != self.owner {
                program.client.lose_clipboard();
            }
            program.client.set_clipboard(types.clone());
            let _ = program.send();
        }
        (self.types, self.owner) = (types, number);
    }
}

/// The connection is over.
struct Gone;

/// One connection.
struct Program {
    /// No other one has had it.
    number: u64,
    connection: Served,
    client: Client<Desk>,
    desk: Desk,
}

impl Program {
    fn new(connection: Served, screen: Screen, server: Endpoint, events: Notification) -> Program {
        let (layout, has_card) = with_service(|service| (service.layout, service.has_card));
        let side = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let screen = toren_wayland::Screen {
            width: side(screen.width),
            height: side(screen.height),
            millimetres: (0, 0),
            refresh: REFRESH,
            scale: crate::pixels::parts(screen.scale.into()),
            card: has_card.then_some(toren_linux::CARD_DEVICE),
        };
        Program {
            number: 0,
            connection,
            client: Client::new(screen, layout),
            desk: Desk {
                server,
                events,
                open: Vec::new(),
                new: Vec::new(),
                clipboard: Copies::default(),
            },
        }
    }

    /// Returns when to come back without a reason, if at all.
    fn serve(&mut self, now: u64) -> Result<Option<u64>, Gone> {
        let mut again = self.receive(now)?;
        for i in 0..self.desk.open.len() {
            let at = self.serve_window(i, now)?;
            again = again.into_iter().chain(at).min();
        }
        self.send()?;
        Ok(again)
    }

    /// Take what the program sent. If that was not all, there is a time to come back, which is now.
    fn receive(&mut self, now: u64) -> Result<Option<u64>, Gone> {
        for _ in 0..TURNS {
            let mut data = [0; 4096];
            let received = with_service(|service| {
                let group = &mut service.group;
                group.receive_from(&self.connection, &mut data)
            });
            let (len, files) = match received {
                FromProgram::Nothing => return Ok(None),
                FromProgram::End => return Err(Gone),
                FromProgram::Data(len, files) => (len, files),
            };
            let files: Vec<Option<File>> =
                files.into_iter().map(|file| file.map(File::new)).collect();
            let received = self.client.receive(&mut self.desk, &data[..len], files);
            if let Err(ended) = received {
                log(&format!(
                    "a program's windows were closed: {}",
                    ended.reason
                ));
                // It is told why, if it still reads.
                let _ = self.send();
                return Err(Gone);
            }
            for window in core::mem::take(&mut self.desk.new) {
                self.client.configure(window, 0, 0, States::ACTIVE);
            }
        }
        Ok(Some(now))
    }

    fn send(&mut self) -> Result<(), Gone> {
        let output = self.client.output();
        let files = self.client.output_files().iter().flatten();
        let files: Vec<&SentFile> = files.filter_map(|file| file.0.as_ref()).collect();
        let sent = with_service(|service| service.group.send_to(&self.connection, output, &files));
        self.client.sent(sent.map_err(|_| Gone)?);
        Ok(())
    }

    fn serve_window(&mut self, i: usize, now: u64) -> Result<Option<u64>, Gone> {
        let Some((name, open)) = self.desk.open.get_mut(i) else {
            return Ok(None);
        };
        let name = *name;
        if core::mem::take(&mut open.refused) {
            self.client.ask_to_close(name);
        }
        let lost = |e| {
            log(&format!("a window was lost ({e:?})"));
            Gone
        };
        let mut is_hidden = false;
        if let Some(window) = &mut open.window {
            let news = window.look(now).map_err(lost)?;
            let has_focus = window.has_focus();
            is_hidden = window.is_minimized();
            if news.closed {
                return Err(Gone);
            }
            if news.picked.is_some() {
                open.picked = news.picked;
            }
            self.client.set_scale(window.scale());
            if news.rescaled {
                self.client.show_again(&mut self.desk, name);
            }
            if let Some(told) = news.told {
                let (width, height) = told.size;
                self.client.configure(name, width, height, told.states);
            }
            let time = (now / 1_000_000) as u32;
            self.client.focus(&mut self.desk, name, has_focus);
            for (code, pressed) in news.keys {
                self.client.key(name, code, pressed, time);
            }
            for (place, what) in news.mouse {
                self.client.pointer(name, place, what, time);
            }
            if news.close {
                self.client.ask_to_close(name);
            }
        }
        // The menus that closed with the focus have changed the window.
        let Some((_, open)) = self.desk.open.get_mut(i) else {
            return Ok(None);
        };
        let mut again = None;
        if let Some(window) = &mut open.window {
            window.submit().map_err(lost)?;
            if window.is_short() {
                again = Some(now.saturating_add(PACE));
            }
            again = again.into_iter().chain(window.owes()).min();
            if !window.is_idle() {
                open.steps.stop();
                return Ok(again);
            }
        }
        if !self.client.wants_drawn(name) {
            open.steps.stop();
            return Ok(again);
        }
        // Nothing of it is on its way to the screen.
        let due = open.steps.next(now, is_hidden);
        if due.is_none() {
            self.client.drawn(name, (now / 1_000_000) as u32);
        }
        Ok(again.into_iter().chain(due).min())
    }

    /// Returns what that does to the clipboard.
    fn end(mut self) -> Copies {
        self.client.end(&mut self.desk);
        let connection = self.connection;
        with_service(|service| service.group.disconnect(connection));
        self.desk.clipboard
    }
}

/// A program's windows.
struct Desk {
    server: Endpoint,
    events: Notification,
    open: Vec<(Window, Open)>,
    /// Those that the program does not know the size of yet.
    new: Vec<Window>,
    clipboard: Copies,
}

#[derive(Default)]
struct Open {
    title: String,
    wanted: Wanted,
    /// `None` until there is a picture, or when there is no room for it.
    window: Option<ToplevelWindow>,
    /// The desktop had no room for it: the program is to close it.
    refused: bool,
    was_refused: bool,
    /// When the program is told to draw its next picture.
    steps: Steps,
    /// The dialog over it is over.
    picked: Option<Picked>,
}

/// A file that a program sent, or that it gets. It is held as long as this is here, so this must not be dropped with
/// the service's lock.
struct File(Option<SentFile>);

impl File {
    fn new(file: SentFile) -> File {
        File(Some(file))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        if let Some(file) = self.0.take() {
            with_service(|service| service.group.release_sent_file(file));
        }
    }
}

/// The start of a file, to read it here.
pub struct Memory {
    range: Range,
    /// How much is mapped, in whole pages.
    len: u64,
    file: File,
}

impl Memory {
    pub fn start(&self) -> u64 {
        self.range.start()
    }

    fn grow(&mut self, len: u32) -> bool {
        let size = u64::from(len);
        let end = size.next_multiple_of(PAGE);
        let (Some(file), true) = (&self.file.0, self.range.has_room(end)) else {
            return false;
        };
        while self.len < end {
            let mapped = with_service(|service| {
                let group = &mut service.group;
                let (start, long, memory) = group.map_sent_file(file, self.len, size - self.len)?;
                let skip = self.len - start;
                let pages = (long - skip).min(end - self.len) / PAGE;
                let place = self.range.start() + self.len;
                // SAFETY: the range is this one's alone, and nothing is mapped at `place` yet. The memory stays as
                // long as the file is held, which is longer than the range is mapped.
                unsafe { memory.map(place, (skip / PAGE) as u32, pages as u32) }
                    .map_err(super::host::host_error)?;
                Ok::<u64, toren_linux::HostError>(pages * PAGE)
            });
            match mapped {
                Ok(more) if more > 0 => self.len += more,
                // What was mapped stays, and does no harm.
                _ => return false,
            }
            self.range.mapped(self.len);
        }
        true
    }
}

impl Desk {
    fn get(&mut self, window: Window) -> Option<&mut Open> {
        let mut open = self.open.iter_mut();
        open.find(|(name, _)| *name == window).map(|(_, open)| open)
    }
}

impl Host for Desk {
    type File = Option<File>;
    type Memory = Memory;

    fn map(&mut self, file: Option<File>, len: u32) -> Option<Memory> {
        let mut memory = Memory {
            range: Range::new(len.into())?,
            len: 0,
            file: file?,
        };
        memory.grow(len).then_some(memory)
    }

    fn new_file(&mut self, data: &[u8]) -> Option<Option<File>> {
        let file = with_service(|service| service.group.create_window_file(data));
        file.ok().map(|file| Some(File::new(file)))
    }

    fn grow(&mut self, memory: &mut Memory, len: u32) -> bool {
        memory.grow(len)
    }

    fn open(&mut self, window: Window) {
        self.open.push((window, Open::default()));
        self.new.push(window);
    }

    fn close(&mut self, window: Window) {
        self.open.retain(|(name, _)| *name != window);
        self.new.retain(|name| *name != window);
    }

    fn set_title(&mut self, window: Window, title: &str) {
        if let Some(open) = self.get(window) {
            open.title = title.into();
            // If the window is lost, the next look says so.
            let _ = open.window.as_mut().map(|window| window.set_title(title));
        }
    }

    // There are no icons for them yet.
    fn set_program(&mut self, _: Window, _: &str) {}

    fn set_limits(&mut self, window: Window, least: (u32, u32), most: (u32, u32)) {
        if let Some(open) = self.get(window) {
            (open.wanted.least, open.wanted.most) = (least, most);
        }
    }

    fn draws_own_bar(&mut self, window: Window, own: bool) {
        if let Some(open) = self.get(window) {
            open.wanted.own_bar = own;
        }
    }

    fn wish(&mut self, window: Window, wish: Wish) {
        let window = self.get(window).and_then(|open| open.window.as_mut());
        // If the window is lost, the next look says so.
        let now = clock_get().unwrap_or(0);
        let _ = window.map(|window| window.ask_for(wish, now));
    }

    fn set_pointer(&mut self, window: Window, shape: PointerShape) {
        let window = self.get(window).and_then(|open| open.window.as_mut());
        // If the window is lost, the next look says so.
        let _ = window.map(|window| window.set_pointer(shape));
    }

    fn copy(&mut self, types: Option<Types>) {
        self.clipboard.copied = Some(types);
    }

    fn paste(&mut self, form: &str, file: Option<File>) {
        if let Some(file) = file {
            self.clipboard.wanted.push((form.into(), file));
        }
    }

    fn show(&mut self, window: Window, content: &Content<'_, Memory>, changed: &[Rect]) {
        let (server, events) = (self.server, self.events);
        let Some(open) = self.get(window) else {
            return;
        };
        if open.window.is_none() {
            if open.was_refused {
                return;
            }
            let units = |pixels: u32| {
                let parts = u64::from(pixels) * u64::from(toren_wayland::PIXEL);
                parts.div_ceil(u64::from(content.scale.max(1))) as u32
            };
            open.wanted.size = (units(content.width), units(content.height));
            match ToplevelWindow::open(server, open.wanted, &open.title, events, DESKTOP) {
                Ok(Some(window)) => open.window = Some(window),
                refused => {
                    log(&match refused {
                        Err(e) => format!("a window could not be opened ({e:?})"),
                        Ok(_) => "a window could not be opened: there is no memory for it".into(),
                    });
                    (open.refused, open.was_refused) = (true, true);
                    return;
                }
            }
        }
        if let Some(window) = &mut open.window {
            window.paint(content, changed);
        }
    }
}
