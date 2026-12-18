// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    editor::{Editor, MAX_COLS, MAX_ROWS},
    pixels::{Pixels, TERMINAL_BYTES},
};
use core::sync::atomic::{AtomicU8, Ordering};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, OwnedHandle, flags, mem_create, rights,
    startup::Startup,
};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};
use toren_gui::{CloseDecision, WindowControl};
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, Damage, MAX_ENCODED, Rejection,
    toolkit::WindowEndpoint,
};
use toren_settings::{Key, Theme, Value};

static mut EDITOR: Editor = Editor::new();
static mut FRAME: [u8; TERMINAL_BYTES] = [0; TERMINAL_BYTES];
static mut CELLS: [[char; MAX_COLS]; MAX_ROWS] = [[' '; MAX_COLS]; MAX_ROWS];
/// The selected theme (ADR-0028 section 5), read at start and after each
/// command, so `theme set` here applies at once and a change made
/// elsewhere applies after the next command.
static THEME: AtomicU8 = AtomicU8::new(Theme::Night as u8);

fn refresh_theme(settings: Option<toren_settings::Client>) {
    let Some(client) = settings else { return };
    let Ok(now) = libtoren::clock_get() else {
        return;
    };
    if let Ok((Value::Theme(theme), _)) =
        client.get(Key::Theme, Deadline::At(now.saturating_add(200_000_000)))
    {
        THEME.store(theme as u8, Ordering::Relaxed);
    }
}

pub fn run(start: Startup<'_>, gui: Handle) -> Result<(), &'static str> {
    let fs = start.capability("tfs").map(Endpoint);
    let recovery = start.capability("gui-reconnect").map(Endpoint);
    let settings = start
        .capability("settings")
        .map(|handle| toren_settings::Client(Endpoint(handle)));
    let frame = &raw mut FRAME;
    let editor = &raw mut EDITOR;
    // SAFETY: Only this single-threaded process entry uses its private staging buffer.
    let frame = unsafe { &mut *frame };
    // SAFETY: Only this entry owns the editor. Its bounded scrollback stays
    // off the four-page user stack so TFS requests retain their stack space.
    let editor = unsafe { &mut *editor };
    if start.args() == "se" {
        editor.set_swedish();
    }
    refresh_theme(settings);
    let mut gui = OwnedHandle::from_received(gui);
    loop {
        match session(Endpoint(gui.handle()), fs, settings, frame, editor) {
            Ok(()) => break,
            Err(Error::PeerDead) => {
                let Some(endpoint) = recovery else { break };
                let Some(new_gui) = reconnect(endpoint)? else {
                    break;
                };
                gui = new_gui;
                editor.key(0, false);
            }
            Err(_) => return Err("window session failed"),
        }
    }
    Ok(())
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
    fs: Option<Endpoint>,
    settings: Option<toren_settings::Client>,
    frame: &mut [u8; TERMINAL_BYTES],
    editor: &mut Editor,
) -> Result<(), Error> {
    if request(ep, ClientEvent::Connect)? != CompositorEvent::Connected {
        return Err(Error::InvalidArgument);
    }
    let CompositorEvent::Configure {
        width,
        height,
        serial: 0,
        ..
    } = request(ep, ClientEvent::NextEvent)?
    else {
        return Err(Error::InvalidArgument);
    };
    if request(ep, ClientEvent::NextEvent)? != CompositorEvent::DrawNext {
        return Err(Error::InvalidArgument);
    }
    let surface = Surface::allocate(width, height, 0, false)?;
    run_window(ep, fs, settings, surface, frame, editor)
}

struct Surface {
    memory: OwnedHandle,
    pixels: Option<Pixels>,
    damage: Damage,
    buffer: u64,
    configure: u64,
    alternate: bool,
}

impl Surface {
    fn allocate(width: u32, height: u32, configure: u64, alternate: bool) -> Result<Self, Error> {
        if width < 8
            || width as usize > MAX_COLS * 8
            || !width.is_multiple_of(8)
            || height < 32
            || height as usize > MAX_ROWS * 16
            || !height.is_multiple_of(16)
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
        })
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

    fn draw(&mut self, editor: &mut Editor, frame: &mut [u8]) -> Result<(), Error> {
        let Damage { width, height, .. } = self.damage;
        if editor.cols != (width / 8) as usize || editor.rows != (height / 16) as usize {
            editor.resize((width / 8) as usize, (height / 16) as usize);
        }
        let frame = &mut frame[..(width * height * 4) as usize];
        render(editor, frame);
        self.pixels
            .as_mut()
            .ok_or(Error::InvalidArgument)?
            .upload(frame)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(pixels) = self.pixels.take() {
            let _ = pixels.close();
        }
    }
}

