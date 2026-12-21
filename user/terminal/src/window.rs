// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: compositor protocol, keys to the shell, the shell's output
//! drawn with the console's font and colours.
//!
//! The GUI protocol answers one call at a time per window, and a parked
//! `WaitEvent` cannot be woken by the shell's output, so this loop polls:
//! it drains the shell's output and the compositor's events, draws, then
//! sleeps on the output notification for at most [`IDLE_MS`].

use crate::{
    keys::{Action, Keys},
    pixels::{MAX_LENGTH, Pixels},
    screen::{Color, MAX_COLS, MAX_ROWS, Screen},
};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, clock_get,
    console_host_bind, console_host_input, console_host_output, flags, mem_create, rights,
    startup::Startup,
};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};
use toren_gui::{CloseDecision, WindowControl};
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, MAX_ENCODED, Rejection,
    toolkit::WindowEndpoint,
};

/// Longest sleep between polls of the compositor while nothing happens.
const IDLE_MS: u64 = 16;
/// The output notification's bit.
const OUTPUT: u64 = 1;
/// Keys typed faster than the shell reads wait here.
const PENDING_KEYS: usize = 256;

static mut SCREEN: Screen = Screen::new();

/// The shell's side, as the window sees it.
struct Shell {
    host: Handle,
    wake: Notification,
    keys: [u32; PENDING_KEYS],
    queued: usize,
    /// The shell has ended: close the window once its output is shown.
    ended: bool,
}

