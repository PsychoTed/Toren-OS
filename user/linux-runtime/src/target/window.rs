// SPDX-License-Identifier: MIT OR Apache-2.0
//! One window on Toren's desktop, with a picture that a Linux program drew: a client of the compositor
//! (`gui/proto`), as every Toren app is.

use super::PAGE;
use super::ranges::Range;
use super::windows::Memory;
use crate::picks::Pick;
use crate::pixels::{Scale, over, parts, window_place, window_units};
use alloc::vec::Vec;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, flags, mem_create,
    rights,
};
use toren_gui_proto::installed::is_windows_program;
use toren_gui_proto::{
    ClientEvent, ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage,
    LogicalSize, MAX_ENCODED, MAX_TITLE_BYTES, PickEnd, PickRequest, PickTexts, Rejection,
    SizeSpec, Title, WindowAction, WindowState, windows,
};
use toren_wayland::{Button, Content, Layer, PointerEvent, PointerShape, Rect, States, Wish};

const _: () = assert!(crate::pixels::PIXEL == toren_wayland::PIXEL);

/// Bytes of a pixel.
const PIXEL: u64 = 4;
/// So long the desktop has for a window that is to be maximized or to fill the screen, in nanoseconds. Then the program
/// hears that it stays as it is: the desktop says yes before it knows whether it can.
const ANSWER_TIME: u64 = 1_000_000_000;

/// How large a program wants its window, in its units.
#[derive(Clone, Copy, Default)]
pub struct Wanted {
    pub size: (u32, u32),
    pub least: (u32, u32),
    /// 0 for no limit.
    pub most: (u32, u32),
    /// The program draws the title bar itself, so the desktop does not.
    pub own_bar: bool,
}

/// Pixels that the compositor can read, and that programs cannot reach.
struct Surface {
    memory: OwnedHandle,
    range: Range,
    width: u32,
    height: u32,
    /// The compositor's number for the size that it answers, 0 for the size that the window has.
    configure: u64,
    /// The compositor's name for it.
    buffer: u64,
}

impl Surface {
    /// All black.
    fn new(width: u32, height: u32, configure: u64) -> Result<Surface, Error> {
        let len = u64::from(width) * u64::from(height) * PIXEL;
        let range = Range::new(len).ok_or(Error::NoMemory)?;
        let memory = mem_create(len.div_ceil(PAGE))?;
        // SAFETY: the range is this surface's alone, and long enough.
        let pages = unsafe { libtoren::mem_map_object(memory.handle(), range.start(), true)? };
        range.mapped(pages * PAGE);
        Ok(Surface {
            memory,
            range,
            width,
            height,
            configure,
            buffer: configure.checked_add(1).ok_or(Error::InvalidArgument)?,
        })
    }

