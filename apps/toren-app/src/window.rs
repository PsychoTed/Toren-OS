// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window loop: the compositor protocol around a toolkit [`Ui`].
//!
//! Generalised from the terminal's hand-rolled loop
//! (`user/terminal/src/window.rs`). One notification wakes the loop for the
//! compositor's events (`SelectWake`, protocol 14) and for settings
//! changes. Each turn drains the events and input, then paints and submits
//! only the rectangle that changed (GUI-133).

extern crate alloc;

use crate::picks::{self, Picks};
use crate::pixels::{MAX_LENGTH, Pixels};
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use core::cell::UnsafeCell;
use core::time::Duration;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get, flags,
    mem_create, rights, startup::Startup,
};
use toren_gui::app::{
    App, Button, Environment, Home, Layout, PickError, PickedFile, Pointer, Ui, WindowCommand,
};
use toren_gui::{CloseDecision, Size, WindowControl};
use toren_gui_proto::pick::chosen_name;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, MAX_ENCODED,
    ObjectKind, PickRequest, PickTexts, PointerButton, PointerEvent, Rejection, WindowAction,
    WindowState, toolkit::WindowEndpoint,
};

/// Longest sleep while nothing happens. Everything wakes the loop by
/// itself; this is how soon it notices that the compositor has died.
const IDLE_MS: u64 = 250;
/// The notification's bit for the compositor's events (the settings watcher
/// uses bit 1).
const EVENTS: u64 = 1 << 2;
/// Input events handled per pass, so a flood cannot starve drawing.
const INPUT_PER_PASS: usize = 64;

/// The UI thread's stack: Cosmic Text and the layout need far more than
/// the 16 KiB a process starts with. Unmapped guard pages on both sides
/// (nothing is mapped from 0x2000_0000 to it; the settings watcher's stack
/// starts at 0x2302_1000; the heap is at 0x4000_0000).
const UI_STACK: u64 = 0x2200_1000;
const UI_STACK_BYTES: u64 = 1024 * 1024;

/// Where the system's fonts are mapped (at most 4 MiB each, the kernel's limit for them): between the powerbox's exit stack
/// (0x2401_0000) and the app library's pictures (0x2800_0000).
const FONT_AT: u64 = 0x2500_0000;
const BOLD_AT: u64 = 0x2540_0000;

/// What the UI thread runs; set once before it starts.
struct Main(UnsafeCell<Option<Box<dyn FnOnce() -> u32>>>);
// SAFETY: written by the first thread before the UI thread exists, taken
// once by the UI thread; never touched concurrently.
unsafe impl Sync for Main {}
static MAIN: Main = Main(UnsafeCell::new(None));

/// Run `app` in a window until the user or the app closes it, then end
/// the process. `program` names the app in the debug log; `translations`
/// are its Fluent files (`en` is the fallback).
pub fn run<A: App + 'static>(
    start: Startup<'_>,
    program: &'static str,
    app: A,
    translations: &'static [(&'static str, &'static str)],
) -> u32 {
    let Some(gui) = start.capability("gui") else {
        return fail(program, "missing capabilities");
    };
    let recovery = start.capability("gui-reconnect").map(Endpoint);
    on_ui_thread(start, program, translations, move |host| {
        match host.window(OwnedHandle::from_received(gui), recovery, app) {
            Ok(_) => 0,
            Err(why) => fail(program, why),
        }
    })
}

/// One of the system's fonts, from `font-regular` or `font-bold`: the pages that every program with the toolkit maps (ADR-0033 section 5).
fn font(object: Handle, at: u64) -> Option<&'static [u8]> {
    let at = libtoren::window(at);
    // SAFETY: called once for each place, and nothing else is mapped there.
    let pages = unsafe { libtoren::mem_map_object(object, at, false) }.ok()?;
    let len = usize::try_from(pages.checked_mul(4096)?).ok()?;
    // SAFETY: just mapped and never unmapped. Unlike other shared memory it does not change: the kernel filled the
    // object before the first program got it, and gives nobody the right to write.
    Some(unsafe { core::slice::from_raw_parts(at as *const u8, len) })
}

fn fail(program: &str, why: &str) -> u32 {
    let _ = libtoren::debug_write(program);
    let _ = libtoren::debug_write(": FAIL ");
    let _ = libtoren::debug_write(why);
    let _ = libtoren::debug_write("\n");
    1
}

