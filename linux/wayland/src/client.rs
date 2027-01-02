// SPDX-License-Identifier: MIT OR Apache-2.0

mod clipboard;
mod drawn;
mod fractions;
mod keys;
mod moves;
mod parts;
mod popups;
mod seat;
mod shapes;
mod viewports;

use crate::positioner::Positioner;
use crate::surface::{
    Area, Buffer, Fit, Limits, Next, Numbered, Pool, Region, Shell, State, Surface, add, clip,
};
use crate::wire::{Arguments, Malformed, event, request};
use crate::{Host, Layout, PIXEL, Rect, Screen, States, Window, Wish};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use clipboard::Clipboard;
pub use clipboard::Types;
use core::cell::RefCell;
use drawn::Parts;
use keys::Keys;
use seat::Pointer;
pub use seat::{Button, PointerEvent};

/// Numbers from here on are for objects that the server makes.
const SERVERS: u32 = 0xff00_0000;
const MAX_OBJECTS: usize = 4096;
/// Open files that no request has taken yet.
const MAX_FILES: usize = 64;
/// Open files for the program that it does not fetch: as many as `libwayland` takes with one message.
const MAX_OUTPUT_FILES: usize = 28;
/// Events that the program does not fetch.
const MAX_OUTPUT: usize = 1 << 20;
/// Sizes that the program was told and never answered.
const MAX_TOLD: usize = 64;

const DISPLAY: u32 = 1;

/// What the program can bind: the interface, and the newest version of it that is known here. The names of the
/// globals are the places in this table, from 1.
const GLOBALS: [(&str, u32, Kind); 15] = [
    ("wl_compositor", 4, Kind::Compositor),
    ("wl_shm", 1, Kind::Shm),
    ("wl_output", 4, Kind::Output(0)),
    ("xdg_wm_base", 5, Kind::Shell(0)),
    ("zxdg_decoration_manager_v1", 1, Kind::Decorations),
    ("wl_seat", 5, Kind::Seat(0)),
    ("wl_subcompositor", 1, Kind::Subcompositor),
    ("wl_data_device_manager", 3, Kind::DataManager),
    (
        "org_kde_kwin_server_decoration_manager",
        1,
        Kind::OldDecorations,
    ),
    ("zwp_relative_pointer_manager_v1", 1, Kind::MovesManager),
    ("zwp_pointer_constraints_v1", 1, Kind::Holds),
    ("wp_viewporter", 1, Kind::Viewporter),
    // Only with a graphics card.
    ("zwp_linux_dmabuf_v1", 4, Kind::Drawn(0)),
    ("wp_fractional_scale_manager_v1", 1, Kind::Fractions),
    ("wp_cursor_shape_manager_v1", 1, Kind::Shapes),
];

/// `wl_shm.format`: blue in the lowest byte.
const ARGB: u32 = 0;
const XRGB: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Display,
    Registry,
    Callback,
    Compositor,
    Region,
    Shm,
    Pool,
    Buffer,
    Surface,
    /// With the version that the program uses.
    Output(u32),
    /// `xdg_wm_base`, with its version.
    Shell(u32),
    Positioner,
    // All these with the number of their surface.
    ShellSurface(u32, u32),
    Toplevel(u32),
    Popup(u32),
    Subcompositor,
    /// With the number of its surface.
    Subsurface(u32),
    Viewporter,
    /// With the number of its surface.
    Viewport(u32),
    Fractions,
    /// With the number of its surface.
    Fraction(u32),
    /// `zwp_linux_dmabuf_v1`, with its version.
    Drawn(u32),
    /// What a picture of the graphics card is made of.
    Parts,
    Feedback,
    Decorations,
    Decoration(u32),
    /// The same in the protocol from before that one, which GTK still asks with.
    OldDecorations,
    OldDecoration(u32),
    // Both with their version.
    Seat(u32),
    Pointer(u32),
    MovesManager,
    /// With the number of its pointer.
    Moves(u32),
    Holds,
    /// Whether the mouse is to stay in one place, and not only inside.
    Hold {
        in_place: bool,
    },
    Keyboard,
    Shapes,
    ShapeDevice,
    DataManager,
    DataSource,
    DataDevice,
    DataOffer,
}

/// The program broke the protocol, or takes too much. It has been told, and its windows are closed. Send the rest
/// of the output and end the connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ended {
    /// For the log.
    pub reason: &'static str,
}

struct Fault {
    object: u32,
    code: u32,
    reason: &'static str,
}

fn fault<T>(object: u32, code: u32, reason: &'static str) -> Result<T, Fault> {
    Err(Fault {
        object,
        code,
        reason,
    })
}

// Codes of `wl_display.error`.
const NO_OBJECT: u32 = 0;
const NO_METHOD: u32 = 1;
const NO_MEMORY: u32 = 2;
const IMPLEMENTATION: u32 = 3;

impl From<Malformed> for Fault {
    fn from(_: Malformed) -> Fault {
        Fault {
            object: DISPLAY,
            code: NO_METHOD,
            reason: "a message that cannot be read",
        }
    }
}

type Done = Result<(), Fault>;