    fn whole(&self) -> Damage {
        Damage {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    fn row(&self, x: u32, y: u32) -> *mut u32 {
        let place = u64::from(y) * u64::from(self.width) + u64::from(x);
        (self.range.start() + place * PIXEL) as *mut u32
    }

    /// Draw `part`, which is inside the content. Returns what changed here.
    fn draw(&mut self, content: &Content<'_, Memory>, part: Rect, scale: Scale) -> Option<Damage> {
        let damage = self.shows(part, scale)?;
        let layers = content.layers.iter();
        let layers = layers.filter_map(|layer| Some((layer, layer.covers(part, content.scale)?)));
        for (i, (layer, covered)) in layers.enumerate() {
            if i == 0 && covered != part {
                self.clear(damage);
            }
            if let Some(shown) = self.shows(covered, scale) {
                // Under the lowest picture is nothing that could be seen through it.
                let is_all = i == 0 || layer.picture.opaque;
                self.draw_layer(layer, content.scale, shown, scale, is_all);
            }
        }
        Some(damage)
    }

    /// Where this part of the content is here.
    fn shows(&self, part: Rect, scale: Scale) -> Option<Damage> {
        let columns = scale.shown(part.x..part.x.checked_add(part.width)?);
        let rows = scale.shown(part.y..part.y.checked_add(part.height)?);
        let (left, right) = (columns.start, columns.end.min(self.width));
        let (top, bottom) = (rows.start, rows.end.min(self.height));
        (left < right && top < bottom).then(|| Damage {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    /// `to` is inside the surface, and shows only pixels that the layer covers.
    fn draw_layer(
        &mut self,
        layer: &Layer<'_, Memory>,
        units: u32,
        to: Damage,
        scale: Scale,
        is_all: bool,
    ) {
        let picture = &layer.picture;
        let first = picture.memory.start() + u64::from(picture.offset);
        let is_same = scale.is_same() && picture.scale == units && picture.stretch.is_none();
        let source = |x: u32, y: u32| layer.source(scale.source(x), scale.source(y), units);
        // They are the same for all rows, and each can take some divisions.
        let columns: Vec<usize> = if is_all && is_same {
            Vec::new()
        } else {
            let all = to.x..to.x + to.width;
            all.map(|x| source(x, to.y).0 as usize).collect()
        };
        for y in to.y..to.y + to.height {
            let (left, row) = source(to.x, y);
            let line = (first + u64::from(row) * u64::from(picture.stride)) as *const u32;
            let into = self.row(to.x, y);
            // SAFETY: `into` has `to.width` pixels. The sources of the shown pixels are in the picture, whose rows
            // are mapped, and a multiple of four bytes is not promised. The program can write there meanwhile: then
            // the window shows some mixture.
            unsafe {
                if is_all && is_same {
                    let line = line.cast::<u8>().add(left as usize * 4);
                    core::ptr::copy(line, into.cast(), to.width as usize * 4);
                    continue;
                }
                for (x, from) in columns.iter().enumerate() {
                    let pixel = line.add(*from).read_unaligned();
                    let into = into.add(x);
                    into.write(if is_all {
                        pixel
                    } else {
                        over(pixel, into.read())
                    });
                }
            }
        }
    }

    fn clear(&mut self, part: Damage) {
        for y in part.y..part.y + part.height {
            // SAFETY: the part is inside the surface.
            unsafe { self.row(part.x, y).write_bytes(0, part.width as usize) };
        }
    }

    /// Black where a picture of this size does not reach.
    fn clear_outside(&mut self, width: u32, height: u32) {
        for y in 0..self.height {
            let from = if y < height { width.min(self.width) } else { 0 };
            // SAFETY: `from..self.width` is inside the row.
            unsafe {
                self.row(from, y)
                    .write_bytes(0, (self.width - from) as usize)
            };
        }
    }

    /// As much of `old` as there is room for.
    fn take_over(&mut self, old: &Surface) {
        let width = self.width.min(old.width) as usize;
        for y in 0..self.height.min(old.height) {
            // SAFETY: both rows are that long, and the surfaces have memory of their own.
            unsafe { core::ptr::copy_nonoverlapping(old.row(0, y), self.row(0, y), width) };
        }
    }
}

/// What a program is told about its window.
#[derive(Clone, Copy, Debug)]
pub struct Told {
    /// In its units.
    pub size: (u32, u32),
    pub states: States,
}

/// What came from the compositor since the last look.
#[derive(Default)]
pub struct News {
    pub told: Option<Told>,
    /// It has another scale: there is nothing in its pixels until the program's picture is drawn again.
    pub rescaled: bool,
    /// What the user did with the mouse in it, and where, in 256ths of the program's units.
    pub mouse: Vec<([i32; 2], PointerEvent)>,
    /// Scancodes, and whether the key is down. 0 for a new start without any.
    pub keys: Vec<(u16, bool)>,
    /// The user wants to close the window.
    pub close: bool,
    /// The user has closed it without asking the program.
    pub closed: bool,
    /// The dialog for files is over ([`ToplevelWindow::pick`]). It gives those that the user picked.
    pub picked: Option<Picked>,
}

pub enum Picked {
    Files(Vec<OwnedHandle>),
    Cancelled,
    Failed,
}

pub struct ToplevelWindow {
    endpoint: OwnedHandle,
    active: Surface,
    /// For a new size, until the compositor has taken it.
    next: Option<Surface>,
    /// A new size that there was no memory for yet.
    wanted: Option<(u32, u32, u64)>,
    /// The compositor waits with the new size.
    deferred: bool,
    /// The screen's scale, in the parts that programs count in.
    scale: u32,
    /// It changed since the last picture was drawn.
    rescaled: bool,
    /// The size of the program's last picture, in the window's pixels.
    picture: (u32, u32),
    damage: Option<Damage>,
    /// The compositor takes a picture.
    room: bool,
    frame: u64,
    state: WindowState,
    /// The program asked for another state, and is told by then how the window is, also if it is as before. Without an
    /// answer it waits: Firefox draws nothing any more.
    owes: Option<u64>,
    focused: bool,
    minimized: bool,
    /// What the user has picked in the dialog that is open.
    chosen: Vec<OwnedHandle>,
    /// What the mouse looks like over it.
    shape: toren_gui_proto::PointerShape,
}

/// Ask the compositor. `None` is an empty answer.
fn ask(
    endpoint: Handle,
    event: ClientEvent,
    capability: Option<Handle>,
) -> Result<Option<CompositorEvent>, Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let request = ClientMessage {
        generation: 0,
        event,
    };
    match capability {
        Some(capability) => request.write_registration(&mut message, capability),
        None => request.write_ipc(&mut message),
    }
    .map_err(|_| Error::InvalidArgument)?;
    let (answer, _) = call(endpoint, message)?;
    Ok(answer)
}

/// Send the request. Only a file that the user picked comes with a capability.
fn call(
    endpoint: Handle,
    mut message: Message<'_>,
) -> Result<(Option<CompositorEvent>, Option<OwnedHandle>), Error> {
    Endpoint(endpoint).call(&mut message, Deadline::Never)?;
    let mut file = None;
    for handle in message.caps() {
        file = Some(OwnedHandle::from_received(handle));
    }
    if message.bytes().is_empty() {
        return Ok((None, None));
    }
    let answer = CompositorMessage::decode(message.bytes()).map_err(|_| Error::InvalidArgument)?;
    Ok((Some(answer.event), file))
}

/// An answer that can only be this one.
fn expect(answer: Option<CompositorEvent>, expected: CompositorEvent) -> Result<(), Error> {
    if answer == Some(expected) {
        Ok(())
    } else {
        Err(Error::InvalidArgument)
    }
}

fn size_spec(wanted: Wanted) -> SizeSpec {
    let size = |(width, height)| LogicalSize { width, height };
    let whole = SizeSpec {
        default: size(wanted.size),
        min: size((wanted.least.0.max(1), wanted.least.1.max(1))),
        max: size(wanted.most),
        uses_escape: true,
        own_title: wanted.own_bar,
    };
    if whole.valid() {
        return whole;
    }
    // Limits that do not fit its own picture.
    SizeSpec {
        min: size((1, 1)),
        max: size((0, 0)),
        ..whole
    }
}

/// The part of a title that Toren has room for.
fn title(text: &str) -> Title {
    let end = text.floor_char_boundary(MAX_TITLE_BYTES);
    Title::new(&text[..end]).unwrap_or(Title::EMPTY)
}

impl ToplevelWindow {
    /// `None` if the desktop has no room for one more. `events` is raised with `bits` when there is something to
    /// [`look`](Self::look) for.
    pub fn open(
        server: Endpoint,
        wanted: Wanted,
        name: &str,
        events: Notification,
        bits: u64,
    ) -> Result<Option<ToplevelWindow>, Error> {
        let mut storage = [0; windows::MAX_ENCODED];
        let mut message = Message::new(&mut storage)?;
        let len = windows::Request::Open.encode(message.buffer_mut());
        message.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
        server.call(&mut message, Deadline::Never)?;
        let endpoint = message.caps().map(OwnedHandle::from_received).next();
        let Some(endpoint) = endpoint else {
            return Ok(None);
        };
        let ep = endpoint.handle();
        expect(
            ask(ep, ClientEvent::Connect, None)?,
            CompositorEvent::Connected,
        )?;
        let spec = size_spec(wanted);
        if !spec.valid() {
            return Err(Error::InvalidArgument);
        }
        expect(
            ask(ep, ClientEvent::RequestSize(spec), None)?,
            CompositorEvent::SizeRequested,
        )?;
        let Some(CompositorEvent::Configure {
            width,
            height,
            serial: 0,
            state,
            scale,
        }) = ask(ep, ClientEvent::NextEvent, None)?
        else {
            return Err(Error::InvalidArgument);
        };
        expect(
            ask(ep, ClientEvent::NextEvent, None)?,
            CompositorEvent::DrawNext,
        )?;
        let active = Surface::new(width, height, 0)?;
        let mut window = ToplevelWindow {
            endpoint,
            active,
            next: None,
            wanted: None,
            deferred: false,
            scale: parts(scale.into()),
            rescaled: false,
            picture: (0, 0),
            damage: None,
            room: true,
            frame: 1,
            state,
            owes: None,
            focused: false,
            minimized: false,
            chosen: Vec::new(),
            shape: toren_gui_proto::PointerShape::Arrow,
        };
        window.set_title(name)?;
        register(ep, &window.active)?;
        let raise = events.0.derive(rights::SEND, flags::TRANSFERABLE)?;
        let select = ClientEvent::SelectWake { bits };
        expect(
            ask(ep, select, Some(raise.handle()))?,
            CompositorEvent::WakeSelected,
        )?;
        expect(
            ask(ep, ClientEvent::SelectPointer, None)?,
            CompositorEvent::PointerSelected,
        )?;
        match ask(ep, ClientEvent::SelectActivity, None)? {
            Some(CompositorEvent::Activity { focused, minimized }) => {
                (window.focused, window.minimized) = (focused, minimized);
            }
            _ => return Err(Error::InvalidArgument),
        }
        Ok(Some(window))
    }

    pub fn set_title(&mut self, name: &str) -> Result<(), Error> {
        let set = ClientEvent::SetTitle(title(name));
        expect(
            ask(self.endpoint.handle(), set, None)?,
            CompositorEvent::TitleSet,
        )
    }

    pub fn set_pointer(&mut self, shape: PointerShape) -> Result<(), Error> {
        let shape = match shape {
            PointerShape::Arrow => toren_gui_proto::PointerShape::Arrow,
            PointerShape::Text => toren_gui_proto::PointerShape::Text,
            PointerShape::Hand => toren_gui_proto::PointerShape::Hand,
            PointerShape::Horizontal => toren_gui_proto::PointerShape::Horizontal,
            PointerShape::Vertical => toren_gui_proto::PointerShape::Vertical,
            PointerShape::Falling => toren_gui_proto::PointerShape::Falling,
            PointerShape::Rising => toren_gui_proto::PointerShape::Rising,
        };
        if shape == self.shape {
            return Ok(());
        }
        expect(
            ask(self.endpoint.handle(), ClientEvent::SetPointer(shape), None)?,
            CompositorEvent::StateRequested,
        )?;
        self.shape = shape;
        Ok(())
    }

    /// The compositor refuses what does not follow on something that the user did. The answer comes with
    /// [`look`](Self::look).
    pub fn ask_for(&mut self, wish: Wish, now: u64) -> Result<(), Error> {
        let is = |state| self.state == state;
        let event = match wish {
            Wish::Maximize(true) => ClientEvent::RequestState(WindowState::Maximized),
            Wish::Fullscreen(true) => ClientEvent::RequestState(WindowState::Fullscreen),
            Wish::Maximize(false) if is(WindowState::Maximized) => {
                ClientEvent::RequestState(WindowState::Normal)
            }
            Wish::Fullscreen(false) if is(WindowState::Fullscreen) => {
                ClientEvent::RequestState(WindowState::Normal)
            }
            Wish::Move => ClientEvent::RequestAction(WindowAction::Move),
            Wish::Minimize => ClientEvent::RequestAction(WindowAction::Minimize),
            // Every window has edges of Toren's to drag.
            Wish::Resize => return Ok(()),
            Wish::Maximize(false) | Wish::Fullscreen(false) => {
                self.owes = Some(now);
                return Ok(());
            }
        };
        let answer = ask(self.endpoint.handle(), event, None)?;
        if matches!(wish, Wish::Maximize(_) | Wish::Fullscreen(_)) {
            let waits = answer == Some(CompositorEvent::StateRequested);
            self.owes = Some(now.saturating_add(if waits { ANSWER_TIME } else { 0 }));
        }
        Ok(())
    }

    /// Open Toren's dialog for files over the window. `false` if the compositor refuses, as it does when the user did
    /// nothing in the window just before.
    pub fn pick(&mut self, pick: &Pick) -> Result<bool, Error> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage)?;
        ClientMessage::write_pick(&mut message, 0, pick.request, &pick.texts())
            .map_err(|_| Error::InvalidArgument)?;
        self.chosen.clear();
        let (answer, _) = call(self.endpoint.handle(), message)?;
        Ok(matches!(answer, Some(CompositorEvent::PickStarted { .. })))
    }

    /// Show the user this folder in Downloads. Returns whether the desktop does.
    pub fn show_folder(&mut self, name: &str) -> Result<bool, Error> {
        self.ask(PickRequest::show_folder(), name)
    }

    /// Open this file, a path in Downloads, in the program for its kind. One that is a program for Windows starts, if the user says yes
    /// to it. Returns whether the desktop goes on with it.
    pub fn open_file(&mut self, path: &str) -> Result<bool, Error> {
        let request = match is_windows_program(path) {
            true => PickRequest::start_file(),
            false => PickRequest::open_in_app(),
        };
        self.ask(request, path)
    }

    /// Something that the desktop does without an answer.
    fn ask(&mut self, request: PickRequest, name: &str) -> Result<bool, Error> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage)?;
        let texts = PickTexts {
            name,
            ..PickTexts::NONE
        };
        ClientMessage::write_pick(&mut message, 0, request, &texts)
            .map_err(|_| Error::InvalidArgument)?;
        let (answer, _) = call(self.endpoint.handle(), message)?;
        Ok(matches!(answer, Some(CompositorEvent::StateRequested)))
    }