/// A system service that shows toolkit windows one after another on
/// window endpoints it is handed (the `powerbox`, ADR-0037): sets up the
/// heap, the UI thread and the settings watcher like [`run`], then runs
/// `main` on the UI thread with a [`Host`]; its result is the exit code.
/// Its windows have the system's own colours, never the theme's.
pub fn serve(
    start: Startup<'_>,
    program: &'static str,
    translations: &'static [(&'static str, &'static str)],
    main: impl FnOnce(Host) -> u32 + 'static,
) -> u32 {
    crate::settings::system_colours();
    on_ui_thread(start, program, translations, main)
}

/// What [`run`] and [`serve`] have in common.
fn on_ui_thread(
    start: Startup<'_>,
    program: &'static str,
    translations: &'static [(&'static str, &'static str)],
    main: impl FnOnce(Host) -> u32 + 'static,
) -> u32 {
    if crate::heap::init().is_err() {
        return fail(program, "no memory for the heap");
    }
    let regular = start.capability("font-regular");
    let Some(regular) = regular.and_then(|object| font(object, FONT_AT)) else {
        return fail(program, "no font");
    };
    // Without it the headings are in the ordinary one.
    let bold = start.capability("font-bold");
    let bold = bold.and_then(|object| font(object, BOLD_AT));
    let settings = start.capability("settings-read");
    // The kernel passes its keyboard layout as the argument, as to the
    // terminal.
    let mut args = String::new();
    args.push_str(start.args());
    let main = move || {
        let Ok(wake) = Notification::create() else {
            return fail(program, "no notification");
        };
        let notify = Notification(wake.handle());
        crate::settings::start(settings, notify, program, &args);
        let code = main(Host {
            program,
            translations,
            fonts: (regular, bold),
            notify,
        });
        drop(wake);
        code
    };
    // SAFETY: the UI thread does not exist yet.
    unsafe { *MAIN.0.get() = Some(Box::new(main)) };
    // SAFETY: UI_STACK.. is reserved for the UI thread's stack, between
    // unmapped guard pages. The trampoline follows the native entry
    // convention.
    let started = unsafe {
        libtoren::mem_map(
            libtoren::window(UI_STACK),
            UI_STACK_BYTES,
            crate::heap::MAP_WRITE,
        )
        .and_then(|_| {
            libtoren::thread_create(
                ui_thread_entry as *const () as u64,
                libtoren::window(UI_STACK) + UI_STACK_BYTES,
                0,
            )
        })
    };
    if started.is_err() {
        return fail(program, "no UI thread");
    }
    // The UI thread ends the process with its exit code.
    libtoren::thread_exit()
}

/// What a toolkit program needs to open windows, on its UI thread.
pub struct Host {
    program: &'static str,
    translations: &'static [(&'static str, &'static str)],
    /// The ordinary one, and the bold one if there is any.
    fonts: (&'static [u8], Option<&'static [u8]>),
    notify: Notification,
}

impl Host {
    /// The language the user selected (a tag such as `en`), for texts the
    /// service builds outside a window.
    pub fn language(&self) -> &'static str {
        crate::settings::language()
    }

    /// Run `app` in a window on `gui` until the user or the app closes it,
    /// or the compositor ends the session, and give the app back.
    /// `recovery` reconnects after a compositor restart; without one a lost
    /// compositor ends the window like a close.
    pub fn window<A: App>(
        &self,
        gui: OwnedHandle,
        recovery: Option<Endpoint>,
        app: A,
    ) -> Result<A, &'static str> {
        window(self, gui, recovery, app)
    }
}

libtoren::thread_entry!("toren_app_ui_entry", ui_main);

unsafe extern "C" {
    #[link_name = "toren_app_ui_entry"]
    fn ui_thread_entry();
}

extern "C" fn ui_main(_: u64) -> ! {
    // SAFETY: set before this thread started; only this thread takes it.
    let code = unsafe { (*MAIN.0.get()).take() }.map_or(1, |main| main());
    libtoren::exit(code)
}

fn window<A: App>(
    host: &Host,
    mut gui: OwnedHandle,
    recovery: Option<Endpoint>,
    app: A,
) -> Result<A, &'static str> {
    let environment = Environment {
        language: crate::settings::language(),
        translations: host.translations,
        keyboard: crate::settings::keyboard(),
        palette: crate::settings::palette(),
        fonts: core::iter::once(host.fonts.0)
            .chain(host.fonts.1)
            .map(Cow::Borrowed)
            .collect(),
    };
    let mut ui = Ui::new(
        app,
        environment,
        Size {
            width: 1,
            height: 1,
        },
    )
    .map_err(|_| "invalid translations")?;
    let mut state = State {
        program: host.program,
        notify: host.notify,
        selected: crate::settings::selected(),
        page_asked: false,
        frames: 0,
        #[cfg(feature = "test-trace")]
        traced: String::new(),
        #[cfg(feature = "test-trace")]
        stats: Stats::default(),
    };
    loop {
        match session(Endpoint(gui.handle()), &mut ui, &mut state) {
            Ok(()) => break,
            Err(Error::PeerDead) => {
                let Some(endpoint) = recovery else {
                    break;
                };
                match reconnect(endpoint) {
                    Ok(Some(new_gui)) => {
                        gui = new_gui;
                        // Every key and button counts as released.
                        ui.key(0, false);
                        ui.pointer(0, 0, Pointer::Leave);
                        // The dialog went away with the old desktop.
                        ui.set_file_picked(Err(PickError::Unavailable));
                    }
                    Ok(None) => break,
                    Err(e) => return Err(e),
                }
            }
            Err(_) => return Err("window session failed"),
        }
    }
    Ok(ui.into_app())
}

