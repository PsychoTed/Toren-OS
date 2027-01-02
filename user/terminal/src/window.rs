// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: compositor protocol, keys to the shell, the shell's output
//! drawn with the console's font and colours.
//!
//! One notification wakes the loop for everything: the shell's output, a
//! new theme and the compositor's events (`SelectWake`, protocol 14). Each
//! turn drains the shell and the compositor, then draws only the characters
//! that changed and submits the rectangle around them.

use crate::{
    keys::{Action, Keys},
    pixels::{MAX_LENGTH, Pixels},
    screen::{Cell as Character, Color, MAX_COLS, MAX_ROWS, Screen, Shown},
};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get,
    console_host_bind, console_host_input, console_host_output, console_host_size, flags,
    mem_create, rights, startup::Startup,
};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};
use toren_gui::{CloseDecision, WindowControl};
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, MAX_ENCODED,
    PointerShape, Rejection, toolkit::WindowEndpoint,
};
use toren_keymap::Layout;

/// Longest sleep while nothing happens. Everything wakes the loop by
/// itself; this is how soon it notices that the compositor has died.
const IDLE_MS: u64 = 250;
/// The same while keys wait for the shell to make room: nothing tells.
const FULL_MS: u64 = 16;
/// How often to try again for the memory of a new size.
const STAGE_NS: u64 = 250_000_000;
/// The notification's bit for the shell's output (the theme has bit 1).
const OUTPUT: u64 = 1;
/// The notification's bit for the compositor's events.
const EVENTS: u64 = 1 << 2;
/// Keys typed faster than the shell reads wait here.
const PENDING_KEYS: usize = 256;

static mut SCREEN: Screen = Screen::new();
/// What the window's buffer holds, to draw only what differs.
static mut SHOWN: Shown = Shown::new();

/// The shell's side, as the window sees it.
struct Shell {
    host: Handle,
    wake: Notification,
    keys: [u32; PENDING_KEYS],
    queued: usize,
    /// The columns and rows that the shell's console was told.
    told: (usize, usize),
    /// The shell has ended: close the window once its output is shown.
    ended: bool,
}

