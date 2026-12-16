// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    editor::{COLS, Editor, ROWS},
    pixels::{BYTES, DAMAGE, PAGES, Pixels},
};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, OwnedHandle, flags, mem_create, rights,
    startup::Startup,
};
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster};
use toren_gui::{CloseDecision, WindowControl};
use toren_gui_proto::{
    ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, MAX_ENCODED, Rejection,
    toolkit::WindowEndpoint,
};

static mut EDITOR: Editor = Editor::new();
static mut FRAME: [u8; BYTES] = [0; BYTES];

pub fn run(start: Startup<'_>, gui: Handle) -> Result<(), &'static str> {
    let fs = start.capability("tfs").map(Endpoint);
    let recovery = start.capability("gui-reconnect").map(Endpoint);
    let memory = mem_create(PAGES).map_err(|_| "allocate pixels")?;
    // SAFETY: The terminal is single-threaded and never uses the fixed pixel arena elsewhere.
    let mut pixels = unsafe { Pixels::map(memory.handle(), true) }.map_err(|_| "map pixels")?;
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
    let mut gui = OwnedHandle::from_received(gui);
    loop {
        match session(
            Endpoint(gui.handle()),
            fs,
            &memory,
            &mut pixels,
            frame,
            editor,
        ) {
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
    pixels.close().map_err(|_| "unmap pixels")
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
    memory: &OwnedHandle,
    pixels: &mut Pixels,
    frame: &mut [u8; BYTES],
    editor: &mut Editor,
) -> Result<(), Error> {
    if request(ep, ClientEvent::Connect)? != CompositorEvent::Connected
        || !matches!(request(ep, ClientEvent::NextEvent)?,
            CompositorEvent::Configure { width, height, serial: 0, .. }
            if width == DAMAGE.width && height == DAMAGE.height)
        || request(ep, ClientEvent::NextEvent)? != CompositorEvent::DrawNext
    {
        return Err(Error::InvalidArgument);
    }
    let mut window = WindowEndpoint::new(ep, 0);
    window.set_title("Terminal").map_err(window_error)?;
    register(ep, memory)?;
    if request(ep, ClientEvent::ReadKey)? != CompositorEvent::Rejected(Rejection::NoEvent) {
        return Err(Error::InvalidArgument);
    }

    let mut pending = None;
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
                    run_command(editor, fs);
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
            CompositorEvent::Configure { .. }
            | CompositorEvent::DrawNext
            | CompositorEvent::Presented { .. }
            | CompositorEvent::Discarded { .. } => continue,
            CompositorEvent::Rejected(Rejection::NoEvent) => {}
            _ => return Err(Error::InvalidArgument),
        }

        // Drain a bounded batch before painting, so a burst still yields a frame.
        for _ in 0..64 {
            match request(ep, ClientEvent::ReadKey)? {
                CompositorEvent::KeyInput { code, pressed } => {
                    if editor.key(code, pressed) {
                        run_command(editor, fs);
                    }
                    dirty = true;
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => break,
                _ => return Err(Error::InvalidArgument),
            }
        }
        if dirty {
            render(editor, frame);
            pixels.upload(frame)?;
            let submit = ClientEvent::Submit {
                frame: serial,
                buffer: 1,
                configure_serial: 0,
                damage: DAMAGE,
            };
            let mut reply = request(ep, submit)?;
            if reply == CompositorEvent::Rejected(Rejection::UnknownBuffer) {
                register(ep, memory)?;
                reply = request(ep, submit)?;
            }
            if reply != (CompositorEvent::Released { frame: serial }) {
                return Err(Error::InvalidArgument);
            }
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

fn register(ep: Endpoint, memory: &OwnedHandle) -> Result<(), Error> {
    let readable = memory
        .handle()
        .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)?;
    if exchange(
        ep,
        ClientEvent::RegisterBuffer { buffer: 1 },
        Some(readable.handle()),
    )? != (CompositorEvent::BufferRegistered { buffer: 1 })
    {
        return Err(Error::InvalidArgument);
    }
    Ok(())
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

fn run_command(editor: &mut Editor, fs: Option<Endpoint>) {
    let mut line = [0; 1024];
    let command = editor.take_line(&mut line);
    editor.output("$ ");
    editor.output(command);
    editor.output("\n");
    match command.trim() {
        "" => {}
        "help" => editor.output("help ls cat write mkdir rm\nPgUp/PgDn scroll\n"),
        _ => {
            crate::target::execute(fs, command, &mut |text| editor.output(text));
            editor.finish_output();
        }
    }
}

fn render(editor: &Editor, frame: &mut [u8; BYTES]) {
    const CELL_W: usize = 8;
    const CELL_H: usize = 16;
    const WIDTH: usize = DAMAGE.width as usize;
    const _: () = assert!(COLS * CELL_W == WIDTH && ROWS * CELL_H == DAMAGE.height as usize);
    let theme = toren_gui::Theme::default();
    let [red, green, blue] = theme.background;
    for pixel in frame.as_chunks_mut::<4>().0 {
        *pixel = [blue, green, red, 0];
    }
    let (screen, cursor) = editor.screen();
    for (row, cells) in screen.iter().enumerate() {
        for (column, &ch) in cells.iter().enumerate() {
            if ch == ' ' {
                continue;
            }
            let glyph = get_raster(ch, FontWeight::Regular, RasterHeight::Size16)
                .or_else(|| get_raster('?', FontWeight::Regular, RasterHeight::Size16))
                .expect("basic Latin includes the fallback glyph");
            for y in 0..CELL_H {
                for x in 0..CELL_W {
                    let ink = glyph.pixel(x, y).unwrap_or(0);
                    let offset = ((row * CELL_H + y) * WIDTH + column * CELL_W + x) * 4;
                    for (dst, &bright) in frame[offset..offset + 3]
                        .iter_mut()
                        .zip(theme.normal.iter().rev())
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
        let start = ((ROWS * CELL_H - 1) * WIDTH + column * CELL_W) * 4;
        for pixel in frame[start..start + CELL_W * 4].as_chunks_mut::<4>().0 {
            *pixel = [0xff, 0xff, 0xff, 0];
        }
    }
}