/// What outlives one connection to the compositor.
struct State {
    program: &'static str,
    notify: Notification,
    selected: (u32, toren_settings::Zone, Layout),
    page_asked: bool,
    frames: u64,
    #[cfg(feature = "test-trace")]
    traced: String,
    #[cfg(feature = "test-trace")]
    stats: Stats,
}

/// Where a test build's time goes (GUI-113), printed every two seconds as
/// `<app>: stats <ms> timers=<n> frames=<n> draw=<ms> submit=<ms>
/// trace=<ms> credit=<ms>`: timers that fired, frames submitted, time
/// rasterizing (`Ui` to pixels), in the Submit call (the compositor's copy),
/// printing the semantic tree (serial, slow under QEMU), and waiting for
/// the compositor's DrawNext with a frame ready.
#[cfg(feature = "test-trace")]
#[derive(Default)]
struct Stats {
    since: u64,
    timers: u32,
    frames: u32,
    draw: u64,
    submit: u64,
    trace: u64,
    credit: u64,
    /// When a frame was ready but the compositor had not asked for one.
    waiting: Option<u64>,
}

#[cfg(feature = "test-trace")]
impl Stats {
    fn report(&mut self, program: &str, now: u64) {
        use core::fmt::Write;
        if self.since == 0 {
            self.since = now;
            return;
        }
        let window = now.saturating_sub(self.since);
        if window < 2_000_000_000 {
            return;
        }
        let ms = |ns: u64| ns / 1_000_000;
        let mut line = String::new();
        let _ = writeln!(
            line,
            "{program}: stats {} timers={} frames={} draw={} submit={} trace={} credit={}",
            ms(window),
            self.timers,
            self.frames,
            ms(self.draw),
            ms(self.submit),
            ms(self.trace),
            ms(self.credit)
        );
        let _ = libtoren::debug_write(&line);
        *self = Self {
            since: now,
            waiting: self.waiting.map(|_| now),
            ..Self::default()
        };
    }
}

/// The monotonic clock for the statistics, 0 if it cannot be read.
#[cfg(feature = "test-trace")]
fn stats_now() -> u64 {
    clock_get().unwrap_or(0)
}

fn reconnect(endpoint: Endpoint) -> Result<Option<OwnedHandle>, &'static str> {
    let mut storage = [];
    let mut message = Message::new(&mut storage).map_err(|_| "reconnect buffer")?;
    match endpoint.call(&mut message, Deadline::Never) {
        Err(Error::PeerDead) => Ok(None),
        Err(_) => Err("reconnect failed"),
        Ok(()) => {
            let mut caps = message.caps().map(OwnedHandle::from_received);
            let handle = caps.next().ok_or("reconnect handle missing")?;
            if !message.bytes().is_empty() || caps.next().is_some() {
                return Err("invalid reconnect reply");
            }
            Ok(Some(handle))
        }
    }
}

fn session<A: App>(ep: Endpoint, ui: &mut Ui<A>, state: &mut State) -> Result<(), Error> {
    if request(ep, ClientEvent::Connect)? != CompositorEvent::Connected {
        return Err(Error::InvalidArgument);
    }
    let wish = crate::spec::size_spec(ui.app().window(), ui.has_header());
    if request(ep, ClientEvent::RequestSize(wish))? != CompositorEvent::SizeRequested {
        return Err(Error::InvalidArgument);
    }
    let CompositorEvent::Configure {
        width,
        height,
        serial: 0,
        state: place,
        scale,
    } = request(ep, ClientEvent::NextEvent)?
    else {
        return Err(Error::InvalidArgument);
    };
    if request(ep, ClientEvent::NextEvent)? != CompositorEvent::DrawNext {
        return Err(Error::InvalidArgument);
    }
    ui.set_window_state(window_state(place));
    let surface = Surface::allocate(width, height, 0, false, scale)?;
    run_window(ep, ui, state, surface)
}

