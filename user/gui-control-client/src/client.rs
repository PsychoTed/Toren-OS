#[cfg(target_os = "none")]
#[path = "../../gui-control-pixels.rs"]
mod pixels;

#[cfg(target_os = "none")]
mod target {
    use super::pixels::{DAMAGE, PAGES, Pixels};
    use libtoren::{
        Deadline, Endpoint, Error, Message, Notification, OwnedHandle, clock_get, debug_write,
        flags, mem_create, rights, startup::Startup,
    };
    use toren_gui_proto::{
        ClientEvent, ClientMessage, CompositorEvent, CompositorMessage, MAX_ENCODED, Rejection,
    };

    use toren_gui::WindowControl;

    libtoren::entry!(run);

    fn run(start: Startup<'_>) -> u32 {
        let session = start.capability("gui");
        let result = session
            .or_else(|| start.capability("gui-control"))
            .ok_or("missing endpoint")
            .and_then(|handle| {
                #[cfg(feature = "test-budget")]
                if session.is_some() {
                    return check_session_budget(Endpoint(handle));
                }
                check(Endpoint(handle), session.is_some())
            })
            .and_then(|()| {
                #[cfg(feature = "test-resize")]
                if let Some(handle) = session {
                    if crate::FIRST_FRAME == 1 {
                        check_resize(Endpoint(handle))?;
                        return wait_for_test_shutdown();
                    }
                    return check_keep_open(Endpoint(handle));
                }

                if cfg!(feature = "test-budget") && session.is_some() {
                    return wait_idle();
                }
                let Some(recovery) = start.capability("gui-reconnect") else {
                    return if session.is_some() {
                        wait_idle()
                    } else {
                        Ok(())
                    };
                };
                if let Some(new_endpoint) = wait_for_reconnect(Endpoint(recovery))? {
                    if let Some(old) = session {
                        let mut bytes = [];
                        let mut probe =
                            Message::new(&mut bytes).map_err(|_| "old endpoint descriptor")?;
                        if Endpoint(old).call(&mut probe, Deadline::Now) != Err(Error::PeerDead) {
                            return Err("retired endpoint still reachable");
                        }
                        old.close().map_err(|_| "close retired endpoint")?;
                    }
                    let info = new_endpoint
                        .handle()
                        .info()
                        .map_err(|_| "reconnect capability info")?;
                    if info.rights != rights::SEND | rights::GRANT || info.flags != 0 {
                        return Err("unexpected reconnect capability rights");
                    }
                    check(Endpoint(new_endpoint.handle()), true)?;
                    let _ = debug_write("gui-control: reconnected\n");
                    wait_idle()?;
                }
                Ok(())
            });
        match result {
            Ok(()) => {
                let _ = debug_write("gui-control: OK\n");
                0
            }
            Err(check) => {
                let _ = debug_write("gui-control: FAIL ");
                let _ = debug_write(check);
                let _ = debug_write("\n");
                1
            }
        }
    }

    #[cfg(feature = "test-resize")]
    fn check_keep_open(endpoint: Endpoint) -> Result<(), &'static str> {
        let timer = Notification::create().map_err(|_| "close timer")?;
        let _ = debug_write("gui-control: idle\n");
        let mut window = toren_gui_proto::toolkit::WindowEndpoint::new(endpoint, 0);
        loop {
            match request(endpoint, ClientEvent::NextEvent)? {
                CompositorEvent::CloseRequested { serial } if serial != 0 => {
                    if window.answer_close(serial, toren_gui::CloseDecision::KeepOpen) != Ok(None) {
                        return Err("keep-open answer rejected");
                    }
                    let _ = debug_write("gui-control: keep-open answered\n");
                    return wait_for_test_shutdown();
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => {}
                _ => return Err("unexpected event on keep-open window"),
            }
            let deadline = clock_get()
                .map_err(|_| "close clock")?
                .saturating_add(100_000_000);
            if Notification(timer.handle()).wait(Deadline::At(deadline)) != Err(Error::TimedOut) {
                return Err("close timer wake");
            }
        }
    }