fn run_window(
    ep: Endpoint,
    fs: Option<Endpoint>,
    settings: Option<toren_settings::Client>,
    mut active: Surface,
    frame: &mut [u8],
    editor: &mut Editor,
) -> Result<(), Error> {
    let mut window = WindowEndpoint::new(ep, 0);
    window.set_title("Terminal").map_err(window_error)?;
    active.register(ep)?;
    if request(ep, ClientEvent::ReadKey)? != CompositorEvent::Rejected(Rejection::NoEvent) {
        return Err(Error::InvalidArgument);
    }

    let mut pending = None;
    let mut candidate = None;
    let mut resizing = false;
    let mut awaiting_frame = false;
    let mut serial = 1u64;
    let mut dirty = true;
    loop {
        let event = match pending.take() {
            Some(event) => event,
            None => request(ep, ClientEvent::NextEvent)?,
        };
        match event {
            CompositorEvent::KeyInput { code, pressed } => {
                if editor.key(code, pressed) {
                    run_command(editor, fs, settings);
                }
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
                ..
            } => {
                if candidate
                    .as_ref()
                    .is_none_or(|surface: &Surface| surface.configure != serial)
                {
                    candidate = None;
                    match Surface::allocate(width, height, serial, !active.alternate).and_then(
                        |surface| {
                            surface.register(ep)?;
                            Ok(surface)
                        },
                    ) {
                        Ok(surface) => candidate = Some(surface),
                        Err(Error::NoMemory | Error::WouldBlock) => {}
                        Err(error) => return Err(error),
                    }
                }
                resizing = true;
                dirty = candidate.is_some();
            }
            // The outcome is followed by DrawNext. A new submit is only
            // allowed once that credit has been delivered.
            CompositorEvent::Presented { .. } | CompositorEvent::Discarded { .. } => continue,
            CompositorEvent::DrawNext => awaiting_frame = false,
            CompositorEvent::Rejected(Rejection::NoEvent) => {}
            _ => return Err(Error::InvalidArgument),
        }

        // Drain a bounded batch before painting, so a burst still yields a frame.
        for _ in 0..64 {
            match request(ep, ClientEvent::ReadKey)? {
                CompositorEvent::KeyInput { code, pressed } => {
                    if editor.key(code, pressed) {
                        run_command(editor, fs, settings);
                    }
                    dirty = true;
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                _ => return Err(Error::InvalidArgument),
            }
        }
        if dirty && !awaiting_frame && (!resizing || candidate.is_some()) {
            let target = candidate.as_mut().unwrap_or(&mut active);
            target.draw(editor, frame)?;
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
                editor.resize(
                    (active.damage.width / 8) as usize,
                    (active.damage.height / 16) as usize,
                );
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
        } else {
            pending = Some(request(ep, ClientEvent::WaitEvent)?);
        }
    }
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

fn run_command(
    editor: &mut Editor,
    fs: Option<Endpoint>,
    settings: Option<toren_settings::Client>,
) {
    let mut line = [0; 1024];
    let command = editor.take_line(&mut line);
    editor.output("$ ");
    editor.output(command);
    editor.output("\n");
    match command.trim() {
        "" => {}
        "help" => editor.output("help ls cat write mkdir rm settings theme\nPgUp/PgDn scroll\n"),
        _ if command.trim() == "settings" || command.trim().starts_with("settings ") => {
            run_settings(editor, settings, command);
            editor.finish_output();
        }
        _ if command.trim() == "theme" || command.trim().starts_with("theme ") => {
            run_theme(editor, settings, command);
            editor.finish_output();
        }
        _ => {
            crate::target::execute(fs, command, &mut |text| editor.output(text));
            editor.finish_output();
        }
    }
    refresh_theme(settings);
}

/// `theme list | set <name> | reset` (ADR-0028 section 7, item 5).
fn run_theme(editor: &mut Editor, client: Option<toren_settings::Client>, command: &str) {
    let mut words = command.split_ascii_whitespace().skip(1);
    let value = match (words.next(), words.next(), words.next()) {
        (Some("list"), None, None) => {
            let current = Theme::from_raw(THEME.load(Ordering::Relaxed));
            for theme in Theme::ALL {
                editor.output(if theme == current { "* " } else { "  " });
                editor.output(theme.name());
                editor.output("\n");
            }
            return;
        }
        (Some("set"), Some(name), None) => match Key::Theme.parse(name) {
            Some(value) => value,
            None => {
                editor.output("theme: unknown theme (see theme list)\n");
                return;
            }
        },
        (Some("reset"), None, None) => Key::Theme.default_value(),
        _ => {
            editor.output("usage: theme list | theme set <name> | theme reset\n");
            return;
        }
    };
    let Some(client) = client else {
        editor.output("theme: settings service missing\n");
        return;
    };
    let Ok(now) = libtoren::clock_get() else {
        editor.output("theme: clock unavailable\n");
        return;
    };
    match client.set(value, Deadline::At(now.saturating_add(9_000_000_000))) {
        Ok(_) => {
            if let Value::Theme(theme) = value {
                THEME.store(theme as u8, Ordering::Relaxed);
                editor.output("theme: ");
                editor.output(theme.name());
                editor.output("\n");
            }
        }
        Err(_) => editor.output("theme: request failed\n"),
    }
}

fn run_settings(editor: &mut Editor, client: Option<toren_settings::Client>, command: &str) {
    let mut words = command.split_ascii_whitespace();
    words.next();
    let usage = "usage: settings get <key> | settings set <key> <value> | settings reset <key>\n";
    let (Some(action), Some(key)) = (words.next(), words.next().and_then(Key::from_name)) else {
        editor.output(usage);
        return;
    };
    let Some(client) = client else {
        editor.output("settings: service missing\n");
        return;
    };
    let Ok(now) = libtoren::clock_get() else {
        editor.output("settings: clock unavailable\n");
        return;
    };
    let deadline = Deadline::At(now.saturating_add(9_000_000_000).min(u64::MAX - 1));
    let value = words.next();
    let result = match (action, value, words.next()) {
        ("get", None, None) => client.get(key, deadline).map(|(value, _)| {
            use core::fmt::Write;
            struct Text<'a>(&'a mut Editor);
            impl Write for Text<'_> {
                fn write_str(&mut self, text: &str) -> core::fmt::Result {
                    self.0.output(text);
                    Ok(())
                }
            }
            let _ = writeln!(Text(editor), "{value}");
        }),
        ("reset", None, None) => client
            .set(key.default_value(), deadline)
            .map(|_| editor.output("settings: reset\n")),
        ("set", Some(text), None) => {
            let Some(value) = key.parse(text) else {
                editor.output("settings: invalid value\n");
                return;
            };
            client
                .set(value, deadline)
                .map(|_| editor.output("settings: saved\n"))
        }
        _ => {
            editor.output(usage);
            return;
        }
    };
    if result.is_err() {
        editor.output("settings: request failed\n");
    }
}