struct Surface {
    memory: OwnedHandle,
    pixels: Option<Pixels>,
    damage: Damage,
    buffer: u64,
    configure: u64,
    alternate: bool,
    /// The output scale in percent from the `Configure` (protocol 11).
    scale: u16,
    /// The buffer holds the frame the toolkit painted last.
    painted: bool,
}

impl Surface {
    fn allocate(
        width: u32,
        height: u32,
        configure: u64,
        alternate: bool,
        scale: u16,
    ) -> Result<Self, Error> {
        let length = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::InvalidArgument)?;
        if width == 0 || height == 0 || length > MAX_LENGTH {
            return Err(Error::InvalidArgument);
        }
        let buffer = configure.checked_add(1).ok_or(Error::InvalidArgument)?;
        let memory = mem_create((length as u64).div_ceil(4096))?;
        // SAFETY: this thread owns both arenas, with at most one mapped
        // buffer per arena. The candidate uses the inactive one.
        let pixels = unsafe { Pixels::map_slot(memory.handle(), true, length, alternate) }?;
        Ok(Self {
            memory,
            pixels: Some(pixels),
            damage: Damage {
                x: 0,
                y: 0,
                width,
                height,
            },
            buffer,
            configure,
            alternate,
            scale,
            painted: false,
        })
    }

    fn size(&self) -> Size {
        Size {
            width: self.damage.width as usize,
            height: self.damage.height as usize,
        }
    }

    fn register(&self, ep: Endpoint) -> Result<(), Error> {
        let readable = self
            .memory
            .handle()
            .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)?;
        match exchange(
            ep,
            ClientEvent::RegisterBuffer {
                buffer: self.buffer,
            },
            Some(readable.handle()),
        )? {
            CompositorEvent::BufferRegistered { buffer } if buffer == self.buffer => Ok(()),
            CompositorEvent::Rejected(Rejection::BufferBudget) => Err(Error::WouldBlock),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Lay the window out for this buffer and its scale.
    fn fit<A: App>(&self, ui: &mut Ui<A>) {
        ui.set_scale(u32::from(self.scale));
        ui.resize(self.size());
    }

    /// Paint what changed straight into the shared buffer (GUI-123: no
    /// window-sized frame on the heap). Returns that part of the window,
    /// `None` if it looks as before.
    fn draw<A: App>(&mut self, ui: &mut Ui<A>) -> Result<Option<Damage>, Error> {
        let size = self.size();
        self.fit(ui);
        let pixels = self.pixels.as_mut().ok_or(Error::InvalidArgument)?;
        // SAFETY: `allocate` created the object; the compositor only gets
        // READ | MAP (`register`), so nothing else writes it.
        let frame = unsafe { pixels.pixels_mut() }?;
        if frame.len() != size.width * size.height {
            return Err(Error::InvalidArgument);
        }
        // A frame that answers a configure is a whole one.
        let part = if self.painted && self.configure == 0 {
            let Some(part) = ui.repaint(frame) else {
                return Ok(None);
            };
            Damage {
                x: part.x,
                y: part.y,
                width: part.width,
                height: part.height,
            }
        } else {
            ui.paint(frame);
            self.damage
        };
        self.painted = true;
        let (left, right) = (part.x as usize, (part.x + part.width) as usize);
        for row in frame
            .chunks_exact_mut(size.width)
            .skip(part.y as usize)
            .take(part.height as usize)
        {
            for pixel in &mut row[left..right] {
                *pixel = crate::bgra(*pixel);
            }
        }
        Ok(Some(part))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(pixels) = self.pixels.take() {
            let _ = pixels.close();
        }
    }
}

fn window_state(state: WindowState) -> toren_gui::WindowState {
    match state {
        WindowState::Normal => toren_gui::WindowState::Normal,
        WindowState::Maximized => toren_gui::WindowState::Maximized,
        WindowState::Fullscreen => toren_gui::WindowState::Fullscreen,
        WindowState::Tiled => toren_gui::WindowState::Tiled,
        WindowState::Desktop => toren_gui::WindowState::Desktop,
    }
}

fn pointer(event: PointerEvent) -> Pointer {
    let button = |button| match button {
        PointerButton::Left => Button::Primary,
        PointerButton::Right => Button::Secondary,
        PointerButton::Middle => Button::Middle,
    };
    match event {
        PointerEvent::Motion => Pointer::Motion,
        PointerEvent::Press(b) => Pointer::Press(button(b)),
        PointerEvent::Release(b) => Pointer::Release(button(b)),
        PointerEvent::Leave => Pointer::Leave,
        PointerEvent::Wheel(steps) => Pointer::Wheel(steps),
    }
}