impl Shell {
    /// Read all waiting output into `screen`. True if any came.
    fn drain(&mut self, screen: &mut Screen) -> Result<bool, Error> {
        let mut buf = [0u8; 1024];
        let mut any = false;
        let size = (screen.cols, screen.rows);
        if self.told != size {
            // At most `MAX_COLS` and `MAX_ROWS`.
            console_host_size(self.host, size.0 as u16, size.1 as u16)?;
            self.told = size;
        }
        loop {
            match console_host_output(self.host, &mut buf) {
                Ok(0) => return Ok(any),
                Ok(n) => {
                    // The kernel hands out whole characters only.
                    screen.write(core::str::from_utf8(&buf[..n]).unwrap_or("\u{fffd}"));
                    any = true;
                }
                Err(Error::PeerDead) => {
                    self.ended = true;
                    return Ok(any);
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn type_key(&mut self, key: u32) {
        if self.queued < PENDING_KEYS {
            self.keys[self.queued] = key;
            self.queued += 1;
        }
    }

    /// Give the shell what it has room for.
    fn flush(&mut self) -> Result<(), Error> {
        while self.queued > 0 && !self.ended {
            match console_host_input(self.host, &self.keys[..self.queued.min(32)]) {
                Ok(n) => {
                    self.keys.copy_within(n..self.queued, 0);
                    self.queued -= n;
                }
                Err(Error::WouldBlock) => return Ok(()),
                Err(Error::PeerDead) => self.ended = true,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

pub fn run(start: Startup<'_>, gui: Handle, host: Handle) -> Result<(), &'static str> {
    let recovery = start.capability("gui-reconnect").map(Endpoint);
    let wake = Notification::create().map_err(|_| "no notification")?;
    let notify = Notification(wake.handle());
    console_host_bind(host, Some((notify, OUTPUT)))
        .map_err(|_| "cannot bind the shell's output")?;
    // Follow the selected theme; a change wakes this loop.
    crate::theme::start(start.capability("settings-read"), notify);
    let mut shell = Shell {
        host,
        wake: notify,
        keys: [0; PENDING_KEYS],
        queued: 0,
        told: (0, 0),
        ended: false,
    };
    let mut keys = Keys::default();
    let started_with = Layout::from_name(start.args()).unwrap_or_default();
    keys.set_layout(crate::theme::chosen_layout().unwrap_or(started_with));
    let screen = &raw mut SCREEN;
    // SAFETY: only this entry owns the screen; its scrollback stays off the
    // small user stack.
    let screen = unsafe { &mut *screen };
    let shown = &raw mut SHOWN;
    // SAFETY: as above.
    let shown = unsafe { &mut *shown };
    let mut gui = OwnedHandle::from_received(gui);
    let result = loop {
        match session(Endpoint(gui.handle()), &mut shell, &mut keys, screen, shown) {
            Ok(()) => break Ok(()),
            Err(Error::PeerDead) => {
                let Some(endpoint) = recovery else {
                    break Ok(());
                };
                match reconnect(endpoint) {
                    Ok(Some(new_gui)) => {
                        gui = new_gui;
                        keys.key(0, false);
                    }
                    Ok(None) => break Ok(()),
                    Err(e) => break Err(e),
                }
            }
            Err(_) => break Err("window session failed"),
        }
    };
    let _ = console_host_bind(host, None);
    drop(wake);
    result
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

fn session(
    ep: Endpoint,
    shell: &mut Shell,
    keys: &mut Keys,
    screen: &mut Screen,
    shown: &mut Shown,
) -> Result<(), Error> {
    if request(ep, ClientEvent::Connect)? != CompositorEvent::Connected {
        return Err(Error::InvalidArgument);
    }
    let CompositorEvent::Configure {
        width,
        height,
        serial: 0,
        scale,
        ..
    } = request(ep, ClientEvent::NextEvent)?
    else {
        return Err(Error::InvalidArgument);
    };
    if request(ep, ClientEvent::NextEvent)? != CompositorEvent::DrawNext {
        return Err(Error::InvalidArgument);
    }
    let surface = Surface::allocate(width, height, 0, false, scale)?;
    // Size the text before the shell's first output is laid out.
    let (cols, rows) = surface.grid();
    screen.resize(cols, rows);
    let raise = shell.wake.0.derive(rights::SEND, flags::TRANSFERABLE)?;
    let select = ClientEvent::SelectWake { bits: EVENTS };
    if exchange(ep, select, Some(raise.handle()))? != CompositorEvent::WakeSelected {
        return Err(Error::InvalidArgument);
    }
    drop(raise);
    shown.forget();
    run_window(ep, shell, keys, surface, screen, shown)
}

struct Surface {
    memory: OwnedHandle,
    pixels: Option<Pixels>,
    damage: Damage,
    buffer: u64,
    configure: u64,
    alternate: bool,
    /// One character cell in buffer pixels: 8 x 16 logical pixels at the
    /// output's scale (protocol 11).
    cell: Cell,
    /// Around the text, in buffer pixels: the window's corners are round (ADR-0070).
    margin: u32,
}

/// A character cell's width and height in buffer pixels.
#[derive(Clone, Copy)]
struct Cell(u32, u32);

impl Cell {
    /// 8 x 16 logical pixels at `scale` percent; the compositor sizes the
    /// window in whole logical cells, so the buffer holds whole cells.
    fn at(scale: u16) -> Self {
        let scaled = |length: u32| length * u32::from(scale) / 100;
        Self(scaled(8), scaled(16))
    }
}

/// Logical pixels on each side of the text. Two of them are a cell's width, and its height, so the
/// text fills a window whose size is whole cells.
const MARGIN: u32 = 8;

impl Surface {
    fn allocate(
        width: u32,
        height: u32,
        configure: u64,
        alternate: bool,
        scale: u16,
    ) -> Result<Self, Error> {
        // Any size up to one pixel arena: the buffer follows the window,
        // so maximize and full screen fill the screen (ADR-0033 section
        // 8). Pixels right of the last column and below the last row, of
        // a size that is not whole cells or wider than the grid, show the
        // background.
        let cell = Cell::at(scale);
        let margin = MARGIN * u32::from(scale) / 100;
        if width < cell.0 + 2 * margin
            || height < 2 * cell.1 + 2 * margin
            || width as usize * height as usize * 4 > MAX_LENGTH
        {
            return Err(Error::InvalidArgument);
        }
        let length = (width * height * 4) as usize;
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
            cell,
            margin,
        })
    }

    /// Columns and rows of text in this buffer, at most the screen's.
    fn grid(&self) -> (usize, usize) {
        (
            (((self.damage.width - 2 * self.margin) / self.cell.0) as usize).min(MAX_COLS),
            (((self.damage.height - 2 * self.margin) / self.cell.1) as usize).min(MAX_ROWS),
        )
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

    /// Bring the buffer up to date with the screen. Returns the part that
    /// changed, `None` if nothing did.
    fn draw(&mut self, screen: &mut Screen, shown: &mut Shown) -> Result<Option<Damage>, Error> {
        let (cols, rows) = self.grid();
        if screen.cols != cols || screen.rows != rows {
            screen.resize(cols, rows);
        }
        if self.configure != 0 {
            // Not the buffer drawn last, and its first frame is a whole one.
            shown.forget();
        }
        let whole = shown.is_empty();
        let pixels = self.pixels.as_mut().ok_or(Error::InvalidArgument)?;
        // SAFETY: `allocate` created the object, and `register` passes on
        // nothing but a handle to read it.
        let pixels = unsafe { pixels.pixels_mut() }?;
        let changed = render(screen, shown, pixels, self.damage, self.cell, self.margin);
        Ok(if whole { Some(self.damage) } else { changed })
    }
}

/// A size the compositor asked for.
struct Asked {
    width: u32,
    height: u32,
    serial: u64,
    scale: u16,
}

impl Asked {
    /// A buffer of this size that the compositor knows.
    fn stage(&self, ep: Endpoint, alternate: bool) -> Result<Surface, Error> {
        let surface =
            Surface::allocate(self.width, self.height, self.serial, alternate, self.scale)?;
        surface.register(ep)?;
        Ok(surface)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(pixels) = self.pixels.take() {
            let _ = pixels.close();
        }
    }
}

/// A key from the compositor: to the shell, or the window's scrollback.
/// True if the view moved. A key for the shell changes nothing by itself:
/// its echo does.
fn on_key(
    code: u16,
    pressed: bool,
    keys: &mut Keys,
    shell: &mut Shell,
    screen: &mut Screen,
) -> bool {
    match keys.key(code, pressed) {
        Some(Action::Key(k)) => shell.type_key(k),
        Some(Action::PageUp) => return screen.scroll_by(true),
        Some(Action::PageDown) => return screen.scroll_by(false),
        None => {}
    }
    false
}

fn run_window(
    ep: Endpoint,
    shell: &mut Shell,
    keys: &mut Keys,
    mut active: Surface,
    screen: &mut Screen,
    shown: &mut Shown,
) -> Result<(), Error> {
    let mut window = WindowEndpoint::new(ep, 0);
    window.set_title("Terminal").map_err(window_error)?;
    // All of it is text.
    if request(ep, ClientEvent::SetPointer(PointerShape::Text))? != CompositorEvent::StateRequested
    {
        return Err(Error::InvalidArgument);
    }
    active.register(ep)?;
    if request(ep, ClientEvent::ReadKey)? != CompositorEvent::Rejected(Rejection::NoEvent) {
        return Err(Error::InvalidArgument);
    }

    let mut candidate: Option<Surface> = None;
    // The size the compositor asked for and has not got yet, and when to try for it.
    let mut wanted: Option<(Asked, u64)> = None;
    let mut awaiting_frame = false;
    let mut serial = 1u64;
    let mut dirty = true;
    let mut theme = crate::theme::selected();
    loop {
        let mut busy = false;
        // One chosen while the window is open applies to the next key.
        if let Some(layout) = crate::theme::chosen_layout() {
            keys.set_layout(layout);
        }
        if crate::theme::selected() != theme {
            theme = crate::theme::selected();
            shown.forget();
            dirty = true;
        }
        dirty |= shell.drain(screen)?;
        if shell.ended && !dirty {
            // Everything the shell wrote is on screen: `exit` closes the
            // window, as on any terminal.
            return Ok(());
        }
        // Window events (configure, close, frame credit), then keys.
        loop {
            match request(ep, ClientEvent::NextEvent)? {
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                CompositorEvent::KeyInput { code, pressed } => {
                    dirty |= on_key(code, pressed, keys, shell, screen);
                }
                CompositorEvent::CloseRequested { serial } => {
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
                    scale,
                    ..
                } => {
                    if candidate
                        .as_ref()
                        .is_none_or(|surface| surface.configure != serial)
                    {
                        candidate = None;
                    }
                    let extent = Asked {
                        width,
                        height,
                        serial,
                        scale,
                    };
                    wanted = Some((extent, 0));
                    dirty |= candidate.is_some();
                }
                CompositorEvent::Presented { .. } | CompositorEvent::Discarded { .. } => {}
                CompositorEvent::DrawNext => awaiting_frame = false,
                _ => return Err(Error::InvalidArgument),
            }
            busy = true;
        }
        for _ in 0..64 {
            match request(ep, ClientEvent::ReadKey)? {
                CompositorEvent::KeyInput { code, pressed } => {
                    dirty |= on_key(code, pressed, keys, shell, screen);
                    busy = true;
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                _ => return Err(Error::InvalidArgument),
            }
        }
        shell.flush()?;
        // Without memory for the new size the window goes on in the old one (GUI-072).
        if candidate.is_none()
            && let Some((extent, retry)) = &mut wanted
            && clock_get()? >= *retry
        {
            match extent.stage(ep, !active.alternate) {
                Ok(surface) => {
                    candidate = Some(surface);
                    dirty = true;
                }
                Err(Error::NoMemory | Error::WouldBlock) => {
                    *retry = clock_get()?.saturating_add(STAGE_NS);
                }
                Err(error) => return Err(error),
            }
        }
        if dirty && !awaiting_frame {
            let target = candidate.as_mut().unwrap_or(&mut active);
            let Some(damage) = target.draw(screen, shown)? else {
                // The shell wrote what was there already.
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
            if reply == CompositorEvent::Rejected(Rejection::ResizeDeferred) && wanted.is_some() {
                // A close prompt keeps the old frame. The compositor will
                // resend Configure, using the same staged buffer.
                let (cols, rows) = active.grid();
                screen.resize(cols, rows);
                shown.forget();
                dirty = false;
                continue;
            }
            if reply != (CompositorEvent::Released { frame: serial }) {
                return Err(Error::InvalidArgument);
            }
            if let Some(mut surface) = candidate.take() {
                surface.configure = 0;
                active = surface;
                wanted = None;
            }
            awaiting_frame = true;
            if serial == 1 {
                let _ = libtoren::debug_write("gui-terminal: ready\n");
            }
            serial = serial.checked_add(1).ok_or(Error::InvalidArgument)?;
            dirty = false;
            busy = true;
        }
        if !busy {
            idle(shell);
        }
    }
}

/// Sleep until something happens, at most [`IDLE_MS`].
fn idle(shell: &Shell) {
    let most = if shell.queued > 0 { FULL_MS } else { IDLE_MS };
    let deadline = clock_get().map_or(Deadline::Now, |now| {
        Deadline::At(now.saturating_add(most * 1_000_000).min(u64::MAX - 1))
    });
    let _ = shell.wake.wait(deadline);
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

fn exchange(
    ep: Endpoint,
    event: ClientEvent,
    capability: Option<Handle>,
) -> Result<CompositorEvent, Error> {
    let mut storage = [0; MAX_ENCODED];
    let mut message = Message::new(&mut storage)?;
    let request = ClientMessage {
        generation: 0,
        event,
    };
    match capability {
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

/// The console colours as theme roles (ADR-0028): the shell's SGR codes
/// mean the same in every theme.
fn rgb(palette: &toren_settings::Palette, color: Color) -> [u8; 3] {
    match color {
        Color::Normal => palette.text,
        Color::Bright => palette.text_bright,
        Color::Dim => palette.text_dim,
        Color::Green => palette.ok,
        Color::Cyan => palette.accent,
        Color::Yellow => palette.warning,
        Color::Red => palette.error,
    }
}

type Pixel = [u8; 4];

/// The palette's colours, as the buffer stores them.
struct Colors {
    theme: toren_settings::Palette,
    background: Pixel,
    cursor: Pixel,
}

fn bgra([red, green, blue]: [u8; 3]) -> Pixel {
    [blue, green, red, 0]
}

/// Draw what changed on the screen straight into the shared buffer: the
/// window may be as large as the output, so there is no private copy.
/// Returns the rectangle around the changed characters.
fn render(
    screen: &Screen,
    shown: &mut Shown,
    pixels: &mut [Pixel],
    Damage { width, height, .. }: Damage,
    size: Cell,
    margin: u32,
) -> Option<Damage> {
    let (width, start) = (width as usize, margin as usize);
    let theme = crate::theme::palette();
    let colors = Colors {
        background: bgra(theme.background),
        cursor: bgra(theme.text_bright),
        theme,
    };
    if shown.is_empty() {
        // The margin around the grid.
        let columns = start..start + screen.cols * size.0 as usize;
        let rows = start..start + screen.rows * size.1 as usize;
        for (y, line) in pixels
            .chunks_exact_mut(width)
            .take(height as usize)
            .enumerate()
        {
            if rows.contains(&y) {
                line[..columns.start].fill(colors.background);
                line[columns.end..].fill(colors.background);
            } else {
                line.fill(colors.background);
            }
        }
    }
    let changed = shown.update(screen, |row, column, character, cursor| {
        let at = (start + row * size.1 as usize) * width + start + column * size.0 as usize;
        draw_character(&mut pixels[at..], width, size, character, cursor, &colors);
    })?;
    Some(Damage {
        x: margin + changed.left as u32 * size.0,
        y: margin + changed.top as u32 * size.1,
        width: (changed.right - changed.left) as u32 * size.0,
        height: (changed.bottom - changed.top) as u32 * size.1,
    })
}

/// One character cell, whose top left pixel is the first of `pixels`.
fn draw_character(
    pixels: &mut [Pixel],
    stride: usize,
    Cell(cell_w, cell_h): Cell,
    character: Character,
    cursor: bool,
    colors: &Colors,
) {
    let (cell_w, cell_h) = (cell_w as usize, cell_h as usize);
    // The largest bitmap that fits the cell, centred in it.
    let (raster, glyph_h) = match cell_h {
        32.. => (RasterHeight::Size32, 32),
        24..32 => (RasterHeight::Size24, 24),
        20..24 => (RasterHeight::Size20, 20),
        _ => (RasterHeight::Size16, 16),
    };
    let top = (cell_h - glyph_h.min(cell_h)) / 2;
    let glyph = (character.ch != ' ').then(|| {
        get_raster(character.ch, FontWeight::Regular, raster)
            .or_else(|| get_raster('?', FontWeight::Regular, raster))
            .expect("basic Latin includes the fallback glyph")
    });
    let ink = bgra(rgb(&colors.theme, character.color));
    // The cursor: a line one logical pixel thick at the bottom of its cell.
    let line = cell_h - (cell_h / 16).max(1);
    for (y, row) in pixels.chunks_mut(stride).take(cell_h).enumerate() {
        let row = &mut row[..cell_w];
        if cursor && y >= line {
            row.fill(colors.cursor);
            continue;
        }
        row.fill(colors.background);
        let Some(glyph) = &glyph else { continue };
        let Some(coverage) = y.checked_sub(top).and_then(|y| glyph.rows().nth(y)) else {
            continue;
        };
        let left = cell_w.saturating_sub(glyph.width()) / 2;
        for (pixel, &cover) in row[left..].iter_mut().zip(coverage) {
            if cover != 0 {
                let cover = u16::from(cover);
                for (under, over) in pixel.iter_mut().zip(ink) {
                    *under =
                        ((u16::from(*under) * (255 - cover) + u16::from(over) * cover) / 255) as u8;
                }
            }
        }
    }
}