fn render(editor: &Editor, frame: &mut [u8]) {
    const CELL_W: usize = 8;
    const CELL_H: usize = 16;
    let width = editor.cols * CELL_W;
    let cells = &raw mut CELLS;
    // SAFETY: this is staging memory owned by the single terminal thread.
    let cells = unsafe { &mut *cells };
    let theme = Theme::from_raw(THEME.load(Ordering::Relaxed)).palette();
    let [red, green, blue] = theme.background;
    for pixel in frame.as_chunks_mut::<4>().0 {
        *pixel = [blue, green, red, 0];
    }
    let cursor = editor.screen_into(cells);
    for (row, cells) in cells[..editor.rows].iter().enumerate() {
        for (column, &ch) in cells[..editor.cols].iter().enumerate() {
            if ch == ' ' {
                continue;
            }
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16)
                .or_else(|| get_raster('?', FontWeight::Regular, RasterHeight::Size16))
                .expect("basic Latin includes the fallback glyph");
            for y in 0..CELL_H {
                for x in 0..CELL_W {
                    let ink = glyph.pixel(x, y).unwrap_or(0);
                    let offset = ((row * CELL_H + y) * width + column * CELL_W + x) * 4;
                    for (dst, &bright) in frame[offset..offset + 3]
                        .iter_mut()
                        .zip(theme.text.iter().rev())
                    {
                        let ink = u16::from(ink);
                        *dst =
                            ((u16::from(*dst) * (255 - ink) + u16::from(bright) * ink) / 255) as u8;
                    }
                }
            }
        }
    }
    if let Some(column) = cursor {
        let start = ((editor.rows * CELL_H - 1) * width + column * CELL_W) * 4;
        for pixel in frame[start..start + CELL_W * 4].as_chunks_mut::<4>().0 {
            let [red, green, blue] = theme.text_bright;
            *pixel = [blue, green, red, 0];
        }
    }
}