/// F12's set-1 scancode: a test build panics on it (`apps/crash-notice.py`).
#[cfg(feature = "test-trace")]
const TEST_PANIC_KEY: u16 = 0x58;

/// One event from the window's input queue. False if it was not input.
fn input<A: App>(ui: &mut Ui<A>, event: CompositorEvent) -> bool {
    match event {
        // The crash report test (DOS-202): F12 panics, only in test builds.
        #[cfg(feature = "test-trace")]
        CompositorEvent::KeyInput {
            code: TEST_PANIC_KEY,
            pressed: true,
        } => {
            panic!("test-trace: deliberate panic on F12")
        }
        CompositorEvent::KeyInput { code, pressed } => ui.key(code, pressed),
        CompositorEvent::Pointer { x, y, event } => {
            let event = pointer(event);
            // A double click is two presses close in time. The pass may have begun long before
            // this one: the app has perhaps read a folder since (GUI-178).
            if matches!(event, Pointer::Press(_))
                && let Ok(now) = clock_get()
            {
                ui.tick(Duration::from_nanos(now));
            }
            ui.pointer(x, y, event);
        }
        // Focus or minimize changed (protocol 13, GUI-112).
        CompositorEvent::Activity { focused, minimized } => ui.set_activity(focused, minimized),
        _ => return false,
    }
    true
}

