// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;

#[cfg(target_os = "none")]
mod display;

#[cfg(any(target_os = "none", test))]
mod desktop;

#[cfg(any(target_os = "none", test))]
mod placement;

#[cfg(any(target_os = "none", test))]
mod buffers;

#[cfg(any(target_os = "none", test))]
mod close;
#[cfg(any(target_os = "none", test))]
mod compositor;
#[cfg(any(target_os = "none", test))]
mod resize;

#[cfg(any(target_os = "none", test))]
mod connections;

#[cfg(any(target_os = "none", test))]
mod input;

#[cfg(any(target_os = "none", test))]
mod sak;

#[cfg(any(target_os = "none", test))]
mod title;

#[cfg(target_os = "none")]
mod target {
    use super::compositor::{Client, Compositor, CopyResult, PixelTransport};
    use super::connections::{
        ConnectionStatus, INPUT_READY, SessionError, endpoint_bit, finish_disconnect, finish_reply,
        receive_error, serve_connections,
    };
    use super::display::Display;
    use super::input::{Keyboard, Update, drain_batch};
    use super::pixels::{BYTES, DAMAGE, Pixels, ROW};
    use super::placement::{Action, HEIGHT, Placement, Point, TASK, TITLE, WIDTH};
    use super::sak::KeyEvent;
    use core::cell::Cell;
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, ReplyToken,
        clock_get, debug_write, input_bind, input_read, rights, startup::Startup,
    };
    use toren_gui_proto::{
        ClientEvent, ClientMessage, CompositorEvent, Damage, Output, Rejection, Title, WindowState,
    };

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        match run_session(start) {
            Ok(()) => 0,
            Err(error) => {
                let message = match error {
                    SessionError::Runtime => "gui-control-server: FAIL\n",
                    SessionError::Input => "gui-control-server: input failure (exit 2)\n",
                };
                let _ = debug_write(message);
                error.exit_code()
            }
        }
    }

    fn run_session(start: Startup<'_>) -> Result<(), SessionError> {
        if start.args() == "--desktop" {
            return run_desktop(start);
        }
        #[cfg(feature = "test-budget")]
        let _ = debug_write("gui-control-server: test buffer budget=3\n");
        let mut connections = [const { None }; 8];
        let input = if let Some(handle) = start.capability("gui-control") {
            connections[0] = Some(Connection::new(handle, 0)?);
            None
        } else {
            for (index, name) in [
                "client1", "client2", "client3", "client4", "client5", "client6", "client7",
                "client8",
            ]
            .iter()
            .enumerate()
            {
                if let Some(handle) = start.capability(name) {
                    connections[index] = Some(Connection::new(handle, index as u64)?);
                }
            }
            Some(start.capability("input").ok_or(SessionError::Input)?)
        };
        if connections.iter().all(Option::is_none) {
            return Err(Error::InvalidArgument.into());
        }
        let display = if input.is_some() {
            let handle = start.capability("display").ok_or(Error::InvalidArgument)?;
            let slots = connections.iter().rposition(Option::is_some).unwrap_or(0) + 1;
            Some(Display::map(handle, slots)?)
        } else {
            None
        };
        // SAFETY: There is one entry invocation and no other thread or
        // access to the private staging buffer.
        let snapshot = &raw mut SNAPSHOT;
        let windows = &raw mut WINDOWS;
        // SAFETY: This sole entry invocation owns all cached window pixels.
        let windows = unsafe { &mut *windows };
        let snapshot = unsafe { &mut *snapshot };
        #[cfg(feature = "test-budget")]
        if let Some(display) = &display {
            if display.present(usize::MAX, snapshot) != Err(Error::InvalidArgument) {
                return Err(Error::InvalidArgument.into());
            }
            let _ = debug_write("gui-control-server: out-of-range window rejected\n");
        }
        let managed = if start.args() == "--managed" {
            let display = display.as_ref().ok_or(Error::InvalidArgument)?;
            let output = display.output();
            let count = connections
                .iter()
                .rposition(Option::is_some)
                .ok_or(Error::InvalidArgument)?
                + 1;
            Some(Managed {
                layout: Placement::new(output.width, output.height, count)
                    .ok_or(Error::InvalidArgument)?,
                desktop: super::desktop::Desktop::new(display)?,
                titles: [None; 8],
            })
        } else {
            None
        };
        let mut pixels = NativePixels {
            displays: display.as_slice(),
            snapshot,
            windows,
            visible: [WindowView::Normal; 8],
            managed,
        };
        serve(&mut connections, input, &mut pixels)
    }

    fn run_desktop(start: Startup<'_>) -> Result<(), SessionError> {
        let input = start.capability("input").ok_or(SessionError::Input)?;
        let screen = start.capability("display").ok_or(Error::InvalidArgument)?;
        let display = Display::map(screen, 0)?;
        let notification = Notification::create()?;
        let ready = Notification(notification.handle());
        require_input(input, input_bind(input, Some((ready, INPUT_READY))))?;

        let mut desktop = super::desktop::Desktop::new(&display)?;
        let scratch = &raw mut SNAPSHOT;
        // SAFETY: This entry owns the staging buffer for the lifetime of the desktop.
        let scratch = unsafe { &mut *scratch };
        let trusted = Cell::new(false);
        let mut keyboard = Keyboard::default();
        let _ = debug_write("gui-desktop: ready\n");
        loop {
            let deadline = if trusted.get() {
                Deadline::Never
            } else {
                Deadline::At(desktop.refresh_clock(&display, clock_get()?, scratch)?)
            };
            match ready.wait(deadline) {
                Ok(bits) if bits & INPUT_READY != 0 => {
                    let more = drain_input(
                        input,
                        &mut keyboard,
                        core::slice::from_ref(&display),
                        &trusted,
                        |_| Ok(()),
                    )
                    .map_err(|_| input_failure(input))?;
                    if more {
                        ready.signal(INPUT_READY)?;
                    }
                }
                Ok(_) | Err(Error::TimedOut) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    struct Connection {
        endpoint: Endpoint,
        client: Client,
        waiting: Option<ReplyToken>,
    }

    impl Connection {
        fn new(handle: Handle, id: u64) -> Result<Self, Error> {
            let client =
                Client::new(id, 0, DAMAGE.width, DAMAGE.height).ok_or(Error::InvalidArgument)?;
            Ok(Self {
                endpoint: Endpoint(handle),
                client,
                waiting: None,
            })
        }
    }

    fn serve(
        connections: &mut [Option<Connection>],
        input: Option<Handle>,
        pixels: &mut NativePixels<'_>,
    ) -> Result<(), SessionError> {
        let owned_notification = Notification::create()?;
        let notification = Notification(owned_notification.handle());
        // SAFETY: The one server invocation owns this registry for the
        // lifetime of the process. Keep it off the four-page user stack.
        let compositor = &raw mut COMPOSITOR;
        let mut service = (unsafe { &mut *compositor }, pixels);
        let mut window_serial = 0u64;
        let mut selected = if service.1.managed.is_some() {
            usize::MAX
        } else {
            0
        };
        // The codec rejects oversized titles with Malformed, so receive
        // the entire ABI-bounded message before applying the protocol limit.
        let mut storage = [0; libtoren::wire::MAX_MESSAGE];
        let mut keyboard = Keyboard::default();
        let trusted = Cell::new(false);
        let displays = service.1.displays;
        for (index, connection) in connections.iter().enumerate() {
            if let Some(connection) = connection {
                connection
                    .endpoint
                    .bind(Some((notification, endpoint_bit(index)?)))?;
            }
        }
        if let Some(handle) = input {
            require_input(
                handle,
                input_bind(handle, Some((notification, INPUT_READY))),
            )?;
        }
        let keep_desktop = service.1.managed.is_some();
        serve_connections(
            connections,
            keep_desktop,
            &mut service,
            |blocking, slots, (compositor, pixels)| -> Result<u64, SessionError> {
                let clock_deadline = if !trusted.get()
                    && let (Some(display), Some(managed)) =
                        (pixels.displays.first(), pixels.managed.as_mut())
                {
                    let deadline =
                        managed
                            .desktop
                            .refresh_clock(display, clock_get()?, pixels.snapshot)?;
                    let cursor = managed.layout.cursor();
                    if cursor.0.saturating_add(4) > display.output().width - WIDTH
                        && cursor.1.saturating_add(4) > managed.layout.panel_y()
                    {
                        Managed::draw_cursor(display, cursor)?;
                    }
                    Some(deadline)
                } else {
                    None
                };
                let deadline = if blocking {
                    if trusted.get() {
                        Deadline::Never
                    } else {
                        slots
                            .iter()
                            .flatten()
                            .filter_map(|c| c.client.deadline())
                            .chain(clock_deadline)
                            .min()
                            .map_or(Deadline::Never, Deadline::At)
                    }
                } else {
                    Deadline::Now
                };
                let result = notification.wait(deadline);
                #[cfg(feature = "test-trace")]
                if blocking {
                    // Trace every return from a blocking wait, including errors.
                    let _ = debug_write("gui-control-server: wake\n");
                }
                let mut bits = match result {
                    Err(Error::WouldBlock) if !blocking => 0,
                    Err(Error::TimedOut) => 0,
                    result => result?,
                };
                if bits & INPUT_READY != 0
                    && let Some(handle) = input
                {
                    // The shared wait services input before dispatching client
                    // requests, including frame submissions, in this pass.
                    let mut shown = pixels.visible;
                    let previous = pixels.managed.as_ref().map(|managed| {
                        (
                            managed.layout.cursor(),
                            core::array::from_fn(|slot| managed.layout.origin(slot)),
                        )
                    });
                    let mut pointer_changed = false;
                    let more = drain_input(handle, &mut keyboard, displays, &trusted, |event| {
                        match event {
                            Update::KeyChanged(key) => {
                                if pixels.managed.is_none()
                                    || (slots
                                        .get(selected)
                                        .and_then(Option::as_ref)
                                        .is_some_and(|slot| !slot.client.closed())
                                        && key.scancode != 0x43)
                                {
                                    window_key(
                                        slots,
                                        compositor,
                                        &mut selected,
                                        &mut window_serial,
                                        key,
                                        &mut shown,
                                    )?;
                                }
                            }
                            Update::PointerMove { axis, delta } => {
                                if let Some(managed) = pixels.managed.as_mut() {
                                    managed.layout.motion(axis, delta);
                                    pointer_changed = true;
                                }
                            }
                            Update::PointerButton { pressed } => {
                                if let Some(managed) = pixels.managed.as_mut() {
                                    let old_focus = managed.layout.focus();
                                    let action = managed.layout.button(pressed);
                                    let focus = managed.layout.focus();
                                    selected = focus.unwrap_or(usize::MAX);
                                    if focus != old_focus {
                                        for slot in [old_focus, focus].into_iter().flatten() {
                                            if let Some(connection) = &mut slots[slot] {
                                                connection.client.clear_keys();
                                            }
                                        }
                                    }
                                    if let Action::Close(slot) = action
                                        && let Some(connection) = &mut slots[slot]
                                    {
                                        window_serial = window_serial
                                            .checked_add(1)
                                            .ok_or(Error::InvalidArgument)?;
                                        connection
                                            .client
                                            .request_close(window_serial, clock_get()?);
                                    }
                                    pointer_changed = true;
                                }
                            }
                            _ => {}
                        }
                        Ok(())
                    })
                    .map_err(|_| input_failure(handle))?;
                    if pointer_changed
                        && !trusted.get()
                        && let Some((cursor, origins)) = previous
                    {
                        pixels.erase_managed_damage(cursor, origins)?;
                        pixels.repaint_managed(false)?;
                    }
                    // Carry work into the next pass even with no new kernel events.
                    if more {
                        notification.signal(INPUT_READY)?;
                    }
                }
                if !trusted.get() {
                    let now = clock_get()?;
                    for (index, slot) in slots.iter_mut().enumerate() {
                        if let Some(connection) = slot {
                            connection.client.expire(now);
                            pixels.sync(&connection.client)?;
                            if connection.wait_ready() {
                                bits |= endpoint_bit(index)?;
                            }
                        }
                    }
                }
                Ok(if trusted.get() {
                    0
                } else {
                    bits & !INPUT_READY
                })
            },
            |connection, (compositor, pixels)| {
                if trusted.get() {
                    return Ok(ConnectionStatus::Idle);
                }
                let status = receive(connection, compositor, &mut storage, pixels)?;
                pixels.sync(&connection.client)?;
                Ok(status)
            },
            |connection, service| {
                let slot = connection.client.id() as usize;
                finish_disconnect(
                    service,
                    trusted.get(),
                    |(compositor, _)| {
                        let _ = connection.endpoint.bind(None);
                        compositor.disconnect(connection.client);
                        let _ = connection.endpoint.0.close();
                    },
                    |(_, pixels)| {
                        let _ = pixels.show(slot, WindowView::Closed);
                    },
                );
            },
        )?;
        let _ = debug_write("gui-control-server: peer closed\n");
        Ok(())
    }

    impl Connection {
        fn wait_ready(&self) -> bool {
            self.waiting.is_some()
                && self.client.waiting_event() != CompositorEvent::Rejected(Rejection::NoEvent)
        }
    }

    fn receive(
        connection: &mut Connection,
        compositor: &mut Compositor<OwnedHandle>,
        storage: &mut [u8],
        pixels: &mut NativePixels<'_>,
    ) -> Result<ConnectionStatus, Error> {
        if connection.wait_ready() {
            let token = connection.waiting.take().ok_or(Error::InvalidArgument)?;
            let request = ClientMessage {
                generation: 0,
                event: ClientEvent::WaitEvent,
            };
            let reply = compositor.prepare(
                &connection.client,
                Some(request),
                None,
                clock_get()?,
                pixels,
            )?;
            return send_reply(token, reply, connection, compositor, storage, pixels);
        }
        let mut request = Message::new(storage)?;
        let token = match connection.endpoint.recv(&mut request, Deadline::Now) {
            Ok(token) => token,
            Err(error) => {
                let status = receive_error(error)?;
                if status == ConnectionStatus::Disconnect
                    && let Some(mut pending) = connection.waiting.take()
                {
                    let _ = pending.reply(Message::new(storage)?);
                }
                return Ok(status);
            }
        };
        let decoded = ClientMessage::read_with_attachment(&request).ok();
        let mut received = [const { None }; 4];
        for (slot, handle) in received.iter_mut().zip(request.caps()) {
            *slot = Some(OwnedHandle::from_received(handle));
        }
        if connection.waiting.is_some() {
            // A second caller on the same connection must not displace
            // the first wait or occupy another kernel reply token.
            let mut token = token;
            let _ = token.reply(Message::new(storage)?);
            return Ok(ConnectionStatus::Ready);
        }
        let donated = decoded
            .and_then(|(_, attachment)| attachment)
            .and_then(|_| received[0].take());
        let reply = compositor.prepare(
            &connection.client,
            decoded.map(|(message, _)| message),
            donated,
            clock_get()?,
            pixels,
        )?;
        drop(received);
        if reply.wait && token.capacity() >= toren_gui_proto::MAX_ENCODED {
            connection.waiting = Some(token);
            return Ok(ConnectionStatus::Ready);
        }
        send_reply(token, reply, connection, compositor, storage, pixels)
    }

    fn send_reply(
        mut token: ReplyToken,
        reply: super::compositor::Reply<OwnedHandle>,
        connection: &mut Connection,
        compositor: &mut Compositor<OwnedHandle>,
        storage: &mut [u8],
        pixels: &mut NativePixels<'_>,
    ) -> Result<ConnectionStatus, Error> {
        let mut message = Message::new(storage)?;
        if !reply.empty {
            reply
                .message
                .write_ipc(&mut message)
                .map_err(|_| Error::InvalidArgument)?;
        }
        let fits = message.bytes().len() <= token.capacity();
        if !fits {
            message.set_len(0)?;
        }
        let sent = token.reply(message);
        finish_reply(
            sent,
            || {
                // A failed send can leave the token open. Retire it with an
                // empty response before closing this connection.
                if let Ok(empty) = Message::new(storage) {
                    let _ = token.reply(empty);
                }
            },
            || {
                if fits {
                    compositor.delivered(&mut connection.client, reply, pixels)?;
                }
                Ok(())
            },
        )
    }

    fn require_input(handle: Handle, result: Result<(), Error>) -> Result<(), SessionError> {
        result.map_err(|_| input_failure(handle))
    }

    fn input_failure(handle: Handle) -> SessionError {
        if input_bind(handle, None).is_err() {
            let _ = debug_write("gui-control-server: input unbind failed\n");
        }
        // Process exit revokes display and input capabilities and resets
        // the queue even when the explicit unbind cannot succeed.
        SessionError::Input
    }

    fn drain_input(
        input: Handle,
        keyboard: &mut Keyboard,
        displays: &[Display],
        trusted: &Cell<bool>,
        mut on_input: impl FnMut(Update) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        drain_batch(
            keyboard,
            |events| input_read(input, events),
            |update| {
                match update {
                    Update::Overflow => {
                        let _ = debug_write("gui-control-server: input overflow; keys released\n");
                        return Err(Error::InvalidArgument);
                    }
                    Update::SecureAttention(..) => {
                        if !trusted.replace(true) {
                            for display in displays {
                                display.present_secure_attention();
                            }
                            #[cfg(feature = "test-trace")]
                            let _ = debug_write("gui-control-server: secure attention shown\n");
                        }
                    }
                    Update::Resynchronized => {
                        #[cfg(feature = "test-trace")]
                        let _ = debug_write("gui-control-server: input resynchronized\n");
                    }
                    #[cfg(feature = "test-trace")]
                    Update::InjectFailure => return Err(Error::CapDenied),
                    Update::KeyChanged(key) if !trusted.get() => {
                        on_input(Update::KeyChanged(key))?;
                        #[cfg(feature = "test-trace")]
                        let _ = debug_write("gui-control-server: input key\n");
                    }
                    Update::PointerMove { .. } | Update::PointerButton { .. } if !trusted.get() => {
                        on_input(update)?
                    }
                    Update::Ignored
                    | Update::KeyChanged(_)
                    | Update::PointerMove { .. }
                    | Update::PointerButton { .. } => {}
                }
                Ok(())
            },
        )
    }

    fn window_key(
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        selected: &mut usize,
        serial: &mut u64,
        key: KeyEvent,
        shown: &mut [WindowView; 8],
    ) -> Result<(), Error> {
        const NEXT_WINDOW: u16 = 0x43; // F9
        const REQUEST_CLOSE: u16 = 0x44; // F10
        const REQUEST_RESIZE: u16 = 0x42; // F8
        const WAIT: u16 = 0x11; // W
        const CLOSE_ANYWAY: u16 = 0x2e; // C
        let global = matches!(key.scancode, NEXT_WINDOW | REQUEST_CLOSE | REQUEST_RESIZE);
        let prompt = slots
            .get(*selected)
            .and_then(Option::as_ref)
            .is_some_and(|connection| connection.client.prompt());
        if !global && !(prompt && matches!(key.scancode, WAIT | CLOSE_ANYWAY)) {
            if let Some(connection) = slots.get_mut(*selected).and_then(Option::as_mut)
                && !prompt
            {
                connection.client.key(key.scancode, key.pressed);
            }
            return Ok(());
        }
        if !key.pressed {
            return Ok(());
        }
        if matches!(key.scancode, WAIT | CLOSE_ANYWAY) {
            let Some(connection) = slots
                .get_mut(*selected)
                .and_then(Option::as_mut)
                .filter(|c| c.client.prompt())
            else {
                return Ok(());
            };
            if shown[*selected] == WindowView::Prompt {
                shown[*selected] = WindowView::Normal;
                if key.scancode == WAIT {
                    connection.client.wait_close();
                } else {
                    compositor.confirm_close(&mut connection.client);
                }
            }
            return Ok(());
        }
        let step = usize::from(key.scancode == NEXT_WINDOW);
        let Some(index) = (step..slots.len() + step)
            .map(|offset| (*selected + offset) % slots.len())
            .find(|&index| slots[index].as_ref().is_some_and(|c| !c.client.closed()))
        else {
            return Ok(());
        };
        if *selected != index {
            for slot in [*selected, index] {
                if let Some(connection) = &mut slots[slot] {
                    connection.client.clear_keys();
                }
            }
        }
        *selected = index;
        if let Some(connection) = &mut slots[index]
            && matches!(key.scancode, REQUEST_CLOSE | REQUEST_RESIZE)
        {
            *serial = serial.checked_add(1).ok_or(Error::InvalidArgument)?;
            if key.scancode == REQUEST_CLOSE {
                connection.client.request_close(*serial, clock_get()?);
            } else if !connection.client.prompt() {
                let current = connection.client.geometry();
                let area = if current.area == DAMAGE {
                    Damage {
                        width: 160,
                        height: 64,
                        ..DAMAGE
                    }
                } else {
                    DAMAGE
                };
                compositor.configure(&mut connection.client, *serial, area, WindowState::Normal);
            }
        }
        Ok(())
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum WindowView {
        Normal,
        Prompt,
        Closed,
    }

    static mut WINDOWS: [[u8; BYTES]; 8] = [[0; BYTES]; 8];

    static mut COMPOSITOR: Compositor<OwnedHandle> = Compositor::new(DAMAGE);
    static mut SNAPSHOT: [u8; BYTES] = [0; BYTES];

    struct Managed {
        layout: Placement,
        desktop: super::desktop::Desktop,
        titles: [Option<Title>; 8],
    }

    impl Managed {
        fn draw_cursor(display: &Display, cursor: Point) -> Result<(), Error> {
            let Point(x, y) = cursor;
            let output = display.output();
            display.fill_rect(
                x,
                y,
                (output.width - x).min(4),
                (output.height - y).min(4),
                [0xff; 3],
            )
        }
    }

    struct NativePixels<'a> {
        displays: &'a [Display],
        snapshot: &'static mut [u8; BYTES],
        windows: &'static mut [[u8; BYTES]; 8],
        visible: [WindowView; 8],
        managed: Option<Managed>,
    }

    impl NativePixels<'_> {
        fn erase_managed_damage(
            &mut self,
            cursor: Point,
            origins: [Option<Point>; 8],
        ) -> Result<(), Error> {
            use super::desktop::{BACKGROUND, PANEL};

            let (Some(display), Some(managed)) = (self.displays.first(), self.managed.as_mut())
            else {
                return Ok(());
            };
            for (slot, old) in origins.into_iter().enumerate() {
                if let Some(Point(x, y)) = old
                    && old != managed.layout.origin(slot)
                {
                    display.fill_rect(x, y, WIDTH, TITLE + HEIGHT, BACKGROUND)?;
                }
            }
            let Point(x, y) = cursor;
            let output = display.output();
            let width = (output.width - x).min(4);
            let end = (output.height - y).min(4) + y;
            let panel_y = managed.layout.panel_y();
            let above = end.min(panel_y);
            if y < above {
                display.fill_rect(x, y, width, above - y, BACKGROUND)?;
            }
            let below = y.max(panel_y);
            if below < end {
                display.fill_rect(x, below, width, end - below, PANEL)?;
                if x + width > output.width - WIDTH {
                    managed.desktop.invalidate_clock();
                }
            }
            Ok(())
        }

        fn repaint_managed(&mut self, clear: bool) -> Result<(), Error> {
            let (Some(display), Some(managed)) = (self.displays.first(), self.managed.as_mut())
            else {
                return Ok(());
            };
            if clear {
                managed.desktop.repaint(display)?;
            }
            for slot in managed.layout.order() {
                let title = managed.titles[slot]
                    .as_ref()
                    .map_or("Window", Title::as_str);
                if let Some(Point(x, y)) = managed.layout.origin(slot) {
                    let title_bg = if managed.layout.focus() == Some(slot) {
                        [0x30, 0x42, 0x58]
                    } else {
                        [0x1c, 0x24, 0x30]
                    };
                    display.fill_rect(x, y, WIDTH, TITLE, title_bg)?;
                    display.desktop_text(x + 4, y, WIDTH - 36, title)?;
                    display.desktop_text(x + WIDTH - 28, y, 12, "-")?;
                    display.desktop_text(x + WIDTH - 12, y, 12, "x")?;
                    if self.visible[slot] == WindowView::Prompt {
                        super::display::draw_close_prompt(self.snapshot);
                        display.present_at(x, y + TITLE, self.snapshot)?;
                    } else {
                        display.present_at(x, y + TITLE, &self.windows[slot])?;
                    }
                }
                if managed.layout.has_window(slot) {
                    let x = slot as u32 * TASK;
                    let y = managed.layout.panel_y();
                    display.fill_rect(x, y, TASK - 1, 24, [0x30, 0x42, 0x58])?;
                    display.desktop_text(x + 3, y + 4, TASK - 6, title)?;
                }
            }
            managed
                .desktop
                .refresh_clock(display, clock_get()?, self.snapshot)?;
            Managed::draw_cursor(display, managed.layout.cursor())
        }

        fn sync(&mut self, client: &Client) -> Result<(), Error> {
            let view = if client.closed() {
                WindowView::Closed
            } else if client.prompt() {
                WindowView::Prompt
            } else {
                WindowView::Normal
            };
            self.show(client.id() as usize, view)
        }

        fn show(&mut self, slot: usize, view: WindowView) -> Result<(), Error> {
            let Some(display) = self.displays.first() else {
                return Ok(());
            };
            if self.visible[slot] == view {
                return Ok(());
            }
            if let Some(managed) = self.managed.as_mut() {
                if view == WindowView::Closed {
                    managed.layout.remove(slot);
                    managed.titles[slot] = None;
                    self.windows[slot].fill(0);
                }
                self.visible[slot] = view;
                return self.repaint_managed(view == WindowView::Closed);
            }
            match view {
                WindowView::Prompt => {
                    super::display::draw_close_prompt(self.snapshot);
                    display.present(slot, self.snapshot)?;
                }
                WindowView::Closed => {
                    self.windows[slot].fill(0);
                    display.present(slot, &self.windows[slot])?;
                    display.present_title(slot, None, self.snapshot)?;
                }
                WindowView::Normal => display.present(slot, &self.windows[slot])?,
            }
            self.visible[slot] = view;
            Ok(())
        }
    }

    impl PixelTransport<OwnedHandle> for NativePixels<'_> {
        fn output(&self, index: usize) -> Option<Output> {
            self.displays.get(index).map(Display::output)
        }

        fn set_title(&mut self, client: u64, title: Title) -> Result<(), Error> {
            if let Some(managed) = self.managed.as_mut() {
                let slot = client as usize;
                managed.titles[slot] = Some(title);
                managed.layout.open(slot);
                return self.repaint_managed(false);
            }
            if let Some(display) = self.displays.first() {
                display.present_title(client as usize, Some(title.as_str()), self.snapshot)?;
            }
            Ok(())
        }

        fn validate(&self, memory: &OwnedHandle, area: Damage) -> Result<bool, Error> {
            let handle = memory.handle();
            let Ok(info) = handle.info() else {
                return Ok(false);
            };
            if info.kind != 3 || info.rights != rights::READ | rights::MAP {
                return Ok(false);
            }
            let Ok(pixels) = map_read_only(handle, byte_length(area)) else {
                return Ok(false);
            };
            pixels.close()?;
            Ok(true)
        }

        fn copy_and_check(
            &mut self,
            memory: &OwnedHandle,
            frame: u64,
            area: Damage,
        ) -> Result<CopyResult, Error> {
            let length = byte_length(area);
            let pixels = match map_read_only(memory.handle(), length) {
                Ok(pixels) => pixels,
                Err(Error::CapRevoked | Error::InvalidHandle) => return Ok(CopyResult::Revoked),
                Err(_) => return Ok(CopyResult::Unavailable),
            };
            let valid = if self.displays.is_empty() {
                pixels.copy_and_check(frame, &mut self.snapshot[..length])
            } else {
                pixels.copy(&mut self.snapshot[..length])
            };
            pixels.close()?;
            Ok(if valid {
                CopyResult::Copied
            } else {
                CopyResult::InvalidPixels
            })
        }

        fn present(&mut self, client: u64, area: Damage) -> Result<Option<u64>, Error> {
            let Some(display) = self.displays.first() else {
                return Ok(None);
            };
            let slot = client as usize;
            if self.visible[slot] == WindowView::Prompt {
                return Ok(None);
            }
            let row_bytes = area.width as usize * 4;
            let window = &mut self.windows[slot];
            for (y, dest) in window.as_chunks_mut::<ROW>().0.iter_mut().enumerate() {
                if y < area.height as usize {
                    let start = y * row_bytes;
                    dest[..row_bytes].copy_from_slice(&self.snapshot[start..start + row_bytes]);
                    dest[row_bytes..].fill(0);
                } else {
                    dest.fill(0);
                }
            }
            if let Some(managed) = self.managed.as_mut() {
                managed.layout.open(slot);
                if managed.layout.origin(slot).is_none() {
                    return Ok(None);
                }
                self.repaint_managed(false)?;
            } else {
                display.present(slot, window)?;
            }
            Ok(Some(clock_get()?))
        }
    }

    fn byte_length(area: Damage) -> usize {
        area.width as usize * area.height as usize * 4
    }

    fn map_read_only(handle: Handle, length: usize) -> Result<Pixels, Error> {
        // SAFETY: The static single-threaded server uses the fixed arena for
        // one mapping at a time and closes it before accepting another.
        unsafe { Pixels::map_length(handle, false, length) }
    }
}