    /// The next event, and the file that comes with it.
    fn next_event(&self) -> Result<(Option<CompositorEvent>, Option<OwnedHandle>), Error> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage)?;
        let request = ClientMessage {
            generation: 0,
            event: ClientEvent::NextEvent,
        };
        request
            .write_ipc(&mut message)
            .map_err(|_| Error::InvalidArgument)?;
        call(self.endpoint.handle(), message)
    }

    /// Whether it gets the keys.
    pub fn has_focus(&self) -> bool {
        self.focused
    }

    /// Whether nobody can see it.
    pub fn is_minimized(&self) -> bool {
        self.minimized
    }

    /// The scale that a program should draw for, in parts of a pixel for each of its units.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// The window as the program is to know it.
    pub fn told(&self) -> Told {
        let surface = self.next.as_ref().unwrap_or(&self.active);
        let (mut states, scale) = (States::default(), self.scale);
        if self.focused {
            states = states | States::ACTIVE;
        }
        match self.state {
            WindowState::Maximized => states = states | States::MAXIMIZED,
            WindowState::Fullscreen => states = states | States::FULLSCREEN,
            WindowState::Normal | WindowState::Tiled | WindowState::Desktop => {}
        }
        Told {
            size: (
                window_units(surface.width, scale),
                window_units(surface.height, scale),
            ),
            states,
        }
    }

    /// Draw what changed in the program's pictures. The caller submits it.
    pub fn paint(&mut self, content: &Content<'_, Memory>, changed: &[Rect]) {
        let scale = Scale {
            picture: content.scale.max(1),
            window: self.scale,
        };
        let shown = (
            scale.shown(0..content.width).end,
            scale.shown(0..content.height).end,
        );
        let surface = self.next.as_mut().unwrap_or(&mut self.active);
        if shown != self.picture {
            self.picture = shown;
            surface.clear_outside(shown.0, shown.1);
            self.damage = Some(surface.whole());
        }
        for part in changed {
            if let Some(part) = surface.draw(content, *part, scale) {
                self.damage = Some(self.damage.map_or(part, |old| both(old, part)));
            }
        }
    }

    /// Nothing is on its way to the screen.
    pub fn is_idle(&self) -> bool {
        self.room && self.damage.is_none()
    }

    /// When the program is to be told how the window is, if nothing happens before.
    pub fn owes(&self) -> Option<u64> {
        self.owes
    }

    pub fn look(&mut self, now: u64) -> Result<News, Error> {
        let mut news = News::default();
        let ep = self.endpoint.handle();
        // Keys and the mouse have a queue of their own. It is first: what the window had to know before, such as
        // that it has the focus, is in the other one by then.
        while let Some(event) = ask(ep, ClientEvent::ReadKey, None)? {
            match event {
                CompositorEvent::Pointer { x, y, event } => {
                    let place = [x, y].map(|n| window_place(n, self.scale));
                    news.mouse.push((place, for_program(event)));
                }
                CompositorEvent::KeyInput { code, pressed } => news.keys.push((code, pressed)),
                _ => break,
            }
        }
        loop {
            let (event, file) = self.next_event()?;
            match event {
                None | Some(CompositorEvent::Rejected(Rejection::NoEvent)) => break,
                Some(CompositorEvent::SurfaceClosed) => {
                    news.closed = true;
                    return Ok(news);
                }
                Some(CompositorEvent::FileChosen { .. }) => self.chosen.extend(file),
                Some(CompositorEvent::PickEnded { reason, .. }) => {
                    let files = core::mem::take(&mut self.chosen);
                    news.picked = Some(match reason {
                        PickEnd::Done if !files.is_empty() => Picked::Files(files),
                        PickEnd::Cancelled => Picked::Cancelled,
                        _ => Picked::Failed,
                    });
                }
                Some(CompositorEvent::DrawNext) => self.room = true,
                Some(CompositorEvent::CloseRequested { serial }) => {
                    // The program decides, and may ask the user first. A second try offers to end it.
                    let decision = CloseDecision::Pending;
                    ask(ep, ClientEvent::CloseAnswer { serial, decision }, None)?;
                    news.close = true;
                }
                Some(CompositorEvent::Activity { focused, minimized }) => {
                    self.minimized = minimized;
                    if focused != self.focused {
                        self.focused = focused;
                        news.told = Some(self.told());
                    }
                }
                Some(CompositorEvent::Configure {
                    width,
                    height,
                    serial,
                    state,
                    scale,
                }) => {
                    let before = core::mem::replace(&mut self.scale, parts(scale.into()));
                    self.rescaled |= before != self.scale;
                    self.state = state;
                    self.wanted = Some((width, height, serial));
                    self.deferred = false;
                    if self.resize()? {
                        self.owes = None;
                        news.told = Some(self.told());
                    }
                }
                Some(_) => {}
            }
        }
        if self.wanted.is_some() && self.resize()? {
            self.owes = None;
            news.told = Some(self.told());
        }
        if self.owes.is_some_and(|due| due <= now) {
            self.owes = None;
            news.told = Some(self.told());
        }
        if self.wanted.is_none() {
            news.rescaled = core::mem::take(&mut self.rescaled);
        }
        Ok(news)
    }

    /// Get pixels for the new size. Returns whether there is one, and memory for it.
    fn resize(&mut self) -> Result<bool, Error> {
        let Some((width, height, serial)) = self.wanted else {
            return Ok(false);
        };
        if self.next.as_ref().map(|next| next.configure) == Some(serial) {
            self.wanted = None;
            return Ok(true);
        }
        self.next = None;
        let made = Surface::new(width, height, serial).and_then(|surface| {
            register(self.endpoint.handle(), &surface)?;
            Ok(surface)
        });
        match made {
            Ok(mut surface) => {
                surface.take_over(&self.active);
                self.damage = Some(surface.whole());
                (self.next, self.wanted) = (Some(surface), None);
                Ok(true)
            }
            Err(Error::NoMemory | Error::WouldBlock) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// There was no memory for a new size, so [`look`](Self::look) should be called again soon.
    pub fn is_short(&self) -> bool {
        self.wanted.is_some()
    }

    /// Give the compositor what changed, if it takes it.
    pub fn submit(&mut self) -> Result<(), Error> {
        let Some(damage) = self.damage.filter(|_| self.room && !self.deferred) else {
            return Ok(());
        };
        let ep = self.endpoint.handle();
        let surface = self.next.as_ref().unwrap_or(&self.active);
        let frame = self.frame;
        let submit = ClientEvent::Submit {
            frame,
            buffer: surface.buffer,
            configure_serial: surface.configure,
            // An answer to a new size is always all of it.
            damage: if surface.configure == 0 {
                damage
            } else {
                surface.whole()
            },
        };
        let mut answer = ask(ep, submit, None)?;
        if answer == Some(CompositorEvent::Rejected(Rejection::UnknownBuffer)) {
            register(ep, surface)?;
            answer = ask(ep, submit, None)?;
        }
        match answer {
            Some(CompositorEvent::Released { frame: taken }) if taken == frame => {}
            Some(CompositorEvent::Rejected(Rejection::ResizeDeferred)) => {
                // The same size comes again.
                self.deferred = true;
                return Ok(());
            }
            // Closed meanwhile: `look` says so.
            None | Some(CompositorEvent::SurfaceClosed) => return Ok(()),
            _ => return Err(Error::InvalidArgument),
        }
        if let Some(mut next) = self.next.take() {
            next.configure = 0;
            self.active = next;
        }
        self.frame += 1;
        (self.room, self.damage) = (false, None);
        Ok(())
    }
}

fn for_program(event: toren_gui_proto::PointerEvent) -> PointerEvent {
    use toren_gui_proto::{PointerButton, PointerEvent as Theirs};
    let button = |button| match button {
        PointerButton::Left => Button::Left,
        PointerButton::Right => Button::Right,
        PointerButton::Middle => Button::Middle,
    };
    match event {
        Theirs::Motion => PointerEvent::Motion,
        Theirs::Press(which) => PointerEvent::Button(button(which), true),
        Theirs::Release(which) => PointerEvent::Button(button(which), false),
        Theirs::Wheel(steps) => PointerEvent::Wheel(steps),
        Theirs::Leave => PointerEvent::Leave,
    }
}

fn register(endpoint: Handle, surface: &Surface) -> Result<(), Error> {
    let to_read = rights::READ | rights::MAP;
    let readable = surface.memory.handle();
    let readable = readable.derive(to_read, flags::TRANSFERABLE)?;
    let buffer = surface.buffer;
    let register = ClientEvent::RegisterBuffer { buffer };
    match ask(endpoint, register, Some(readable.handle()))? {
        Some(CompositorEvent::BufferRegistered { buffer: known }) if known == buffer => Ok(()),
        Some(CompositorEvent::Rejected(Rejection::BufferBudget)) => Err(Error::WouldBlock),
        _ => Err(Error::InvalidArgument),
    }
}

/// The smallest rectangle around both, which are inside a surface.
fn both(a: Damage, b: Damage) -> Damage {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Damage {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}