fn run_window<A: App>(
    ep: Endpoint,
    ui: &mut Ui<A>,
    state: &mut State,
    mut active: Surface,
) -> Result<(), Error> {
    let mut window = WindowEndpoint::new(ep, 0);
    let mut title = String::from(ui.title());
    window.set_title(&title).map_err(window_error)?;
    active.register(ep)?;
    if request(ep, ClientEvent::SelectPointer)? != CompositorEvent::PointerSelected {
        return Err(Error::InvalidArgument);
    }
    let raise = state.notify.0.derive(rights::SEND, flags::TRANSFERABLE)?;
    let select = ClientEvent::SelectWake { bits: EVENTS };
    if exchange(ep, select, Some(raise.handle()))? != CompositorEvent::WakeSelected {
        return Err(Error::InvalidArgument);
    }
    drop(raise);
    // The answer is the window's focus and minimize state now; each change
    // follows as an event.
    match request(ep, ClientEvent::SelectActivity)? {
        CompositorEvent::Activity { focused, minimized } => ui.set_activity(focused, minimized),
        _ => return Err(Error::InvalidArgument),
    }
    // Only once: after a restart of the desktop the user is where they were.
    if !state.page_asked {
        state.page_asked = true;
        match request(ep, ClientEvent::AskPage)? {
            CompositorEvent::Page(page) => ui.set_page(page.as_str()),
            _ => return Err(Error::InvalidArgument),
        }
        if let CompositorEvent::Screen { width, height } = request(ep, ClientEvent::AskScreen)? {
            ui.set_screen(width, height);
        }
    }
    // The app's data folder (GUI-115): asked once; again on a new
    // connection if the old one never answered.
    let mut data_serial = None;
    if crate::data::asking() || crate::data::pending() {
        match ask_pick(ep, PickRequest::app_data(), &PickTexts::NONE)? {
            CompositorEvent::PickStarted { serial } => data_serial = Some(serial),
            // A window the session started itself, or no powerbox.
            _ => {
                crate::data::arrived(None);
                ui.set_data_ready(false);
            }
        }
    }
    // The first ReadKey turns on keyboard input for the window.
    if request(ep, ClientEvent::ReadKey)? != CompositorEvent::Rejected(Rejection::NoEvent) {
        return Err(Error::InvalidArgument);
    }

    // The file dialog the app asked for; its serials belong to this
    // connection, and a file chosen but not handed over closes with it.
    let mut picks: Picks<toren_fs::FileHandle> = Picks::new();
    // The file the user opened in Files with this app.
    let mut given: Picks<toren_fs::FileHandle> = Picks::new();
    let mut candidate: Option<Surface> = None;
    let mut resizing = false;
    let mut awaiting_frame = false;
    let mut serial = 1u64;
    // A new connection shows a whole new frame.
    let mut dirty = true;
    loop {
        let mut busy = false;
        let selected = crate::settings::selected();
        if selected != state.selected {
            state.selected = selected;
            ui.set_palette(crate::settings::palette());
            ui.set_keyboard(crate::settings::keyboard());
            // The app's own files parsed at start, so this cannot fail.
            let _ = ui.set_language(crate::settings::language());
        }
        // Timers the app runs (ADR-0033 section 1) fire before input.
        if let Ok(now) = clock_get() {
            #[cfg(feature = "test-trace")]
            {
                if ui
                    .next_timer()
                    .is_some_and(|due| due <= Duration::from_nanos(now))
                {
                    state.stats.timers += 1;
                }
                state.stats.report(state.program, now);
            }
            ui.tick(Duration::from_nanos(now));
        }
        if ui.title() != title {
            title = String::from(ui.title());
            window.set_title(&title).map_err(window_error)?;
        }
        // Window events (configure, close, frame credit), then input.
        loop {
            let (event, handle, name) = request_with_handle(ep, ClientEvent::NextEvent)?;
            if input(ui, event) {
                busy = true;
                continue;
            }
            match event {
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                // The data folder, or the file the app asked the user for.
                CompositorEvent::FileChosen { serial, kind } => {
                    let handle = handle.ok_or(Error::InvalidArgument)?;
                    if kind == ObjectKind::Clip {
                        if let Some(clip) = crate::shortcut::read_clip(handle) {
                            ui.set_clip(clip);
                        }
                    } else if kind == ObjectKind::Shortcut {
                        // One that cannot be read is not made.
                        if let Some(bytes) = crate::shortcut::read(handle) {
                            ui.set_shortcut(name, bytes);
                        }
                    } else if Some(serial) == data_serial && kind == ObjectKind::Folder {
                        crate::data::arrived(Some(handle));
                    } else {
                        let file = toren_fs::FileHandle::from_received(handle);
                        if picks.holds(serial) {
                            picks.chosen(serial, kind, name, file);
                        } else {
                            given.given(serial, kind, name, file);
                        }
                    }
                }
                CompositorEvent::PickEnded { serial, reason } => {
                    let home = picks.home();
                    if let Some(result) = picks.ended(serial, reason) {
                        if home {
                            ui.set_home_opened(result.and_then(|(place, folder)| {
                                crate::files::Folder::new(folder)
                                    .map(|folder| Home::new(folder).at(place))
                                    .map_err(|_| PickError::Failed)
                            }));
                        } else {
                            ui.set_file_picked(result.map(|(name, file)| {
                                PickedFile::new(name, crate::files::Granted(file))
                            }));
                        }
                    } else if Some(serial) == data_serial {
                        data_serial = None;
                        // Ended without a folder: none this session.
                        if crate::data::pending() {
                            crate::data::arrived(None);
                        }
                        ui.set_data_ready(!crate::data::unavailable());
                    } else {
                        let result = given.given_ended(serial, reason);
                        ui.set_file_opened(result.map(|(name, file)| {
                            PickedFile::new(name, crate::files::Granted(file))
                        }));
                    }
                }
                CompositorEvent::CloseRequested { serial } => {
                    // ADR-0033: an app with unsaved work will be asked
                    // first; nothing here keeps state yet.
                    window
                        .answer_close(serial, CloseDecision::Close)
                        .map_err(window_error)?;
                    return Ok(());
                }
                CompositorEvent::SurfaceClosed => return Ok(()),
                CompositorEvent::Configure {
                    width,
                    height,
                    serial,
                    state,
                    scale,
                } => {
                    ui.set_window_state(window_state(state));
                    if candidate
                        .as_ref()
                        .is_none_or(|surface| surface.configure != serial)
                    {
                        candidate = None;
                        match Surface::allocate(width, height, serial, !active.alternate, scale)
                            .and_then(|surface| {
                                surface.register(ep)?;
                                Ok(surface)
                            }) {
                            Ok(surface) => candidate = Some(surface),
                            Err(Error::NoMemory | Error::WouldBlock) => {}
                            Err(error) => return Err(error),
                        }
                    }
                    resizing = true;
                    dirty = candidate.is_some();
                }
                CompositorEvent::Presented { .. } | CompositorEvent::Discarded { .. } => {}
                CompositorEvent::DrawNext => {
                    awaiting_frame = false;
                    #[cfg(feature = "test-trace")]
                    if let Some(since) = state.stats.waiting.take() {
                        state.stats.credit += stats_now().saturating_sub(since);
                    }
                }
                _ => return Err(Error::InvalidArgument),
            }
            busy = true;
        }
        for _ in 0..INPUT_PER_PASS {
            match request(ep, ClientEvent::ReadKey)? {
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                event if input(ui, event) => busy = true,
                _ => return Err(Error::InvalidArgument),
            }
        }
        // The app wants a file dialog: ask at once, while the click or key
        // counts as recent. A window has one pick open at a time, so it
        // waits for the data folder's answer.
        if data_serial.is_none()
            && let Some(wanted) = ui.take_pick()
        {
            busy = true;
            let request = picks::request(&wanted);
            if wanted.is_order() {
                ui.set_opened_in_app(match request {
                    Some((request, _)) => {
                        let texts = picks::texts(&wanted, "");
                        picks::started(ask_pick(ep, request, &texts)?)
                    }
                    None => Err(PickError::Failed),
                });
                continue;
            }
            let started = match request {
                Some((request, extensions)) => {
                    let texts = picks::texts(&wanted, &extensions);
                    picks::answer(ask_pick(ep, request, &texts)?)
                }
                None => Err(PickError::Failed),
            };
            match started {
                Ok(serial) => picks.started(serial, wanted.home || wanted.system),
                Err(why) => ui.set_file_picked(Err(why)),
            }
        }
        // What was copied or cut is for the app's other windows too. If they do not hear of it, it is still here.
        if let Some(clip) = ui.take_clip() {
            busy = true;
            let (path, cut) = clip.unwrap_or_default();
            let asked = PickRequest::clip(cut);
            let texts = PickTexts {
                name: &path,
                ..PickTexts::NONE
            };
            if asked.valid(&texts) {
                ask_pick(ep, asked, &texts)?;
            }
        }
        // The title bar was used: ask at once, like for a file dialog. The
        // compositor may refuse, and then the window stays as it is.
        if let Some(command) = ui.take_window_command() {
            busy = true;
            let wish = match command {
                WindowCommand::Move => ClientEvent::RequestAction(WindowAction::Move),
                WindowCommand::Minimize => ClientEvent::RequestAction(WindowAction::Minimize),
                WindowCommand::Maximize => ClientEvent::RequestState(WindowState::Maximized),
                WindowCommand::Restore => ClientEvent::RequestState(WindowState::Normal),
            };
            match request(ep, wish)? {
                CompositorEvent::StateRequested
                | CompositorEvent::Rejected(Rejection::NotAllowed) => {}
                _ => return Err(Error::InvalidArgument),
            }
        }
        if ui.closed() {
            // The app asked to close: leaving drops the connection, and the
            // compositor removes the window.
            return Ok(());
        }
        dirty |= ui.dirty();
        #[cfg(feature = "test-trace")]
        if dirty && awaiting_frame && state.stats.waiting.is_none() {
            state.stats.waiting = Some(stats_now());
        }
        if dirty && !awaiting_frame && (!resizing || candidate.is_some()) {
            let target = candidate.as_mut().unwrap_or(&mut active);
            #[cfg(feature = "test-trace")]
            let started = stats_now();
            let damage = target.draw(ui)?;
            #[cfg(feature = "test-trace")]
            let drawn = stats_now();
            #[cfg(feature = "test-trace")]
            {
                state.stats.draw += drawn.saturating_sub(started);
            }
            let Some(damage) = damage else {
                // The app changed, its picture did not.
                #[cfg(feature = "test-trace")]
                trace(ui, state);
                dirty = false;
                continue;
            };
            let submit = ClientEvent::Submit {
                frame: serial,
                buffer: target.buffer,
                configure_serial: target.configure,
                damage,
            };
            let mut reply = request(ep, submit)?;
            if reply == CompositorEvent::Rejected(Rejection::UnknownBuffer) {
                target.register(ep)?;
                reply = request(ep, submit)?;
            }
            if reply == CompositorEvent::Rejected(Rejection::ResizeDeferred) && resizing {
                // A close prompt keeps the old frame. The compositor will
                // resend Configure, using the same staged buffer.
                active.fit(ui);
                dirty = false;
                continue;
            }
            if reply != (CompositorEvent::Released { frame: serial }) {
                return Err(Error::InvalidArgument);
            }
            #[cfg(feature = "test-trace")]
            {
                state.stats.submit += stats_now().saturating_sub(drawn);
                state.stats.frames += 1;
            }
            if let Some(mut surface) = candidate.take() {
                surface.configure = 0;
                active = surface;
                resizing = false;
            }
            awaiting_frame = true;
            state.frames += 1;
            if state.frames == 1 {
                let _ = libtoren::debug_write(state.program);
                let _ = libtoren::debug_write(": ready\n");
            }
            #[cfg(feature = "test-trace")]
            {
                let started = stats_now();
                trace(ui, state);
                state.stats.trace += stats_now().saturating_sub(started);
            }
            serial = serial.checked_add(1).ok_or(Error::InvalidArgument)?;
            dirty = false;
            busy = true;
        }
        if !busy {
            idle(state.notify, ui.next_timer());
        }
    }
}

