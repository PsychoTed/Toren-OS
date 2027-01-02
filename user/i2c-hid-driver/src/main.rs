// SPDX-License-Identifier: MIT OR Apache-2.0
//! i2c-hid-driver: touchpads (and other HID devices) on an Intel LPSS I2C controller,
//! issue #334. One process per controller, started by the kernel with:
//!
//! - `pci-device`: the controller (registers only; the kernel grants it no DMA).
//! - `input-source`: pointer motion and buttons for the screen owner, as USB mice.
//! - `acpi`: `acpi-server`'s endpoint (`../acpi-protocol.rs`), which says which devices
//!   firmware puts on this controller, at which address and descriptor register.
//!
//! Arguments: the controller's input clock in Hz, its PCI device and function.
//!
//! The controller is polled (`dw.rs`). The device is read when its interrupt line fires,
//! where firmware describes that line as an I/O APIC pin (an ACPI `Interrupt` descriptor,
//! bound with `irq_line`); otherwise, or when the line turns out not to work
//! (`touchpad::LineWatch`), the input register is sampled. `GpioInt` lines need a GPIO
//! driver and are sampled for now.
//!
//! A precision touchpad is asked to say where each finger is (`precision.rs`), and `gesture.rs` makes the pointer, clicks,
//! taps and scrolling of it. One that is no such touchpad, or refuses, stays in the mouse mode that it starts in: relative
//! motion and buttons through its mouse collection, parsed with the USB driver's HID report parser. Reports of both kinds
//! are understood at any time, so a device that only seems to obey still moves the pointer.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
mod dw;
#[cfg(any(test, target_os = "none"))]
mod gesture;
// The USB driver's HID types and report descriptor parser, shared as source.
#[cfg(any(test, target_os = "none"))]
#[allow(dead_code)]
#[path = "../../xhci-driver/src/hid.rs"]
mod hid;
#[cfg(any(test, target_os = "none"))]
mod precision;
#[cfg(any(test, target_os = "none"))]
mod protocol;
#[cfg(any(test, target_os = "none"))]
#[allow(dead_code)]
#[path = "../../xhci-driver/src/report.rs"]
mod report;
#[cfg(any(test, target_os = "none"))]
mod touchpad;

#[cfg(target_os = "none")]
#[allow(dead_code)]
#[path = "../../acpi-protocol.rs"]
mod acpi;

#[cfg(target_os = "none")]
mod target {
    use crate::acpi;
    use crate::dw::{self, Bus, Controller};
    use crate::gesture::Gestures;
    use crate::precision::{self, Frames};
    use crate::protocol::{Input, MAX_INPUT, MAX_REPORT_DESCRIPTOR};
    use crate::touchpad::{self, Device};
    use core::fmt::{self, Write};
    use libtoren::startup::Startup;
    use libtoren::{
        Deadline, Endpoint, Handle, Message, Notification, OwnedHandle, clock_get, debug_write,
        hwlog,
    };

    libtoren::entry!(run);

    const BAR_VA: u64 = 0x3200_0000;
    const BUFFER_VA: u64 = 0x3300_0000;
    const BUFFER_BYTES: usize = MAX_REPORT_DESCRIPTOR + MAX_INPUT;
    /// `mem_map` takes whole pages (docs/ABI.md): 4608 bytes of buffers made the first
    /// hardware run stop at "buffers".
    const BUFFER_MAP: u64 = (BUFFER_BYTES as u64).next_multiple_of(4096);
    /// `acpi-server` answers after its scan, which takes a second or two on a laptop.
    const ACPI_WAIT_NS: u64 = 40_000_000_000;
    const RESET_NS: u64 = 1_000_000_000;
    /// Give up after this many failed samples in a row (the device or bus is gone).
    const MAX_ERRORS: u32 = 100;
    /// The bit `irq_line` raises in the line's notification.
    const LINE_BIT: u64 = 1;

    /// The hardware log has the report descriptor, this many bytes a line, and the first reports: enough to see why a
    /// touchpad that nobody here has does something else than it should.
    const ROW: usize = 32;
    const LOGGED_REPORTS: u32 = 64;

    struct Line<const N: usize> {
        bytes: [u8; N],
        len: usize,
    }