/// One connection of a program.
pub struct Client<H: Host> {
    screen: Screen,
    input: Vec<u8>,
    files: VecDeque<H::File>,
    output: Vec<u8>,
    output_files: Vec<H::File>,
    objects: BTreeMap<u32, Kind>,
    pools: BTreeMap<u32, Rc<RefCell<Pool<H::Memory>>>>,
    buffers: BTreeMap<u32, Rc<Buffer<H::Memory>>>,
    surfaces: BTreeMap<u32, Surface<H::Memory>>,
    /// For pictures that the graphics card draws.
    parts: BTreeMap<u32, Parts<H::File>>,
    regions: BTreeMap<u32, Rc<Region>>,
    positioners: BTreeMap<u32, Positioner>,
    /// It can have parts of windows, or menus, so what is under them has to stay known.
    has_parts: bool,
    /// It can draw for a screen whose units have no whole number of pixels.
    has_fractions: bool,
    serial: u32,
    pointer: Pointer,
    keys: Keys,
    clipboard: Clipboard,
    ended: Option<Ended>,
}

impl<H: Host> Client<H> {
    pub fn new(screen: Screen, layout: Layout) -> Client<H> {
        Client {
            screen,
            input: Vec::new(),
            files: VecDeque::new(),
            output: Vec::new(),
            output_files: Vec::new(),
            objects: [(DISPLAY, Kind::Display)].into(),
            pools: BTreeMap::new(),
            buffers: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            parts: BTreeMap::new(),
            regions: BTreeMap::new(),
            positioners: BTreeMap::new(),
            has_parts: false,
            has_fractions: false,
            serial: 0,
            pointer: Pointer::default(),
            keys: Keys::new(layout),
            clipboard: Clipboard::default(),
            ended: None,
        }
    }

    /// What the program sent, in pieces of any size, with the open files that came with it.
    pub fn receive(
        &mut self,
        host: &mut H,
        data: &[u8],
        files: impl IntoIterator<Item = H::File>,
    ) -> Result<(), Ended> {
        if let Some(ended) = self.ended {
            return Err(ended);
        }
        self.files.extend(files);
        self.input.extend_from_slice(data);
        let input = core::mem::take(&mut self.input);
        let mut rest = &input[..];
        if let Err(fault) = self.answer_all(host, &mut rest) {
            return Err(self.fail(host, &fault));
        }
        self.input = rest.into();
        Ok(())
    }

    fn answer_all(&mut self, host: &mut H, data: &mut &[u8]) -> Done {
        while let Some(request) = request(data)? {
            let object = request.object;
            let Some(kind) = self.objects.get(&object).copied() else {
                return fault(
                    DISPLAY,
                    NO_OBJECT,
                    "a request for an object that is not there",
                );
            };
            self.answer(host, object, kind, request.opcode, request.arguments)?;
            if self.output.len() > MAX_OUTPUT || self.output_files.len() > MAX_OUTPUT_FILES {
                return fault(DISPLAY, NO_MEMORY, "the program does not read its events");
            }
        }
        if self.files.len() > MAX_FILES {
            return fault(DISPLAY, NO_MEMORY, "too many open files");
        }
        Ok(())
    }

    fn fail(&mut self, host: &mut H, fault: &Fault) -> Ended {
        event(&mut self.output, DISPLAY, 0, |e| {
            e.uint(fault.object);
            e.uint(fault.code);
            e.string(fault.reason);
        });
        let ended = Ended {
            reason: fault.reason,
        };
        self.end(host);
        self.ended = Some(ended);
        ended
    }

    /// The connection is over: close the windows, and give back the memory.
    pub fn end(&mut self, host: &mut H) {
        for (window, surface) in core::mem::take(&mut self.surfaces) {
            if surface.shell.is_some_and(|shell| shell.state != State::New) {
                host.close(window);
            }
        }
        if core::mem::take(&mut self.clipboard).has_own() {
            host.copy(None);
        }
        self.regions.clear();
        self.parts.clear();
        self.buffers.clear();
        self.pools.clear();
        self.files.clear();
        self.input.clear();
        self.ended = Some(Ended { reason: "it ended" });
    }

    /// What to send to the program.
    pub fn output(&self) -> &[u8] {
        &self.output
    }

    /// Open files that have to go with the first byte of the output.
    pub fn output_files(&self) -> &[H::File] {
        &self.output_files
    }