impl Shell {
    /// Read all waiting output into `screen`. True if any came.
    fn drain(&mut self, screen: &mut Screen) -> Result<bool, Error> {
        let mut buf = [0u8; 1024];
        let mut any = false;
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
        ended: false,
    };
    let mut keys = Keys::default();
    if start.args() == "se" {
        keys.set_swedish();
    }
    let screen = &raw mut SCREEN;
    // SAFETY: only this entry owns the screen; its scrollback stays off the
    // small user stack.
    let screen = unsafe { &mut *screen };
    let mut gui = OwnedHandle::from_received(gui);
    let result = loop {
        match session(Endpoint(gui.handle()), &mut shell, &mut keys, screen) {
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
    run_window(ep, shell, keys, surface, screen)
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
        if width < cell.0
            || height < 2 * cell.1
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
        })
    }

    /// Columns and rows of text in this buffer, at most the screen's.
    fn grid(&self) -> (usize, usize) {
        (
            ((self.damage.width / self.cell.0) as usize).min(MAX_COLS),
            ((self.damage.height / self.cell.1) as usize).min(MAX_ROWS),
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

    fn draw(&mut self, screen: &mut Screen) -> Result<(), Error> {
        let Damage { width, height, .. } = self.damage;
        let (cols, rows) = self.grid();
        if screen.cols != cols || screen.rows != rows {
            screen.resize(cols, rows);
        }
        let pixels = self.pixels.as_mut().ok_or(Error::InvalidArgument)?;
        render(screen, pixels, (width, height), self.cell)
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
fn on_key(code: u16, pressed: bool, keys: &mut Keys, shell: &mut Shell, screen: &mut Screen) {
    match keys.key(code, pressed) {
        Some(Action::Key(k)) => shell.type_key(k),
        Some(Action::PageUp) => screen.scroll_by(true),
        Some(Action::PageDown) => screen.scroll_by(false),
        None => {}
    }
}

fn run_window(
    ep: Endpoint,
    shell: &mut Shell,
    keys: &mut Keys,
    mut active: Surface,
    screen: &mut Screen,
) -> Result<(), Error> {
    let mut window = WindowEndpoint::new(ep, 0);
    window.set_title("Terminal").map_err(window_error)?;
    active.register(ep)?;
    if request(ep, ClientEvent::ReadKey)? != CompositorEvent::Rejected(Rejection::NoEvent) {
        return Err(Error::InvalidArgument);
    }

    let mut candidate: Option<Surface> = None;
    let mut resizing = false;
    let mut awaiting_frame = false;
    let mut serial = 1u64;
    let mut dirty = true;
    let mut theme = crate::theme::selected();
    loop {
        let mut busy = false;
        if crate::theme::selected() != theme {
            theme = crate::theme::selected();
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
                    on_key(code, pressed, keys, shell, screen);
                    dirty = true;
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
                CompositorEvent::DrawNext => awaiting_frame = false,
                _ => return Err(Error::InvalidArgument),
            }
            busy = true;
        }
        for _ in 0..64 {
            match request(ep, ClientEvent::ReadKey)? {
                CompositorEvent::KeyInput { code, pressed } => {
                    on_key(code, pressed, keys, shell, screen);
                    dirty = true;
                    busy = true;
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                _ => return Err(Error::InvalidArgument),
            }
        }
        shell.flush()?;
        if dirty && !awaiting_frame && (!resizing || candidate.is_some()) {
            let target = candidate.as_mut().unwrap_or(&mut active);
            target.draw(screen)?;
            let submit = ClientEvent::Submit {
                frame: serial,
                buffer: target.buffer,
                configure_serial: target.configure,
                damage: target.damage,
            };
            let mut reply = request(ep, submit)?;
            if reply == CompositorEvent::Rejected(Rejection::UnknownBuffer) {
                target.register(ep)?;
                reply = request(ep, submit)?;
            }
            if reply == CompositorEvent::Rejected(Rejection::ResizeDeferred) && resizing {
                // A close prompt keeps the old frame. The compositor will
                // resend Configure, using the same staged buffer.
                let (cols, rows) = active.grid();
                screen.resize(cols, rows);
                dirty = false;
                continue;
            }
            if reply != (CompositorEvent::Released { frame: serial }) {
                return Err(Error::InvalidArgument);
            }
            if let Some(mut surface) = candidate.take() {
                surface.configure = 0;
                active = surface;
                resizing = false;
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

/// Sleep until the shell writes, at most [`IDLE_MS`].
fn idle(shell: &Shell) {
    let deadline = clock_get().map_or(Deadline::Now, |now| {
        Deadline::At(now.saturating_add(IDLE_MS * 1_000_000).min(u64::MAX - 1))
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

/// Draw the screen straight into the shared buffer, each pixel once: the
/// window may be as large as the output, so there is no private copy.
fn render(
    screen: &Screen,
    pixels: &mut Pixels,
    (width, height): (u32, u32),
    Cell(cell_w, cell_h): Cell,
) -> Result<(), Error> {
    let (width, height) = (width as usize, height as usize);
    let (cell_w, cell_h) = (cell_w as usize, cell_h as usize);
    // The largest bitmap that fits the cell, centred in it.
    let (raster, glyph_h) = match cell_h {
        32.. => (RasterHeight::Size32, 32),
        24..32 => (RasterHeight::Size24, 24),
        20..24 => (RasterHeight::Size20, 20),
        _ => (RasterHeight::Size16, 16),
    };
    let top = (cell_h - glyph_h.min(cell_h)) / 2;
    let theme = crate::theme::palette();
    let bgra = |[red, green, blue]: [u8; 3]| [blue, green, red, 0];
    let background = bgra(theme.background);
    let cursor = screen.cursor();
    // The cursor: a line one logical pixel thick at the bottom of its cell.
    let thickness = (cell_h / 16).max(1);
    let (text_w, text_h) = (screen.cols * cell_w, screen.rows * cell_h);
    for row in 0..screen.rows {
        for column in 0..screen.cols {
            let cell = screen.cell(row, column);
            let glyph = (cell.ch != ' ').then(|| {
                get_raster(cell.ch, FontWeight::Regular, raster)
                    .or_else(|| get_raster('?', FontWeight::Regular, raster))
                    .expect("basic Latin includes the fallback glyph")
            });
            let ink_rgb = rgb(&theme, cell.color);
            let left = glyph
                .as_ref()
                .map_or(0, |glyph| cell_w.saturating_sub(glyph.width()) / 2);
            let under_cursor = cursor == Some((column, row));
            for y in 0..cell_h {
                let line = (row * cell_h + y) * width + column * cell_w;
                if under_cursor && y >= cell_h - thickness {
                    for x in 0..cell_w {
                        pixels.put(line + x, bgra(theme.text_bright))?;
                    }
                    continue;
                }
                for x in 0..cell_w {
                    let ink = glyph.as_ref().map_or(0, |glyph| {
                        u16::from(
                            x.checked_sub(left)
                                .zip(y.checked_sub(top))
                                .and_then(|(x, y)| glyph.pixel(x, y))
                                .unwrap_or(0),
                        )
                    });
                    let mut pixel = background;
                    if ink != 0 {
                        for (dst, &bright) in pixel[..3].iter_mut().zip(ink_rgb.iter().rev()) {
                            *dst = ((u16::from(*dst) * (255 - ink) + u16::from(bright) * ink) / 255)
                                as u8;
                        }
                    }
                    pixels.put(line + x, pixel)?;
                }
            }
        }
    }
    // The margin right of the grid and below it.
    for y in 0..height {
        let from = if y < text_h { text_w } else { 0 };
        for x in from..width {
            pixels.put(y * width + x, background)?;
        }
    }
    Ok(())
}