/// The semantic tree after a frame that changed it, for the QEMU tests:
/// `<program>: semantics [Role "name" x,y,width,height flags] ...`, the
/// name as a Rust string literal, bounds in logical pixels relative to the
/// window's content, flags any of ` focused`, ` selected`, ` disabled`,
/// ` checked`
/// (`apps/toren_qemu.py` parses it). The desktop itself is called `desktop`, as Files may have windows too.
#[cfg(feature = "test-trace")]
fn trace<A: App>(ui: &Ui<A>, state: &mut State) {
    use core::fmt::Write;
    let mut line = String::new();
    for node in ui.semantics() {
        let b = node.bounds;
        let _ = write!(
            line,
            " [{:?} {:?} {},{},{},{}",
            node.role, node.name, b.x, b.y, b.width, b.height
        );
        for (on, flag) in [
            (node.focused, " focused"),
            (node.selected, " selected"),
            (node.disabled, " disabled"),
            (node.checked == Some(true), " checked"),
        ] {
            if on {
                line.push_str(flag);
            }
        }
        line.push(']');
    }
    if line != state.traced {
        // One write per line: in pieces, another process's output could land
        // inside the line and hide it from the tests. (`debug_write` still
        // splits a line over the kernel's 4096-byte limit.)
        let program = match ui.is_desktop() {
            true => "desktop",
            false => state.program,
        };
        let whole = alloc::format!("{program}: semantics{line}\n");
        let _ = libtoren::debug_write(&whole);
        state.traced = line;
    }
}