    #[cfg(feature = "test-resize")]
    fn wait_for_test_shutdown() -> Result<(), &'static str> {
        // The QEMU harness owns the test deadline and tears down the guest.
        let idle = Notification::create().map_err(|_| "create test idle notification")?;
        let _ = Notification(idle.handle()).wait(Deadline::Never);
        Err("test idle wait returned")
    }

    #[cfg(feature = "test-resize")]
    fn check_resize(endpoint: Endpoint) -> Result<(), &'static str> {
        let _ = debug_write("gui-control: idle\n");
        let idle = Notification::create().map_err(|_| "resize timer")?;
        let pause = |duration| {
            let deadline = clock_get().map_err(|_| "resize clock")? + duration;
            match Notification(idle.handle()).wait(Deadline::At(deadline)) {
                Err(Error::TimedOut) => Ok(()),
                _ => Err("resize timer wake"),
            }
        };
        let mut configure = None;
        for _ in 0..40 {
            match request(endpoint, ClientEvent::NextEvent)? {
                event @ CompositorEvent::Configure {
                    width: 160,
                    height: 64,
                    serial,
                    ..
                } if serial != 0 => {
                    configure = Some(event);
                    break;
                }
                CompositorEvent::Rejected(Rejection::NoEvent) => pause(100_000_000)?,
                _ => return Err("unexpected resize event"),
            }
        }
        let Some(
            event @ CompositorEvent::Configure {
                width,
                height,
                serial,
                ..
            },
        ) = configure
        else {
            return Err("no resize configure");
        };
        let _ = debug_write("gui-control: resize pending\n");
        let wait_for_retry = || {
            for _ in 0..40 {
                match request(endpoint, ClientEvent::NextEvent)? {
                    reply if reply == event => return Ok(()),
                    CompositorEvent::CloseRequested { .. }
                    | CompositorEvent::Rejected(Rejection::NoEvent) => pause(100_000_000)?,
                    _ => return Err("resize configure retry changed"),
                }
            }
            Err("resize configure retry missing")
        };
        pause(1_250_000_000)?;
        wait_for_retry()?;
        let length = (width * height * 4) as usize;
        let memory = mem_create((length as u64).div_ceil(4096)).map_err(|_| "resize memory")?;
        // SAFETY: The previous client mapping was closed by check().
        let mut pixels = unsafe { Pixels::map_length(memory.handle(), true, length) }
            .map_err(|_| "map resize memory")?;
        pixels.fill(7).map_err(|_| "paint resized frame")?;
        let register = || {
            let readable = memory
                .handle()
                .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)
                .map_err(|_| "derive resize buffer")?;
            let registration = ClientMessage {
                generation: 0,
                event: ClientEvent::RegisterBuffer { buffer: 8 },
            };
            exchange(
                endpoint,
                |out| registration.write_registration(out, readable.handle()),
                "register resize",
            )
        };
        let mut reply = register()?;
        if reply == CompositorEvent::Rejected(Rejection::BufferBudget) {
            // The fixed-budget fixture has both old slots in use. Wait
            // past their retention period before trying the registration again.
            pause(1_000_000_000)?;
            reply = register()?;
        }
        if reply != (CompositorEvent::BufferRegistered { buffer: 8 }) {
            return Err("resize registration rejected");
        }
        let submit = ClientEvent::Submit {
            frame: 7,
            buffer: 8,
            configure_serial: serial,
            damage: toren_gui_proto::Damage {
                width,
                height,
                ..DAMAGE
            },
        };
        let mut reply = request(endpoint, submit)?;
        for _ in 0..4 {
            if reply != CompositorEvent::Rejected(Rejection::ResizeDeferred) {
                break;
            }
            let _ = debug_write("gui-control: resize deferred\n");
            wait_for_retry()?;
            reply = request(endpoint, submit)?;
        }
        if reply != (CompositorEvent::Released { frame: 7 }) {
            return Err("resize submit rejected");
        }
        check_outcome(endpoint, 7, true)?;
        pixels.close().map_err(|_| "unmap resize pixels")?;
        let _ = debug_write("gui-control: resized\n");
        Ok(())
    }

    fn wait_for_reconnect(recovery: Endpoint) -> Result<Option<OwnedHandle>, &'static str> {
        let mut bytes = [];
        let mut message = Message::new(&mut bytes).map_err(|_| "reconnect descriptor")?;
        let _ = debug_write("gui-control: idle\n");
        // The supervisor closes this channel when recovery ends. A healthy
        // session can run indefinitely before it ever needs recovery.
        match recovery.call(&mut message, Deadline::Never) {
            Err(Error::PeerDead) => Ok(None),
            Err(_) => Err("reconnect call"),
            Ok(()) => {
                let mut caps = message.caps().map(OwnedHandle::from_received);
                let endpoint = caps.next().ok_or("missing reconnect endpoint")?;
                if caps.next().is_some() || !message.bytes().is_empty() {
                    return Err("invalid reconnect reply");
                }
                Ok(Some(endpoint))
            }
        }
    }

    fn wait_idle() -> Result<(), &'static str> {
        let idle = Notification::create().map_err(|_| "create idle notification")?;
        let deadline = clock_get()
            .map_err(|_| "idle clock")?
            .saturating_add(5_000_000_000);
        let _ = debug_write("gui-control: idle\n");
        match Notification(idle.handle()).wait(Deadline::At(deadline)) {
            Err(Error::TimedOut) => Ok(()),
            _ => Err("idle wait"),
        }
    }

    fn exchange(
        endpoint: Endpoint,
        encode: impl FnOnce(&mut Message<'_>) -> Result<(), libtoren::wire::DecodeError>,
        check: &'static str,
    ) -> Result<CompositorEvent, &'static str> {
        let mut storage = [0; MAX_ENCODED];
        let mut message = Message::new(&mut storage).map_err(|_| check)?;
        encode(&mut message).map_err(|_| check)?;
        let now = clock_get().map_err(|_| check)?;
        let deadline = Deadline::At(now.saturating_add(5_000_000_000).min(u64::MAX - 1));
        endpoint.call(&mut message, deadline).map_err(|_| check)?;
        let response = CompositorMessage::read_ipc(&message).map_err(|_| check)?;
        if response.generation != 0 {
            return Err(check);
        }
        Ok(response.event)
    }

    fn request(endpoint: Endpoint, event: ClientEvent) -> Result<CompositorEvent, &'static str> {
        exchange(
            endpoint,
            |out| {
                ClientMessage {
                    generation: 0,
                    event,
                }
                .write_ipc(out)
            },
            "request",
        )
    }

    fn check_outcome(endpoint: Endpoint, frame: u64, visible: bool) -> Result<(), &'static str> {
        let reply = request(endpoint, ClientEvent::NextEvent)?;
        match reply {
            CompositorEvent::Presented {
                frame: id,
                monotonic_ns,
            } if visible && id == frame && monotonic_ns > 0 => Ok(()),
            CompositorEvent::Discarded { frame: id } if !visible && id == frame => Ok(()),
            _ => Err("unexpected frame outcome"),
        }
    }

    #[cfg(feature = "test-budget")]
    fn check_session_budget(endpoint: Endpoint) -> Result<(), &'static str> {
        if request(endpoint, ClientEvent::Connect)? != CompositorEvent::Connected {
            return Err("connect under test budget");
        }
        if request(endpoint, ClientEvent::NextEvent)?
            != (CompositorEvent::Configure {
                width: DAMAGE.width,
                height: DAMAGE.height,
                serial: 0,
                state: toren_gui_proto::WindowState::Normal,
                scale: 100,
            })
            || request(endpoint, ClientEvent::NextEvent)? != CompositorEvent::DrawNext
        {
            return Err("configure under test budget");
        }
        let memory = mem_create(PAGES).map_err(|_| "create budget pixel object")?;
        let register = |buffer| {
            let readable = memory
                .handle()
                .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)
                .map_err(|_| "derive budget buffer")?;
            let message = ClientMessage {
                generation: 0,
                event: ClientEvent::RegisterBuffer { buffer },
            };
            exchange(
                endpoint,
                |out| message.write_registration(out, readable.handle()),
                "budget registration",
            )
        };

        // Each client needs one buffer to paint. Neither can claim more
        // than two of the test's three global slots.
        if register(1)? != (CompositorEvent::BufferRegistered { buffer: 1 }) {
            return Err("budget rejected first buffer");
        }
        match register(2)? {
            CompositorEvent::BufferRegistered { buffer: 2 } => {
                let _ = debug_write("gui-control: second buffer accepted\n");
            }
            CompositorEvent::Rejected(Rejection::BufferBudget) => {
                let _ = debug_write("gui-control: second buffer hit shared limit\n");
            }
            _ => return Err("unexpected test budget reply"),
        }
        let frame = crate::FIRST_FRAME;
        let mut pixels =
            unsafe { Pixels::map(memory.handle(), true) }.map_err(|_| "map budget pixels")?;
        pixels.fill(frame).map_err(|_| "fill budget pixels")?;
        if request(
            endpoint,
            ClientEvent::Submit {
                frame,
                buffer: 1,
                configure_serial: 0,
                damage: DAMAGE,
            },
        )? != (CompositorEvent::Released { frame })
        {
            return Err("submit budget pixels");
        }
        check_outcome(endpoint, frame, true)?;
        pixels.close().map_err(|_| "close budget pixels")
    }

    fn check(endpoint: Endpoint, visible: bool) -> Result<(), &'static str> {
        let expect = |generation, request, want, check| {
            let message = ClientMessage {
                generation,
                event: request,
            };
            let reply = exchange(endpoint, |out| message.write_ipc(out), check)?;
            (reply == want).then_some(()).ok_or(check)
        };
        // A compositor-only packet must never be accepted as a client request.
        let wrong_direction = CompositorMessage {
            generation: 0,
            event: CompositorEvent::Released { frame: 1 },
        };
        if exchange(
            endpoint,
            |out| wrong_direction.write_ipc(out),
            "wrong direction",
        )? != CompositorEvent::Rejected(Rejection::Malformed)
        {
            return Err("wrong direction");
        }
        expect(
            0,
            ClientEvent::Connect,
            CompositorEvent::Connected,
            "connect",
        )?;
        expect(
            1,
            ClientEvent::NextEvent,
            CompositorEvent::Rejected(Rejection::Session),
            "stale generation",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::Configure {
                width: 192,
                height: 80,
                serial: 0,
                state: toren_gui_proto::WindowState::Normal,
                scale: 100,
            },
            "configure",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::DrawNext,
            "draw request",
        )?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::Rejected(Rejection::NoEvent),
            "duplicate draw request",
        )?;
        let now = clock_get().map_err(|_| "title clock")?;
        let deadline = Deadline::At(now.saturating_add(5_000_000_000).min(u64::MAX - 1));
        toren_gui_proto::toolkit::WindowEndpoint::new(endpoint, 0)
            .set_title("Document")
            .map_err(|_| "set toolkit title")?;

        // Bypass the toolkit's truncation to check rejection over real IPC.
        let mut oversized = [0; MAX_ENCODED + 1];
        let len = libtoren::wire::header(
            &mut oversized,
            toren_gui_proto::PROTOCOL,
            toren_gui_proto::VERSION,
            23,
            0,
            8 + toren_gui_proto::MAX_TITLE_BYTES + 1,
        )
        .map_err(|_| "oversized title header")?;
        oversized[libtoren::wire::HEADER_SIZE + 8..len].fill(b'x');
        let mut raw_title = Message::new(&mut oversized).map_err(|_| "raw title message")?;
        raw_title.set_len(len).map_err(|_| "raw title length")?;
        endpoint
            .call(&mut raw_title, deadline)
            .map_err(|_| "raw title call")?;
        if CompositorMessage::read_ipc(&raw_title)
            .map_err(|_| "raw title reply")?
            .event
            != CompositorEvent::Rejected(Rejection::Malformed)
        {
            return Err("accepted oversized title");
        }

        let mut stale_storage = [0; MAX_ENCODED];
        let mut stale = Message::new(&mut stale_storage).map_err(|_| "stale configure")?;
        ClientMessage {
            generation: 0,
            event: ClientEvent::Submit {
                frame: 1,
                buffer: u64::MAX,
                configure_serial: 7,
                damage: DAMAGE,
            },
        }
        .write_ipc(&mut stale)
        .map_err(|_| "encode stale configure")?;
        endpoint
            .call(
                &mut stale,
                Deadline::At(
                    clock_get()
                        .map_err(|_| "stale configure clock")?
                        .saturating_add(5_000_000_000)
                        .min(u64::MAX - 1),
                ),
            )
            .map_err(|_| "stale configure call")?;
        if !stale.bytes().is_empty() {
            return Err("stale configure got a protocol acknowledgment");
        }
        let registration = |buffer, memory| {
            let message = ClientMessage {
                generation: 0,
                event: ClientEvent::RegisterBuffer { buffer },
            };
            exchange(
                endpoint,
                |out| message.write_registration(out, memory),
                "register buffer",
            )
        };
        expect(
            0,
            ClientEvent::RegisterBuffer { buffer: 1 },
            CompositorEvent::Rejected(Rejection::Malformed),
            "missing pixel capability",
        )?;
        let memory = mem_create(PAGES).map_err(|_| "create pixel object")?;
        // SAFETY: The static, single-threaded demo reserves the fixed pixel
        // arena (separate from its ELF and stack) for this mapping only.
        let mut pixels =
            unsafe { Pixels::map(memory.handle(), true) }.map_err(|_| "map client pixels")?;
        let extra_rights = memory
            .handle()
            .derive(
                rights::READ | rights::WRITE | rights::MAP,
                flags::TRANSFERABLE,
            )
            .map_err(|_| "derive writable pixel capability")?;
        if registration(1, extra_rights.handle())?
            != CompositorEvent::Rejected(Rejection::Malformed)
        {
            return Err("accepted writable pixel capability");
        }
        let register = |buffer, expected| {
            let readable = memory
                .handle()
                .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)
                .map_err(|_| "derive read-only pixel capability")?;
            (registration(buffer, readable.handle())? == expected)
                .then_some(())
                .ok_or("register buffer response")
        };
        register(1, CompositorEvent::BufferRegistered { buffer: 1 })?;
        register(2, CompositorEvent::BufferRegistered { buffer: 2 })?;
        register(3, CompositorEvent::Rejected(Rejection::BufferBudget))?;
        let last_frame = crate::FIRST_FRAME + 2;
        for frame in crate::FIRST_FRAME..last_frame {
            pixels.fill(frame).map_err(|_| "fill client pixels")?;
            let submission = ClientMessage {
                generation: 0,
                event: ClientEvent::Submit {
                    frame,
                    buffer: 1,
                    configure_serial: 0,
                    damage: DAMAGE,
                },
            };
            let reply = exchange(
                endpoint,
                |out| submission.write_ipc(out),
                "submit registered pixels",
            )?;
            if reply != (CompositorEvent::Released { frame }) {
                return Err("release shared pixels");
            }
            check_outcome(endpoint, frame, visible)?;
            expect(
                0,
                ClientEvent::NextEvent,
                CompositorEvent::DrawNext,
                "next shared frame",
            )?;
            expect(
                0,
                ClientEvent::NextEvent,
                CompositorEvent::Rejected(Rejection::NoEvent),
                "duplicate shared draw request",
            )?;
        }
        memory
            .handle()
            .revoke()
            .map_err(|_| "revoke registered capabilities")?;
        let submit_unknown = |buffer| {
            expect(
                0,
                ClientEvent::Submit {
                    frame: last_frame,
                    buffer,
                    configure_serial: 0,
                    damage: DAMAGE,
                },
                CompositorEvent::Rejected(Rejection::UnknownBuffer),
                "reclaimed or revoked buffer",
            )
        };
        submit_unknown(1)?;
        register(3, CompositorEvent::BufferRegistered { buffer: 3 })?;
        // An idle registration survives as long as no budget needs its slot.
        let until = clock_get()
            .map_err(|_| "idle clock")?
            .saturating_add(2_100_000_000);
        while clock_get().map_err(|_| "idle clock")? < until {
            libtoren::yield_now().map_err(|_| "wait for idle threshold")?;
        }
        pixels.fill(last_frame).map_err(|_| "fill idle buffer")?;
        expect(
            0,
            ClientEvent::Submit {
                frame: last_frame,
                buffer: 3,
                configure_serial: 0,
                damage: DAMAGE,
            },
            CompositorEvent::Released { frame: last_frame },
            "idle registration survives without pressure",
        )?;
        check_outcome(endpoint, last_frame, visible)?;
        expect(
            0,
            ClientEvent::NextEvent,
            CompositorEvent::DrawNext,
            "draw after idle frame",
        )?;
        register(4, CompositorEvent::BufferRegistered { buffer: 4 })?;
        submit_unknown(2)?;
        // An unknown ID is recoverable by registering the same ID again.
        // This time both remaining slots were used recently.
        register(2, CompositorEvent::Rejected(Rejection::BufferBudget))?;
        pixels.close().map_err(|_| "unmap client pixels")
    }
}