    impl<const N: usize> Write for Line<N> {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            let room = N - self.len;
            let take = s.len().min(room);
            self.bytes[self.len..self.len + take].copy_from_slice(&s.as_bytes()[..take]);
            self.len += take;
            Ok(())
        }
    }

    fn say(args: fmt::Arguments<'_>) {
        let mut line = Line::<240> {
            bytes: [0; 240],
            len: 0,
        };
        let _ = line.write_fmt(args);
        let _ =
            debug_write(core::str::from_utf8(&line.bytes[..line.len]).unwrap_or("i2c-hid: ?\n"));
    }

    struct Mmio {
        timer: Notification,
    }

    impl Bus for Mmio {
        fn read(&mut self, offset: u32) -> u32 {
            debug_assert!(offset < 0x1000 && offset.is_multiple_of(4));
            // SAFETY: BAR0's first page is mapped at BAR_VA for the process's life; the
            // offset is an aligned register inside it.
            unsafe {
                core::ptr::read_volatile(
                    (libtoren::window(BAR_VA) + u64::from(offset & 0xffc)) as *const u32,
                )
            }
        }

        fn write(&mut self, offset: u32, value: u32) {
            debug_assert!(offset < 0x1000 && offset.is_multiple_of(4));
            // SAFETY: as in `read`.
            unsafe {
                core::ptr::write_volatile(
                    (libtoren::window(BAR_VA) + u64::from(offset & 0xffc)) as *mut u32,
                    value,
                )
            }
        }

        fn now(&mut self) -> u64 {
            clock_get().unwrap_or(0)
        }

        fn pause(&mut self) {
            let _ = libtoren::yield_now();
        }
    }

    impl Mmio {
        fn sleep(&self, ns: u64) {
            let until = clock_get().unwrap_or(0).saturating_add(ns);
            // Nothing signals this notification: the wait ends at the deadline.
            let _ = self.timer.wait(Deadline::At(until.max(1)));
        }
    }

    fn run(start: Startup<'_>) -> u32 {
        libtoren::hwlog::refresh(0);
        let mut args = start.args().split_whitespace().map(str::parse::<u32>);
        let (Some(Ok(clock)), Some(Ok(device)), Some(Ok(function))) =
            (args.next(), args.next(), args.next())
        else {
            say(format_args!("i2c-hid: bad arguments\n"));
            return 1;
        };
        let (Some(pci), Some(input), Some(acpi)) = (
            start.capability("pci-device"),
            start.capability("input-source"),
            start.capability("acpi"),
        ) else {
            say(format_args!("i2c-hid: missing capabilities\n"));
            return 1;
        };
        let name = (device, function);
        let Some(answer) = ask_acpi(Endpoint(acpi), device as u8, function as u8) else {
            say(format_args!(
                "i2c-hid: 00:{:02x}.{} no answer from acpi-server\n",
                name.0, name.1
            ));
            return 1;
        };
        for d in answer.devices() {
            hwlog!(
                "firmware: {} @{:#x} flags={:#x} speed={} gsi={}",
                acpi::hid_text(&d.hid),
                d.address,
                d.flags,
                d.speed,
                d.gsi
            );
        }
        // Present devices first; a controller without any is not ours to run.
        let Some(target) = answer
            .devices()
            .iter()
            .find(|d| d.flags & acpi::PRESENT != 0)
            .copied()
        else {
            say(format_args!(
                "i2c-hid: 00:{:02x}.{} not started: {} HID device(s) in firmware, none present ({})\n",
                name.0,
                name.1,
                answer.count,
                if answer.controller_found {
                    "controller known"
                } else {
                    "no HID device names this controller"
                }
            ));
            return 0;
        };
        match drive(pci, input, clock, &answer, &target, name) {
            Ok(()) => 0,
            Err(step) => {
                say(format_args!(
                    "i2c-hid: 00:{:02x}.{} stopped: {step}\n",
                    name.0, name.1
                ));
                1
            }
        }
    }

    fn ask_acpi(endpoint: Endpoint, device: u8, function: u8) -> Option<acpi::Answer> {
        let mut buffer = [0u8; acpi::MAX_REPLY];
        buffer[..acpi::REQUEST_BYTES].copy_from_slice(&acpi::encode_request(device, function));
        let mut message = Message::new(&mut buffer).ok()?;
        message.set_len(acpi::REQUEST_BYTES).ok()?;
        let deadline = clock_get().ok()?.saturating_add(ACPI_WAIT_NS);
        endpoint.call(&mut message, Deadline::At(deadline)).ok()?;
        acpi::decode_reply(message.bytes())
    }

    fn timing(answer: &acpi::Answer, index: usize) -> Option<dw::Timing> {
        answer.timings[index].map(|t| dw::Timing {
            hcnt: t.hcnt,
            lcnt: t.lcnt,
            hold: t.hold,
        })
    }

    fn drive(
        pci: Handle,
        input: Handle,
        clock: u32,
        answer: &acpi::Answer,
        target: &acpi::I2cHid,
        name: (u32, u32),
    ) -> Result<(), &'static str> {
        // SAFETY: this process reserves BAR_VA for BAR0's first page (the DesignWare and
        // LPSS registers).
        unsafe { libtoren::pci_map_mmio(pci, 0, 0, libtoren::window(BAR_VA), 4096) }
            .map_err(|_| "BAR0 mapping")?;
        // SAFETY: a private range for the report descriptor and input buffers.
        unsafe { libtoren::mem_map(libtoren::window(BUFFER_VA), BUFFER_MAP, 1) }
            .map_err(|_| "buffers")?;
        // SAFETY: just mapped, zeroed, private, and only used through this slice.
        let buffers = unsafe {
            core::slice::from_raw_parts_mut(libtoren::window(BUFFER_VA) as *mut u8, BUFFER_BYTES)
        };
        let (report_buffer, input_buffer) = buffers.split_at_mut(MAX_REPORT_DESCRIPTOR);
        let timer = Notification::create().map_err(|_| "notification")?;
        let bus = Mmio {
            timer: Notification(timer.handle()),
        };
        // Bus speed: what firmware asks for, at most fast mode plus.
        let speed = target.speed.clamp(100_000, 1_000_000);
        let mode = match speed {
            ..=100_000 => 0,
            100_001..=400_000 => 1,
            _ => 2,
        };
        let config = dw::Config {
            clock_hz: clock,
            speed_hz: speed,
            firmware: timing(answer, mode),
            standard: timing(answer, 0),
        };
        let (mut c, setup) = Controller::init(bus, &config).map_err(|e| match e {
            dw::Error::NotDesignWare(_) => "no DesignWare core",
            _ => "controller did not stop",
        })?;
        let t = setup.timing.unwrap_or(dw::Timing {
            hcnt: 0,
            lcnt: 0,
            hold: 0,
        });
        say(format_args!(
            "i2c-hid: 00:{:02x}.{} DW {:08x} fifo {}/{} {} MHz {} kHz hcnt {} lcnt {} hold {} ({})\n",
            name.0,
            name.1,
            setup.version,
            setup.tx_depth,
            setup.rx_depth,
            clock / 1_000_000,
            speed / 1000,
            t.hcnt,
            t.lcnt,
            t.hold,
            if setup.from_firmware {
                "firmware"
            } else {
                "computed"
            },
        ));
        let register = if target.flags & acpi::DESCRIPTOR_KNOWN != 0 {
            target.hid_descriptor
        } else {
            // Nearly every touchpad uses register 1 (ELAN, Synaptics, most others).
            1
        };
        let ten_bit = target.flags & acpi::TEN_BIT != 0;
        let device = Device::open(&mut c, target.address, ten_bit, register).map_err(|e| {
            say(format_args!(
                "i2c-hid: {} @{:#x} desc-reg {:#x}: {:?}\n",
                acpi::hid_text(&target.hid),
                target.address,
                register,
                e
            ));
            "HID descriptor"
        })?;
        let d = device.descriptor;
        let mut wait = |c: &mut Controller<Mmio>| c.bus.sleep(10_000_000);
        hwlog!("HID descriptor read: {:04x}:{:04x}", d.vendor, d.product);
        let acked = device
            .power_on_and_reset(&mut c, RESET_NS, &mut wait)
            .map_err(|_| "power on and reset")?;
        let length = device
            .report_descriptor(&mut c, report_buffer)
            .map_err(|_| "report descriptor")?;
        hwlog!("powered on, reset answered: {acked}, report descriptor {length} bytes");
        for (row, bytes) in report_buffer[..length].chunks(ROW).enumerate() {
            hwlog!("descriptor {:#05x}: {:02x?}", row * ROW, bytes);
        }
        let layouts = crate::report::layouts(&report_buffer[..length]);
        let mouse = layouts.and_then(|l| l.mouse);
        say(format_args!(
            "i2c-hid: {} @{:#x} hid {:04x}:{:04x} desc {} B input {} B reset {} mouse {}\n",
            acpi::hid_text(&target.hid),
            target.address,
            d.vendor,
            d.product,
            length,
            d.max_input_length,
            if acked { "ok" } else { "no answer" },
            match mouse {
                Some(m) => m.id.map_or(0, u32::from),
                None => u32::MAX,
            },
        ));
        if let Some(layouts) = layouts {
            for (usage, id) in layouts.applications.iter().flatten() {
                say(format_args!(
                    "i2c-hid: collection {usage:08x} report {id}\n"
                ));
            }
        }
        let fingers = precision::layout(&report_buffer[..length]).filter(|layout| {
            let mut settings = layout.settings.iter().flatten();
            let refused = settings.find_map(|s| {
                let mut out = [0; precision::MAX_FEATURE];
                let done = device.set_feature(&mut c, s.id, s.data(&mut out));
                done.err().map(|error| (s.id, error))
            });
            match refused {
                None => say(format_args!(
                    "i2c-hid: precision touchpad {} x {} mm, report {}: tap, right click and scrolling on\n",
                    layout.width / 1000,
                    layout.height / 1000,
                    layout.id
                )),
                Some((id, error)) => say(format_args!(
                    "i2c-hid: setting {id} refused ({error:?}): the touchpad stays a mouse\n"
                )),
            }
            refused.is_none()
        });
        if mouse.is_none() && fingers.is_none() {
            return Err("neither a mouse nor a precision touchpad in the report descriptor");
        }
        let mut pointer = Pointer {
            mouse,
            fingers: fingers.map(|layout| Fingers {
                layout,
                frames: Frames::default(),
                gestures: Gestures::new(layout.width, layout.height),
            }),
            input,
            buttons: 0,
            hold: touchpad::ClickHold::new(),
            logged: 0,
        };
        match line(pci, target) {
            Ok(line) => {
                say(format_args!(
                    "i2c-hid: 00:{:02x}.{} interrupt line gsi {} ({}, active {})\n",
                    name.0,
                    name.1,
                    target.gsi,
                    if target.flags & acpi::IRQ_LEVEL != 0 {
                        "level"
                    } else {
                        "edge"
                    },
                    if target.flags & acpi::IRQ_ACTIVE_LOW != 0 {
                        "low"
                    } else {
                        "high"
                    },
                ));
                let reason = interrupts(&mut c, &device, &mut pointer, pci, &line, input_buffer)?;
                let _ = libtoren::irq_line_unbind(pci);
                say(format_args!(
                    "i2c-hid: 00:{:02x}.{} gsi {}: {reason}, sampling instead\n",
                    name.0, name.1, target.gsi
                ));
            }
            Err(Some(error)) => say(format_args!(
                "i2c-hid: 00:{:02x}.{} gsi {} refused ({error:?}), sampling\n",
                name.0, name.1, target.gsi
            )),
            Err(None) => say(format_args!(
                "i2c-hid: 00:{:02x}.{} no I/O APIC line in firmware ({}), sampling\n",
                name.0,
                name.1,
                if target.flags & acpi::GPIO_IRQ != 0 {
                    "GpioInt"
                } else {
                    "none"
                }
            )),
        }
        sample(&mut c, &device, &mut pointer, input_buffer)
    }

    struct Fingers {
        layout: precision::Layout,
        frames: Frames,
        gestures: Gestures,
    }

    struct Pointer {
        mouse: Option<crate::report::MouseLayout>,
        fingers: Option<Fingers>,
        input: Handle,
        buttons: u8,
        hold: touchpad::ClickHold,
        logged: u32,
    }

    impl Pointer {
        fn apply(&mut self, report: &[u8]) {
            let now = clock_get().unwrap_or(0);
            if self.logged < LOGGED_REPORTS {
                self.logged += 1;
                hwlog!("report {:02x?}", &report[..report.len().min(ROW)]);
            }
            if let Some(fingers) = &mut self.fingers
                && let Some(frame) = fingers.frames.report(&fingers.layout, report)
            {
                let events = fingers.gestures.frame(&frame, now);
                for e in events.into_iter().flatten() {
                    self.push(e.x, e.y, e.wheel, e.buttons);
                }
            } else if let Some((m, wheel)) = self.mouse.as_ref().and_then(|m| m.extract(report)) {
                let buttons = m.buttons & 7;
                let (x, y) = self
                    .hold
                    .filter(buttons, i32::from(m.x), i32::from(m.y), now);
                self.push(x, y, i32::from(wheel), buttons);
            }
        }

        fn push(&mut self, x: i32, y: i32, wheel: i32, buttons: u8) {
            let changed = buttons ^ self.buttons;
            self.buttons = buttons;
            if x != 0 || y != 0 || wheel != 0 || changed != 0 {
                let _ = libtoren::pointer_push(self.input, x, y, wheel, changed, buttons);
            }
        }

        /// When [`Self::tick`] has to run, if nothing is reported before.
        fn deadline(&self) -> u64 {
            let at = self.fingers.as_ref().and_then(|f| f.gestures.deadline());
            at.unwrap_or(u64::MAX)
        }

        fn tick(&mut self, now: u64) {
            if let Some(e) = self.fingers.as_mut().and_then(|f| f.gestures.tick(now)) {
                self.push(e.x, e.y, e.wheel, e.buttons);
            }
        }
    }

    /// Bind the interrupt line that firmware gives the device, if it is an I/O APIC pin.
    /// `Err(None)`: firmware gives no such line.
    fn line(pci: Handle, target: &acpi::I2cHid) -> Result<OwnedHandle, Option<libtoren::Error>> {
        // Like Linux, an `Interrupt` descriptor wins over a `GpioInt` one when firmware
        // lists both (some list a GPIO for wake-up as well).
        if target.flags & acpi::HAS_IRQ == 0 {
            return Err(None);
        }
        let notification = Notification::create()?;
        let mut mode = 0;
        if target.flags & acpi::IRQ_LEVEL != 0 {
            mode |= libtoren::IRQ_LINE_LEVEL;
        }
        if target.flags & acpi::IRQ_ACTIVE_LOW != 0 {
            mode |= libtoren::IRQ_LINE_ACTIVE_LOW;
        }
        libtoren::irq_line_bind(
            pci,
            Notification(notification.handle()),
            LINE_BIT,
            target.gsi,
            mode,
        )?;
        Ok(notification)
    }

    /// Read on each interrupt (and once per watchdog period) until the line proves not to
    /// work; returns why. A level line stays masked from its interrupt until the ack.
    fn interrupts(
        c: &mut Controller<Mmio>,
        device: &Device,
        pointer: &mut Pointer,
        pci: Handle,
        line: &OwnedHandle,
        buffer: &mut [u8],
    ) -> Result<&'static str, &'static str> {
        let mut watch = touchpad::LineWatch::new();
        let mut errors = 0u32;
        loop {
            let now = clock_get().unwrap_or(0);
            libtoren::hwlog::refresh(now);
            pointer.tick(now);
            // The button of a tap is let go in time, and the line is not judged by that.
            let until = now
                .saturating_add(touchpad::WATCHDOG_NS)
                .min(pointer.deadline());
            let fired = match Notification(line.handle()).wait(Deadline::At(until.max(1))) {
                Ok(bits) => bits & LINE_BIT != 0,
                Err(libtoren::Error::TimedOut) => false,
                Err(_) => return Ok("wait failed"),
            };
            let report = match device.sample(c, buffer) {
                Ok(Input::Report(report)) => {
                    errors = 0;
                    Some(report)
                }
                Ok(Input::Empty | Input::Bad(_)) => {
                    errors = 0;
                    None
                }
                Err(error) => {
                    errors += 1;
                    hwlog!("read failed ({errors} in a row): {error:?}");
                    if errors >= MAX_ERRORS {
                        return Err("the device stopped answering");
                    }
                    None
                }
            };
            let step = if fired {
                watch.interrupt(report)
            } else {
                watch.watchdog(report)
            };
            if step.apply
                && let Some(report) = report
            {
                pointer.apply(report);
            }
            if let Some(reason) = step.give_up {
                return Ok(reason);
            }
            if fired && libtoren::irq_line_ack(pci).is_err() {
                return Ok("interrupt storm");
            }
        }
    }

    fn sample(
        c: &mut Controller<Mmio>,
        device: &Device,
        pointer: &mut Pointer,
        buffer: &mut [u8],
    ) -> Result<(), &'static str> {
        let (mut empty, mut errors) = (0u32, 0u32);
        let mut repeats = touchpad::Repeats::new();
        loop {
            match device.sample(c, buffer) {
                Ok(Input::Report(report)) if !repeats.fresh(report) => {
                    errors = 0;
                    empty = empty.saturating_add(1);
                }
                Ok(Input::Report(report)) => {
                    empty = 0;
                    errors = 0;
                    pointer.apply(report);
                }
                Ok(Input::Empty | Input::Bad(_)) => empty = empty.saturating_add(1),
                Err(error) => {
                    errors += 1;
                    hwlog!("read failed ({errors} in a row): {error:?}");
                    if errors >= MAX_ERRORS {
                        return Err("the device stopped answering");
                    }
                }
            }
            let now = c.bus.now();
            pointer.tick(now);
            libtoren::hwlog::refresh(now);
            c.bus.sleep(touchpad::interval(empty));
        }
    }
}