/// Sleep until the settings change, at most [`IDLE_MS`] and never past the
/// app's next timer (both on the kernel's monotonic clock).
fn idle(notify: Notification, timer: Option<Duration>) {
    let deadline = clock_get().map_or(Deadline::Now, |now| {
        let poll = now.saturating_add(IDLE_MS * 1_000_000);
        let timer = timer.map_or(u64::MAX, |t| {
            u64::try_from(t.as_nanos()).unwrap_or(u64::MAX)
        });
        let until = poll.min(timer);
        if until <= now {
            Deadline::Now
        } else {
            Deadline::At(until.min(u64::MAX - 1))
        }
    });
    let _ = notify.wait(deadline);
}

fn window_error(error: toren_gui_proto::toolkit::Error) -> Error {
    match error {
        toren_gui_proto::toolkit::Error::Ipc(error) => error,
        _ => Error::InvalidArgument,
    }
}

fn request(ep: Endpoint, event: ClientEvent) -> Result<CompositorEvent, Error> {
    exchange(ep, event, None)
}

/// Ask for a pick: the app's data folder, or a file dialog.
fn ask_pick(
    ep: Endpoint,
    request: PickRequest,
    texts: &PickTexts<'_>,
) -> Result<CompositorEvent, Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    ClientMessage::write_pick(&mut message, 0, request, texts)
        .map_err(|_| Error::InvalidArgument)?;
    ep.call(&mut message, Deadline::Never)?;
    let reply = CompositorMessage::read_ipc(&message).map_err(|_| Error::InvalidArgument)?;
    if reply.generation != 0 {
        return Err(Error::InvalidArgument);
    }
    Ok(reply.event)
}

/// A request whose answer may carry a capability and a file name
/// (`FileChosen`); the caller owns the capability.
fn request_with_handle(
    ep: Endpoint,
    event: ClientEvent,
) -> Result<(CompositorEvent, Option<Handle>, String), Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    ClientMessage {
        generation: 0,
        event,
    }
    .write_ipc(&mut message)
    .map_err(|_| Error::InvalidArgument)?;
    ep.call(&mut message, Deadline::Never)?;
    let (reply, handle) =
        CompositorMessage::read_with_attachment(&message).map_err(|_| Error::InvalidArgument)?;
    if reply.generation != 0 {
        if let Some(handle) = handle {
            drop(OwnedHandle::from_received(handle));
        }
        return Err(Error::InvalidArgument);
    }
    let name = chosen_name(message.bytes()).map_or_else(String::new, String::from);
    Ok((reply.event, handle, name))
}

fn exchange(
    ep: Endpoint,
    event: ClientEvent,
    memory: Option<Handle>,
) -> Result<CompositorEvent, Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let request = ClientMessage {
        generation: 0,
        event,
    };
    match memory {
        Some(handle) => request.write_registration(&mut message, handle),
        None => request.write_ipc(&mut message),
    }
    .map_err(|_| Error::InvalidArgument)?;
    ep.call(&mut message, Deadline::Never)?;
    let reply = CompositorMessage::read_ipc(&message).map_err(|_| Error::InvalidArgument)?;
    if reply.generation != 0 {
        return Err(Error::InvalidArgument);
    }
    Ok(reply.event)
}