    /// The first `len` bytes of the output were sent, and all the files if that is not 0.
    pub fn sent(&mut self, len: usize) {
        if len > 0 {
            self.output_files.clear();
        }
        self.output.drain(..len.min(self.output.len()));
    }

    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1);
        self.serial
    }

    /// Tell the program how its window is to be: its size in the program's units, 0 to choose itself.
    pub fn configure(&mut self, window: Window, width: u32, height: u32, states: States) {
        let serial = self.next_serial();
        let Some(surface) = self.surfaces.get_mut(&window) else {
            return;
        };
        let (Some(shell), Some(xdg)) = (&mut surface.shell, surface.xdg) else {
            return;
        };
        if shell.state == State::New {
            return;
        }
        if shell.told.len() >= MAX_TOLD {
            shell.told.pop_front();
        }
        shell.told.push_back(serial);
        // Its edges and corners are Toren's. A program that draws its own bar hears that something is at all four edges
        // (`tiled`): then it draws no shadow, and no round corners that would be black. But not while the
        // size is its own choice: at an edge GTK 3 then takes the smallest one, and Firefox began with a tiny window.
        let has_size = width > 0 && height > 0;
        let at_edges = if surface.own_bar && has_size && shell.version >= 2 {
            5..9
        } else {
            0..0
        };
        event(&mut self.output, shell.toplevel, 0, |e| {
            e.uint(width);
            e.uint(height);
            // The bits have the protocol's numbers.
            let states = (1..=4).filter(|state| states.0 & 1 << state != 0);
            e.words(states.chain(at_edges));
        });
        event(&mut self.output, xdg, 0, |e| e.uint(serial));
    }

    /// The user wants to close the window. The program may ask back, or do nothing.
    pub fn ask_to_close(&mut self, window: Window) {
        let surface = self.surfaces.get(&window);
        if let Some(shell) = surface.and_then(|surface| surface.shell.as_ref()) {
            event(&mut self.output, shell.toplevel, 1, |_| ());
        }
    }

    /// Whether the program waits for [`Client::drawn`]. It can also do that without a new picture.
    pub fn wants_drawn(&self, window: Window) -> bool {
        let mut surfaces = self.surfaces.iter();
        surfaces.any(|(number, s)| !s.frames.is_empty() && self.window_of(*number) == window)
    }

    /// The window's last picture was on the screen, at `milliseconds` of any clock: a good time to draw the next.
    pub fn drawn(&mut self, window: Window, milliseconds: u32) {
        let waiting = self.surfaces.iter().filter(|(_, s)| !s.frames.is_empty());
        let of_window = |number: &u32| {
            let root = self.window_of(*number);
            // Nothing tells when what is in no window is seen.
            let surface = self.surfaces.get(&root);
            root == window || surface.is_none_or(|surface| surface.shell.is_none())
        };
        let seen: Vec<u32> = waiting
            .map(|(number, _)| *number)
            .filter(of_window)
            .collect();
        let mut frames = Vec::new();
        for number in seen {
            if let Some(surface) = self.surfaces.get_mut(&number) {
                frames.append(&mut surface.frames);
            }
        }
        for frame in frames {
            event(&mut self.output, frame, 0, |e| e.uint(milliseconds));
            self.remove(frame);
        }
    }

    /// The program can use the number again.
    fn remove(&mut self, object: u32) {
        // The numbers of the server's own are free without a word.
        if self.objects.remove(&object).is_some() && object < SERVERS {
            event(&mut self.output, DISPLAY, 1, |e| e.uint(object));
        }
    }

    fn add(&mut self, object: u32, kind: Kind) -> Done {
        if object == 0 || object >= SERVERS || self.objects.contains_key(&object) {
            return fault(
                DISPLAY,
                NO_OBJECT,
                "a number for a new object that cannot be used",
            );
        }
        if self.objects.len() >= MAX_OBJECTS {
            return fault(DISPLAY, NO_MEMORY, "too many objects");
        }
        self.objects.insert(object, kind);
        Ok(())
    }

    fn answer(
        &mut self,
        host: &mut H,
        object: u32,
        kind: Kind,
        opcode: u16,
        mut args: Arguments<'_>,
    ) -> Done {
        let args = &mut args;
        match (kind, opcode) {
            (Kind::Display, 0) => {
                let callback = args.uint()?;
                self.add(callback, Kind::Callback)?;
                let serial = self.serial;
                event(&mut self.output, callback, 0, |e| e.uint(serial));
                self.remove(callback);
            }
            (Kind::Display, 1) => {
                let registry = args.uint()?;
                self.add(registry, Kind::Registry)?;
                for (name, (interface, version, kind)) in (1..).zip(GLOBALS) {
                    if !self.has(kind) {
                        continue;
                    }
                    event(&mut self.output, registry, 0, |e| {
                        e.uint(name);
                        e.string(interface);
                        e.uint(version);
                    });
                }
            }
            (Kind::Registry, 0) => self.bind(object, args)?,
            (Kind::Compositor, 0) => {
                let surface = args.uint()?;
                self.add(surface, Kind::Surface)?;
                self.surfaces.insert(surface, Surface::default());
            }
            (Kind::Compositor, 1) => {
                let region = args.uint()?;
                self.add(region, Kind::Region)?;
                self.regions.insert(region, Rc::default());
            }
            (Kind::Region, 0) => {
                self.regions.remove(&object);
                self.remove(object);
            }
            (Kind::Region, 1 | 2) => {
                let area = args.ints()?;
                if let Some(region) = self.regions.get_mut(&object) {
                    Rc::make_mut(region).change(opcode == 1, area);
                }
            }
            (Kind::Subcompositor, _) => self.answer_parts(object, opcode, args)?,
            (Kind::Subsurface(surface), _) => {
                self.answer_part(host, object, surface, opcode, args)?;
            }
            (Kind::Shm, 0) => self.create_pool(host, object, args)?,
            (Kind::Pool, 0) => self.create_buffer(object, args)?,
            (Kind::Pool, 1) => {
                // Its buffers keep the memory.
                self.pools.remove(&object);
                self.remove(object);
            }
            (Kind::Pool, 2) => self.resize_pool(host, object, args)?,
            (Kind::Buffer, 0) => {
                self.buffers.remove(&object);
                self.remove(object);
            }
            (Kind::Surface, _) => self.answer_surface(host, object, opcode, args)?,
            (Kind::Shell(_), 1) => {
                let positioner = args.uint()?;
                self.add(positioner, Kind::Positioner)?;
                self.positioners.insert(positioner, Positioner::default());
            }
            (Kind::Shell(version), 2) => self.shell_surface(object, version, args)?,
            // The answer to a ping, and nobody pings.
            (Kind::Shell(_), 3) => drop(args.uint()?),
            (Kind::Positioner, _) => self.answer_positioner(object, opcode, args)?,
            (Kind::ShellSurface(surface, version), _) => {
                self.answer_shell_surface(object, surface, version, opcode, args)?;
            }
            (Kind::Toplevel(surface), _) => {
                self.answer_toplevel(host, object, surface, opcode, args)?;
            }
            (Kind::Popup(surface), _) => self.answer_popup(host, object, surface, opcode, args)?,
            (Kind::Seat(version), _) => self.answer_seat(host, object, version, opcode, args)?,
            (Kind::Pointer(_), _) => self.answer_pointer(host, object, opcode, args)?,
            (Kind::Shapes, _) => self.answer_shapes(object, opcode, args)?,
            (Kind::ShapeDevice, _) => self.answer_shape(host, object, opcode, args)?,
            (Kind::MovesManager, _) => self.answer_moves(object, opcode, args)?,
            (Kind::Holds, _) => self.answer_holds(object, opcode, args)?,
            (Kind::Fractions, _) => self.answer_fractions(object, opcode, args)?,
            (Kind::Fraction(surface), 0) => self.end_fraction(object, surface),
            (Kind::Viewporter, _) => self.answer_viewports(object, opcode, args)?,
            (Kind::Viewport(surface), _) => {
                self.answer_viewport(object, surface, opcode, args)?;
            }
            (Kind::Hold { in_place }, _) => self.answer_hold(object, in_place, opcode, args)?,
            // The only request that there is.
            (Kind::Keyboard | Kind::Moves(_), 0) => self.remove(object),
            (Kind::DataManager, _) => self.answer_data_manager(object, opcode, args)?,
            (Kind::DataSource, _) => self.answer_data_source(host, object, opcode, args)?,
            (Kind::DataDevice, _) => self.answer_data_device(host, object, opcode, args)?,
            (Kind::DataOffer, _) => self.answer_data_offer(host, object, opcode, args)?,
            (Kind::Decorations, 1) => self.decorate(object, args)?,
            (Kind::Decoration(surface), 0) => {
                if let Some(shell) = self.shell(surface) {
                    shell.decoration = None;
                }
                self.remove(object);
            }
            (Kind::Decoration(surface), 1 | 2) => {
                let mode = if opcode == 1 { args.uint()? } else { 2 };
                if !matches!(mode, 1 | 2) {
                    return fault(object, 3, "no such mode");
                }
                let own = self.choose_bar(host, surface, mode == 1);
                event(&mut self.output, object, 0, |e| {
                    e.uint(if own { 1 } else { 2 })
                });
            }
            (Kind::Drawn(version), _) => self.answer_drawn(host, object, version, opcode, args)?,
            (Kind::Parts, _) => self.answer_picture_parts(host, object, opcode, args)?,
            (Kind::Output(_) | Kind::Decorations | Kind::OldDecoration(_) | Kind::Feedback, 0) => {
                self.remove(object);
            }
            (Kind::OldDecorations, 0) => {
                let (frame, surface) = (args.uint()?, args.uint()?);
                if !matches!(self.objects.get(&surface), Some(Kind::Surface)) {
                    return fault(DISPLAY, NO_OBJECT, "no such surface");
                }
                self.add(frame, Kind::OldDecoration(surface))?;
                event(&mut self.output, frame, 0, |e| e.uint(2));
            }
            (Kind::OldDecoration(surface), 1) => {
                let mode = args.uint()?;
                let own = self.choose_bar(host, surface, mode == 1);
                event(&mut self.output, object, 0, |e| {
                    e.uint(if own { 1 } else { 2 })
                });
            }
            (Kind::Shell(_), 0) => {
                if self.surfaces.values().any(|surface| surface.xdg.is_some()) {
                    return fault(object, 1, "it still has surfaces");
                }
                self.remove(object);
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        args.end()?;
        Ok(())
    }

    /// Whether programs hear of this global.
    fn has(&self, kind: Kind) -> bool {
        !matches!(kind, Kind::Drawn(_)) || self.screen.card.is_some()
    }

    fn bind(&mut self, registry: u32, args: &mut Arguments<'_>) -> Done {
        let (name, interface, version, object) =
            (args.uint()?, args.string()?, args.uint()?, args.uint()?);
        let global = name.checked_sub(1).and_then(|i| GLOBALS.get(i as usize));
        let global = global.filter(|(known, newest, kind)| {
            *known == interface && (1..=*newest).contains(&version) && self.has(*kind)
        });
        let Some((_, _, kind)) = global else {
            return fault(registry, NO_METHOD, "no such global");
        };
        let kind = match kind {
            Kind::Shell(_) => Kind::Shell(version),
            Kind::Seat(_) => Kind::Seat(version),
            Kind::Output(_) => Kind::Output(version),
            Kind::Drawn(_) => Kind::Drawn(version),
            kind => *kind,
        };
        self.add(object, kind)?;
        match kind {
            Kind::Shm => {
                for format in [ARGB, XRGB] {
                    event(&mut self.output, object, 0, |e| e.uint(format));
                }
            }
            Kind::Output(_) => self.describe_screen(object, version),
            Kind::Subcompositor => self.has_parts = true,
            Kind::Fractions => self.has_fractions = true,
            // Programs that never ask for a frame of their own hear it here.
            Kind::OldDecorations => event(&mut self.output, object, 0, |e| e.uint(2)),
            Kind::Seat(_) => self.describe_seat(object, version),
            Kind::Drawn(_) => self.describe_formats(object, version),
            _ => {}
        }
        Ok(())
    }

    fn describe_screen(&mut self, output: u32, version: u32) {
        let screen = self.screen;
        let out = &mut self.output;
        event(out, output, 0, |e| {
            let (width, height) = screen.millimetres;
            // The place, the size, and that nothing is known of its pixels.
            [0, 0, width, height, 0].into_iter().for_each(|n| e.int(n));
            e.string("Toren");
            e.string("screen");
            e.int(0);
        });
        event(out, output, 1, |e| {
            // The current mode, and the best one.
            e.uint(3);
            e.int(screen.width);
            e.int(screen.height);
            e.int(screen.refresh);
        });
        if version >= 4 {
            // Proton takes no screen without a name, and without a screen it starts over for ever.
            event(out, output, 4, |e| e.string("Toren-1"));
            event(out, output, 5, |e| e.string("Toren's screen"));
        }
        self.tell_scale(output, version);
    }

    fn tell_scale(&mut self, output: u32, version: u32) {
        // Older programs know nothing of a scale, nor of an end of the description.
        if version >= 2 {
            // The next whole number up: what the program draws is made smaller, and nothing is lost.
            let scale = self.screen.scale.div_ceil(PIXEL).max(1);
            event(&mut self.output, output, 3, |e| e.uint(scale));
            event(&mut self.output, output, 2, |_| ());
        }
    }

    /// The screen has another scale from now on, in parts of a pixel ([`PIXEL`]).
    pub fn set_scale(&mut self, scale: u32) {
        if core::mem::replace(&mut self.screen.scale, scale) == scale {
            return;
        }
        for fraction in self.surfaces.values().filter_map(|s| s.fraction) {
            event(&mut self.output, fraction, 0, |e| e.uint(scale));
        }
        let outputs = self.objects.iter().filter_map(|(number, kind)| match kind {
            Kind::Output(version) => Some((*number, *version)),
            _ => None,
        });
        for (output, version) in outputs.collect::<Vec<_>>() {
            self.tell_scale(output, version);
        }
    }

    /// Show the window's last picture once more, all of it: the host's pixels are new.
    pub fn show_again(&mut self, host: &mut H, window: Window) {
        if let Some(surface) = self.surfaces.get_mut(&window)
            && let Some((view, _)) = surface.view
        {
            surface.damage.clear();
            surface.damage.push(Rect { x: 0, y: 0, ..view });
            self.refresh(host, window, false);
        }
    }

    fn create_pool(&mut self, host: &mut H, shm: u32, args: &mut Arguments<'_>) -> Done {
        let (pool, len) = (args.uint()?, args.int()?);
        let Some(file) = self.files.pop_front() else {
            return fault(shm, 2, "no open file came with the pool");
        };
        let len = match u32::try_from(len) {
            Ok(len @ 1..) => len,
            _ => return fault(shm, 1, "a pool without a size"),
        };
        self.add(pool, Kind::Pool)?;
        let Some(memory) = host.map(file, len) else {
            return fault(shm, 2, "the pool's memory cannot be used");
        };
        let memory = Rc::new(RefCell::new(Pool { memory, len }));
        self.pools.insert(pool, memory);
        Ok(())
    }

    fn resize_pool(&mut self, host: &mut H, object: u32, args: &mut Arguments<'_>) -> Done {
        let len = args.int()?;
        let Some(pool) = self.pools.get(&object) else {
            return fault(object, NO_OBJECT, "no pool");
        };
        let mut pool = pool.borrow_mut();
        let len = u32::try_from(len).unwrap_or(0);
        if len < pool.len {
            return fault(object, NO_METHOD, "a pool cannot be made smaller");
        }
        if len > pool.len {
            if !host.grow(&mut pool.memory, len) {
                return fault(DISPLAY, NO_MEMORY, "the pool's memory cannot grow");
            }
            pool.len = len;
        }
        Ok(())
    }

    fn create_buffer(&mut self, object: u32, args: &mut Arguments<'_>) -> Done {
        let buffer = args.uint()?;
        let [offset, width, height, stride] = args.ints()?;
        let format = args.uint()?;
        if !matches!(format, ARGB | XRGB) {
            return fault(object, 0, "a format that was not offered");
        }
        let Some(pool) = self.pools.get(&object) else {
            return fault(object, NO_OBJECT, "no pool");
        };
        let place = u32::try_from(offset).ok().zip(u32::try_from(stride).ok());
        let end = place.and_then(|(offset, stride)| {
            Buffer::<H::Memory>::end(offset, (width, height, stride))
                .map(|end| (offset, stride, end))
        });
        let Some((offset, stride, _)) = end.filter(|(.., end)| *end <= pool.borrow().len) else {
            return fault(object, 1, "a picture that is not inside its pool");
        };
        let made = Buffer::new(
            pool.clone(),
            offset,
            (width, height, stride),
            format == XRGB,
        );
        self.add(buffer, Kind::Buffer)?;
        self.buffers.insert(buffer, Rc::new(made));
        Ok(())
    }

    fn shell(&mut self, surface: u32) -> Option<&mut Shell> {
        self.surfaces.get_mut(&surface)?.shell.as_mut()
    }

    fn answer_surface(
        &mut self,
        host: &mut H,
        object: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let Some(surface) = self.surfaces.get_mut(&object) else {
            return fault(DISPLAY, NO_OBJECT, "no surface");
        };
        match opcode {
            0 => {
                if surface.xdg.is_some() {
                    return fault(object, 4, "its window has to go first");
                }
                let parts = [
                    &surface.order,
                    surface.next_order.as_ref().unwrap_or(&surface.order),
                ];
                let parts: Vec<u32> = parts.into_iter().flatten().copied().collect();
                for part in parts {
                    self.take_out(host, part);
                }
                self.take_out(host, object);
                self.pointer.forget(object);
                let surface = self.surfaces.remove(&object).unwrap_or_default();
                for frame in surface.frames.into_iter().chain(surface.next.frames) {
                    self.remove(frame);
                }
                self.remove(object);
            }
            1 => {
                let (buffer, _) = (args.uint()?, args.ints::<2>()?);
                surface.next.attached = Some(if buffer == 0 {
                    None
                } else if let Some(attached) = self.buffers.get(&buffer) {
                    Some((buffer, attached.clone()))
                } else {
                    return fault(DISPLAY, NO_OBJECT, "no such picture");
                });
            }
            2 => add(&mut surface.next.damage, args.ints()?),
            3 => {
                let frame = args.uint()?;
                surface.next.frames.push(frame);
                self.add(frame, Kind::Callback)?;
            }
            // Where it is transparent is seen in its pixels.
            4 => drop(args.uint()?),
            5 => {
                let region = args.uint()?;
                surface.next.input = Some(if region == 0 {
                    None
                } else if let Some(region) = self.regions.get(&region) {
                    Some(region.clone())
                } else {
                    return fault(DISPLAY, NO_OBJECT, "no such region");
                });
            }
            6 => self.commit(host, object)?,
            7 => {
                // The screen is not turned, so no program has a reason to.
                if args.int()? != 0 {
                    return fault(DISPLAY, IMPLEMENTATION, "turned pictures are not supported");
                }
            }
            8 => match args.int()? {
                scale @ 1..=8 => surface.next.scale = Some(scale as u32),
                _ => return fault(object, 0, "no such scale"),
            },
            9 => add(&mut surface.next.pixel_damage, args.ints()?),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    fn commit(&mut self, host: &mut H, object: u32) -> Done {
        let Some(surface) = self.surfaces.get_mut(&object) else {
            return Ok(());
        };
        let next = core::mem::take(&mut surface.next);
        if self.waits(object) {
            self.cache(object, next);
            return Ok(());
        }
        let has_picture = matches!(next.attached, Some(Some(_)));
        self.apply(host, object, next)?;
        self.refresh(host, object, has_picture);
        if !self.has_parts
            && let Some(surface) = self.surfaces.get_mut(&object)
            && let Some((number, buffer)) = &mut surface.held
        {
            // The host has copied it. It stays here in case the program opens a menu over it.
            let (number, buffer) = (core::mem::take(number), buffer.clone());
            self.give_back(number, &buffer);
        }
        Ok(())
    }

    /// What the program committed is what the surface is now. The caller shows it.
    fn apply(&mut self, host: &mut H, object: u32, next: Next<H::Memory>) -> Done {
        let Some(surface) = self.surfaces.get_mut(&object) else {
            return Ok(());
        };
        let Next {
            attached,
            scale,
            crop,
            size,
            geometry,
            input,
            damage,
            pixel_damage,
            mut frames,
        } = next;
        surface.frames.append(&mut frames);
        let refit = scale.is_some() || crop.is_some() || size.is_some();
        surface.buffer_scale = scale.unwrap_or(surface.buffer_scale);
        surface.crop = crop.unwrap_or(surface.crop);
        surface.size = size.unwrap_or(surface.size);
        surface.geometry = geometry.or(surface.geometry);
        surface.input = input.unwrap_or(surface.input.take());
        let mut is_shown = surface.shell.is_some() || surface.sub.is_some();
        if surface.popup.is_some() {
            let picture = attached.as_ref().map(Option::is_some);
            is_shown = self.commit_popup(host, object, picture)?;
        }
        if !is_shown {
            // A cursor, a surface that is nothing yet, or a menu that is closed.
            if let Some(Some((number, buffer))) = attached {
                self.give_back_unless_in_use(number, &buffer);
            }
            return self.apply_parts(host, object);
        }
        let Some(surface) = self.surfaces.get_mut(&object) else {
            return Ok(());
        };
        if let Some(shell) = &mut surface.shell {
            if let Some(limits) = shell.limits.next.take() {
                shell.limits.now = limits;
                if shell.state != State::New {
                    host.set_limits(object, limits.least, limits.most);
                }
            }
            let xdg = surface.xdg.unwrap_or(object);
            match (shell.state, &attached) {
                (State::New | State::Waiting, Some(Some(_))) => {
                    return fault(xdg, 3, "a picture before the window's size was known");
                }
                (State::New, _) => {
                    shell.state = State::Waiting;
                    host.open(object);
                    if !shell.title.is_empty() {
                        host.set_title(object, &shell.title);
                    }
                    if !shell.program.is_empty() {
                        host.set_program(object, &shell.program);
                    }
                    if surface.own_bar {
                        host.draws_own_bar(object, true);
                    }
                    if shell.limits.now != Limits::default() {
                        host.set_limits(object, shell.limits.now.least, shell.limits.now.most);
                    }
                }
                (State::Shown, Some(None)) => {
                    // As if it had just been made.
                    *shell = Shell::new(shell.toplevel, shell.version, shell.decoration);
                    host.close(object);
                    self.is_hidden(host, object);
                }
                (_, Some(Some(_))) => shell.state = State::Shown,
                _ => {}
            }
        }
        self.attach(object, attached, refit, damage, pixel_damage)?;
        self.apply_parts(host, object)
    }

    /// The surface has a new picture, or none, or parts of the one that it has are new. With `refit` it can be shown
    /// in another way than before.
    fn attach(
        &mut self,
        object: u32,
        attached: Option<Option<Numbered<H::Memory>>>,
        refit: bool,
        damage: Vec<Area>,
        pixel_damage: Vec<Area>,
    ) -> Done {
        let Some(surface) = self.surfaces.get_mut(&object) else {
            return Ok(());
        };
        let before = match attached {
            Some(attached) => core::mem::replace(&mut surface.held, attached),
            None if refit => None,
            None => return Ok(()),
        };
        if let Some((_, buffer)) = &surface.held {
            // Firefox asks for its window alone, and draws its menus for the same scale.
            let screen = self.has_fractions.then_some(self.screen.scale);
            let (scale, crop) = (surface.buffer_scale, surface.crop);
            let fit = match Fit::new(buffer, scale, crop, surface.size, screen) {
                Ok(fit) => fit,
                Err((code, reason)) => {
                    return fault(surface.viewport.unwrap_or(DISPLAY), code, reason);
                }
            };
            let scale = fit.scale;
            surface.scale = scale;
            let view = if surface.shell.is_some() {
                fit.view(surface.geometry)
            } else {
                fit.whole()
            };
            let now = Some((view, fit));
            if now == surface.view {
                let damage = damage.into_iter().map(|area| (area, scale));
                let pixels = pixel_damage.into_iter();
                let pixels = pixels.map(|area| (fit.shows(area), PIXEL));
                for (area, scale) in damage.chain(pixels) {
                    if let Some(part) = clip(area, scale, view) {
                        surface.damage(part);
                    }
                }
            } else {
                surface.view = now;
                surface.damage.clear();
                surface.damage.push(Rect { x: 0, y: 0, ..view });
            }
        }
        if let Some((number, buffer)) = before {
            self.give_back_unless_in_use(number, &buffer);
        }
        Ok(())
    }

    /// The window shows nothing any more.
    fn is_hidden(&mut self, host: &mut H, window: Window) {
        self.close_popups(host, window);
        self.pointer_leaves(window);
        self.focus(host, window, false);
        let Some(surface) = self.surfaces.get_mut(&window) else {
            return;
        };
        (surface.view, surface.geometry) = (None, None);
        surface.shown.clear();
        if let Some((number, buffer)) = surface.held.take() {
            self.give_back_unless_in_use(number, &buffer);
        }
    }

    /// The program can draw on the picture again, if it still has it.
    fn give_back(&mut self, number: u32, buffer: &Rc<Buffer<H::Memory>>) {
        let same = self.buffers.get(&number);
        if same.is_some_and(|same| Rc::ptr_eq(same, buffer)) {
            event(&mut self.output, number, 0, |_| ());
        }
    }

    /// The window is on the screen, by all names that the program has for that.
    fn enter_screen(&mut self, surface: u32) {
        for (number, kind) in &self.objects {
            if matches!(kind, Kind::Output(_)) {
                event(&mut self.output, surface, 0, |e| e.uint(*number));
            }
        }
    }

    fn shell_surface(&mut self, base: u32, version: u32, args: &mut Arguments<'_>) -> Done {
        let (object, number) = (args.uint()?, args.uint()?);
        let Some(surface) = self.surfaces.get_mut(&number) else {
            return fault(DISPLAY, NO_OBJECT, "no such surface");
        };
        if surface.xdg.is_some() || surface.is_cursor || surface.sub.is_some() {
            return fault(base, 0, "the surface is something else already");
        }
        if matches!(surface.next.attached, Some(Some(_))) {
            return fault(base, 4, "the surface has a picture already");
        }
        surface.xdg = Some(object);
        self.add(object, Kind::ShellSurface(number, version))
    }

    fn answer_shell_surface(
        &mut self,
        object: u32,
        number: u32,
        version: u32,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let Some(surface) = self.surfaces.get_mut(&number) else {
            return fault(DISPLAY, NO_OBJECT, "no surface");
        };
        match opcode {
            0 => {
                if surface.shell.is_some() || surface.popup.is_some() {
                    return fault(object, 6, "its window has to go first");
                }
                surface.xdg = None;
                self.remove(object);
            }
            1 => {
                let toplevel = args.uint()?;
                if surface.shell.is_some() || surface.popup.is_some() {
                    return fault(object, 2, "it is a window already");
                }
                surface.shell = Some(Shell::new(toplevel, version, None));
                self.add(toplevel, Kind::Toplevel(number))?;
                if version >= 5 {
                    // It can be maximized, fill the screen, and be minimized. There is no menu.
                    event(&mut self.output, toplevel, 3, |e| e.words([2, 3, 4]));
                }
            }
            2 => {
                if surface.shell.is_some() || surface.popup.is_some() {
                    return fault(object, 2, "it is a window already");
                }
                self.new_popup(object, number, args)?;
            }
            3 => {
                let geometry: Area = args.ints()?;
                if geometry[2] <= 0 || geometry[3] <= 0 {
                    return fault(object, 5, "a window without a size");
                }
                surface.next.geometry = Some(geometry);
            }
            4 => {
                let serial = args.uint()?;
                if let Some(popup) = &mut surface.popup {
                    let mut told = popup.told.iter();
                    // One that is closed may answer late.
                    if let Some(place) = told.position(|(told, _)| *told == serial) {
                        popup.next_at = popup.told.drain(..=place).next_back().map(|(_, at)| at);
                        if popup.state == State::Waiting {
                            popup.state = State::Ready;
                        }
                    } else if !popup.is_dismissed {
                        return fault(object, 4, "a number that it was not told");
                    }
                    return Ok(());
                }
                let Some(shell) = &mut surface.shell else {
                    return fault(object, 1, "it is no window yet");
                };
                let Some(place) = shell.told.iter().position(|told| *told == serial) else {
                    return fault(object, 4, "a number that it was not told");
                };
                shell.told.drain(..=place);
                if shell.state == State::Waiting {
                    shell.state = State::Ready;
                }
            }
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    fn answer_toplevel(
        &mut self,
        host: &mut H,
        object: u32,
        window: Window,
        opcode: u16,
        args: &mut Arguments<'_>,
    ) -> Done {
        let Some(shell) = self.shell(window) else {
            return fault(DISPLAY, NO_OBJECT, "no window");
        };
        let known = shell.state != State::New;
        let mut wish = |wish| {
            if known {
                host.wish(window, wish);
            }
        };
        match opcode {
            0 => {
                if shell.decoration.is_some() {
                    return fault(object, 2, "its frame has to go first");
                }
                if known {
                    host.close(window);
                }
                if let Some(surface) = self.surfaces.get_mut(&window) {
                    surface.shell = None;
                }
                self.is_hidden(host, window);
                self.remove(object);
            }
            // Which window a dialog belongs to: not shown yet.
            1 => drop(args.uint()?),
            2 => {
                shell.title = args.string()?.into();
                if known {
                    host.set_title(window, &shell.title);
                }
            }
            3 => {
                shell.program = args.string()?.into();
                if known {
                    host.set_program(window, &shell.program);
                }
            }
            4 => drop(args.ints::<4>()?),
            5 => {
                args.ints::<2>()?;
                wish(Wish::Move);
            }
            6 => {
                args.ints::<3>()?;
                wish(Wish::Resize);
            }
            7 | 8 => {
                let [width, height] = args.ints()?.map(u32::try_from);
                let (Ok(width), Ok(height)) = (width, height) else {
                    return fault(object, 2, "a size below zero");
                };
                let mut limits = shell.limits.next.unwrap_or(shell.limits.now);
                if opcode == 7 {
                    limits.most = (width, height);
                } else {
                    limits.least = (width, height);
                }
                shell.limits.next = Some(limits);
            }
            9 | 10 => wish(Wish::Maximize(opcode == 9)),
            11 => {
                args.uint()?;
                wish(Wish::Fullscreen(true));
            }
            12 => wish(Wish::Fullscreen(false)),
            13 => wish(Wish::Minimize),
            _ => return fault(object, NO_METHOD, "an unknown request"),
        }
        Ok(())
    }

    /// Whether the program draws the window's title bar itself (ADR-0070). It is Toren's unless the program asks to,
    /// and a window that is on the screen keeps what it has. Returns what counts now.
    fn choose_bar(&mut self, host: &mut H, window: Window, own: bool) -> bool {
        let Some(surface) = self.surfaces.get_mut(&window) else {
            return own;
        };
        let state = surface.shell.as_ref().map(|shell| shell.state);
        if state != Some(State::Shown) && surface.own_bar != own {
            surface.own_bar = own;
            if !matches!(state, None | Some(State::New)) {
                host.draws_own_bar(window, own);
            }
        }
        surface.own_bar
    }

    fn decorate(&mut self, manager: u32, args: &mut Arguments<'_>) -> Done {
        let (object, toplevel) = (args.uint()?, args.uint()?);
        let Some(Kind::Toplevel(window)) = self.objects.get(&toplevel).copied() else {
            return fault(DISPLAY, NO_OBJECT, "no such window");
        };
        self.add(object, Kind::Decoration(window))?;
        match self.shell(window) {
            Some(shell) if shell.decoration.is_none() => shell.decoration = Some(object),
            _ => return fault(manager, 1, "the window has a frame already"),
        }
        event(&mut self.output, object, 0, |e| e.uint(2));
        Ok(())
    }
}

impl Shell {
    fn new(toplevel: u32, version: u32, decoration: Option<u32>) -> Shell {
        Shell {
            toplevel,
            version,
            decoration,
            state: State::New,
            told: VecDeque::new(),
            title: String::new(),
            program: String::new(),
            limits: Default::default(),
        }
    }
}
