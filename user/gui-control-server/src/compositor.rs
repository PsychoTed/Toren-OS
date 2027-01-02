// SPDX-License-Identifier: MIT OR Apache-2.0

use super::{
    buffers::Buffers,
    close::Close,
    picker::{AppIdentity, GRANT_HOME, Job, Picker},
    resize::{Geometry, Resize},
    slots::{NoRoom, Slots},
};
use libtoren::Error;
use toren_gui_proto::installed::is_windows_program;
use toren_gui_proto::{
    ClientMessage, CloseDecision, CompositorEvent, CompositorMessage, Damage, ObjectKind, Output,
    Page, PickEnd, PickKind, PickRequest, PointerEvent, PointerShape, Rejection, SizeSpec, Title,
    WindowAction, WindowState,
    clip::Clip,
    control::{Request, Session},
    installed::Name,
    pick::{MAX_PICK_NAME_BYTES, valid_name},
    powerbox::Failure,
};

pub struct Client {
    id: u64,
    session: Session,
    follow_up: FollowUp,
    close: Close,
    resize: Resize,
    keys: Keys,
    /// The app's size wish (ADR-0033 section 8), once it sent one.
    size_spec: Option<SizeSpec>,
    /// When the app last received a key press or pointer press: it may ask
    /// for full screen or maximize only in answer to one.
    input_at: Option<u64>,
    /// The launched app behind this window; none for windows the session
    /// started itself, which may not ask for files.
    app: Option<AppIdentity>,
    /// The number of the clip that it knows ([`Picker::clip`]).
    clip: u64,
    /// Focus and minimize (protocol 13): what the window is now, and what
    /// it was last told; `None` until it sent `SelectActivity`.
    activity: Activity,
    told: Option<Activity>,
    /// The buffer epoch of the frame the transport keeps for this window:
    /// only then may the next one copy no more than its damage.
    kept: Option<u64>,
}

/// Whether keys go to a window and whether it is minimized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub focused: bool,
    pub minimized: bool,
}

impl Activity {
    fn event(self) -> CompositorEvent {
        CompositorEvent::Activity {
            focused: self.focused,
            minimized: self.minimized,
        }
    }
}

impl Client {
    pub fn new(id: u64, generation: u64, width: u32, height: u32) -> Option<Self> {
        let mut session = Session::new(generation, width, height)?;
        session.set_scale(crate::scale::percent());
        Some(Self {
            id,
            session,
            follow_up: FollowUp::Idle,
            close: Close::default(),
            resize: Resize::new(width, height),
            keys: Keys::new(),
            size_spec: None,
            input_at: None,
            clip: 0,
            app: None,
            activity: Activity {
                focused: false,
                minimized: false,
            },
            told: None,
            kept: None,
        })
    }

    /// Record the launched app and its manifest grants (ADR-0036/0037).
    pub fn set_app(&mut self, app: AppIdentity) {
        self.app = Some(app);
    }

    /// The launched app behind this window, if any.
    #[cfg_attr(test, allow(dead_code))]
    pub fn app(&self) -> Option<AppIdentity> {
        self.app
    }
    #[cfg_attr(test, allow(dead_code))]
    /// Before the first `Configure`: take a new buffer size and the
    /// current output scale (a client connected before the scale was read).
    pub fn rescale(&mut self, width: u32, height: u32) {
        if self.session.initial_size_open() {
            self.session.set_size(width, height);
            self.session.set_scale(crate::scale::percent());
            self.resize = Resize::new(width, height).in_state(self.geometry().state);
        }
    }

    /// Before the first `Configure`: the window is the desktop itself.
    #[cfg_attr(test, allow(dead_code))]
    pub fn set_desk(&mut self) {
        self.session.set_state(WindowState::Desktop);
        self.resize.active.state = WindowState::Desktop;
    }

    pub fn key(&mut self, code: u16, pressed: bool) {
        if self.keys.enabled && !self.closed() && code & 0x7f != 0 {
            self.keys.push(code, pressed);
        }
    }

    /// Queue a pointer event in surface coordinates. Dropped unless the
    /// window selected pointer input and reads input.
    pub fn pointer(&mut self, x: i32, y: i32, event: PointerEvent) {
        if self.keys.enabled && self.keys.pointer && !self.closed() {
            self.keys.push_pointer(x, y, event);
        }
    }

    /// Whether the user pressed a key or a button in the window less than `limit` ago.
    fn answers_input(&self, now: u64, limit: u64) -> bool {
        self.input_at
            .is_some_and(|at| now.saturating_sub(at) < limit)
    }

    pub fn clear_keys(&mut self) {
        if self.keys.enabled {
            self.keys.reset();
        }
    }

    pub fn waiting_event(&self) -> CompositorEvent {
        let event = self.window_event();
        if event == CompositorEvent::Rejected(Rejection::NoEvent) {
            self.keys.event()
        } else {
            event
        }
    }

    fn window_event(&self) -> CompositorEvent {
        self.close
            .event()
            .or_else(|| self.resize.event())
            .or_else(|| {
                (self.told.is_some_and(|told| told != self.activity) && !self.closed())
                    .then(|| self.activity.event())
            })
            .unwrap_or_else(|| self.follow_up.event())
    }

    /// Record whether keys go to this window and whether it is minimized.
    /// A window that selected activity hears the change at its next poll.
    pub fn set_activity(&mut self, focused: bool, minimized: bool) {
        self.activity = Activity {
            focused: focused && !minimized,
            minimized,
        };
    }

    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn request_close(&mut self, serial: u64, now: u64) {
        if self.session.ready() {
            self.close.request(serial, now);
        }
    }
    pub fn deadline(&self) -> Option<u64> {
        self.close
            .deadline()
            .into_iter()
            .chain(self.resize.deadline())
            .min()
    }
    pub fn expire(&mut self, now: u64) {
        self.close.expire(now);
        self.resize.expire(now);
    }
    pub fn geometry(&self) -> Geometry {
        self.resize.active
    }

    /// Whether the client has to hear of the scale in use.
    #[cfg_attr(test, allow(dead_code))]
    pub fn outdated(&self) -> bool {
        self.resize.outdated()
    }

    pub fn prompt(&self) -> bool {
        self.close.prompt()
    }
    pub fn closed(&self) -> bool {
        self.close.closed()
    }
    pub fn wait_close(&mut self) {
        self.close.wait();
    }

    /// The app handles Esc itself, so Esc does not leave full screen.
    pub fn uses_escape(&self) -> bool {
        self.size_spec.is_some_and(|spec| spec.uses_escape)
    }
}

/// How long after a key or pointer press an app may still ask for the window
/// to follow the mouse, or to be minimized (ADR-0033 section 8).
pub const USER_ACTION_NS: u64 = 1_000_000_000;

/// The same for full screen or maximize, a dialog or another app's window ([`ClientEvent::Pick`]). An app can have work
/// to do first: Firefox on a busy computer asks seconds after the click. Browsers give web pages as long for theirs.
pub const USER_REQUEST_NS: u64 = 5_000_000_000;

const KEY_CAPACITY: usize = 64;
const KEY_RELEASE: u16 = 0x8000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Queued {
    /// A set-1 code, with KEY_RELEASE set for a release. A bare KEY_RELEASE
    /// is the reset marker: every key counts as released.
    Key(u16),
    Pointer {
        x: i32,
        y: i32,
        event: PointerEvent,
    },
}

/// Keys and pointer events for one window, in arrival order. Both are opt-in:
/// keys after the first ReadKey or WaitEvent, the pointer after SelectPointer.
struct Keys {
    events: [Queued; KEY_CAPACITY],
    head: usize,
    len: usize,
    enabled: bool,
    pointer: bool,
    /// The last queued pointer event left the pointer on the surface.
    inside: bool,
    /// The queue filled up: input is dropped until the client reads the
    /// reset marker at its head.
    overflowed: bool,
}

impl Keys {
    const fn new() -> Self {
        Self {
            events: [Queued::Key(0); KEY_CAPACITY],
            head: 0,
            len: 0,
            enabled: false,
            pointer: false,
            inside: false,
            overflowed: false,
        }
    }

    /// Replace what is queued with the reset marker. Input after it is
    /// queued behind it: a focus change starts afresh, but must not cost the
    /// client the press that follows (GUI-153).
    fn reset(&mut self) {
        self.overflowed = false;
        self.head = 0;
        self.len = 1;
        self.events[0] = Queued::Key(KEY_RELEASE);
        if self.inside {
            self.len = 2;
            self.events[1] = Queued::Pointer {
                x: 0,
                y: 0,
                event: PointerEvent::Leave,
            };
            self.inside = false;
        }
    }

    fn enqueue(&mut self, event: Queued) {
        if self.len == KEY_CAPACITY {
            self.reset();
            self.overflowed = true;
        } else if !self.overflowed {
            self.events[(self.head + self.len) % KEY_CAPACITY] = event;
            self.len += 1;
        }
    }

    fn push(&mut self, code: u16, pressed: bool) {
        self.enqueue(Queued::Key(code | if pressed { 0 } else { KEY_RELEASE }));
    }

    fn push_pointer(&mut self, x: i32, y: i32, event: PointerEvent) {
        if event == PointerEvent::Leave && !self.inside {
            return;
        }
        let tail = (self.head + self.len + KEY_CAPACITY - 1) % KEY_CAPACITY;
        if event == PointerEvent::Motion
            && self.len > 1
            && matches!(
                self.events[tail],
                Queued::Pointer {
                    event: PointerEvent::Motion,
                    ..
                }
            )
        {
            // Only the newest position of a run of motion matters. The head
            // may already be in a prepared reply, so it is never replaced.
            self.events[tail] = Queued::Pointer { x, y, event };
            return;
        }
        let (x, y) = if event == PointerEvent::Leave {
            (0, 0)
        } else {
            (x, y)
        };
        self.enqueue(Queued::Pointer { x, y, event });
        if !self.overflowed {
            self.inside = event != PointerEvent::Leave;
        }
    }

    fn event(&self) -> CompositorEvent {
        if self.len == 0 {
            return CompositorEvent::Rejected(Rejection::NoEvent);
        }
        match self.events[self.head] {
            Queued::Key(event) => CompositorEvent::KeyInput {
                code: event & !KEY_RELEASE,
                pressed: event & KEY_RELEASE == 0,
            },
            Queued::Pointer { x, y, event } => CompositorEvent::Pointer { x, y, event },
        }
    }

    fn delivered(&mut self) {
        self.enabled = true;
        self.overflowed = false;
        if self.len != 0 {
            self.head = (self.head + 1) % KEY_CAPACITY;
            self.len -= 1;
        }
    }
}

/// A reply and its state changes. Dropping an undelivered reply drops its
/// donated capability and leaves the previous registration in place.
pub struct Reply<T> {
    pub message: CompositorMessage,
    pub empty: bool,
    pub wait: bool,
    close_answer: Option<CloseDecision>,
    title: Option<Title>,
    pointer: Option<PointerShape>,
    client_id: u64,
    registration: Option<(u64, Registered<T>)>,
    /// The notification to raise, and its bits.
    wake: Option<(T, u64)>,
    used: Option<u64>,
    /// The window's area and the part of it that was copied.
    staged: Option<(Damage, Damage)>,
    resized: Option<Geometry>,
    state_only: bool,
    read_key: bool,
    select_pointer: bool,
    size_spec: Option<SizeSpec>,
    wish: Option<Wish>,
    pick: Option<PickRequest>,
    /// The reply is the window's oldest pick result.
    pick_result: bool,
    now: u64,
}

struct Registered<T> {
    memory: T,
    epoch: u64,
}

/// What an app asks for its window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    State(WindowState),
    Action(WindowAction),
}

pub trait PixelTransport<T> {
    fn output(&self, index: usize) -> Option<Output>;
    /// The screen's own columns and rows; what is drawn may have fewer.
    fn screen(&self) -> Option<(u32, u32)> {
        None
    }
    fn set_title(&mut self, client: u64, title: Title) -> Result<(), Error>;
    /// What the pointer looks like over the window's content.
    fn set_pointer(&mut self, client: u64, shape: PointerShape) -> Result<(), Error>;
    fn validate(&self, memory: &T, area: Damage) -> Result<bool, Error>;
    /// Whether the capability is a notification this process may only raise.
    fn validate_wake(&self, notification: &T) -> bool;
    /// Stage a validated frame privately: at least the pixels in `damage`,
    /// which lies inside `area`. The server handles a single reply at a time
    /// and calls present only after delivering that reply.
    fn copy_and_check(
        &mut self,
        client: u64,
        memory: &T,
        frame: u64,
        area: Damage,
        damage: Damage,
    ) -> Result<CopyResult, Error>;
    /// Show the staged frame, drawn for `scale` percent. `Some` means it is on the screen and kept, so
    /// the next one may damage less than the window.
    fn present(
        &mut self,
        client: u64,
        area: Damage,
        setup: crate::scale::Setup,
        damage: Damage,
    ) -> Result<Option<u64>, Error>;
    /// The app's size wish arrived (ADR-0033 section 8). Returns the
    /// clamped first size in physical pixels, if the transport places windows.
    fn size_wish(&mut self, _client: u64, _spec: SizeSpec) -> Option<(u32, u32)> {
        None
    }
    /// The app asked for this and the rules allow it; the transport changes
    /// the window when it can.
    fn window_wish(&mut self, _client: u64, _wish: Wish) {}
}

#[cfg_attr(test, allow(dead_code))]
pub enum CopyResult {
    Copied,
    Revoked,
    InvalidPixels,
    Unavailable,
}

/// The results of picks waiting for their window to read them
/// (`FileChosen`, `PickEnded`), oldest first per window. A window has at
/// most one pick open and none while results of an earlier one wait, and
/// a pick has at most one `FileChosen`, so two entries per window fit, and
/// two more for a window that started with a file from Files.
const RESULTS: usize = 4;

struct PickResult<T> {
    client: u64,
    serial: u64,
    /// `None` for `PickEnded`.
    chosen: Option<(ObjectKind, T)>,
    ended: PickEnd,
    /// Of a pick the window did not ask for (`OpenInApp`).
    given: bool,
    name: [u8; MAX_PICK_NAME_BYTES],
    name_len: u8,
}

/// The notification an app sleeps on (protocol 14).
struct Wake<T> {
    notification: T,
    bits: u64,
    /// The app has read all its events since the last raise.
    armed: bool,
}

struct Results<T> {
    list: Slots<Option<PickResult<T>>>,
    /// Arrival order of `list`, so a window reads its own in order.
    seq: Slots<u64>,
    next_seq: u64,
    /// How many there are: most of the time none, and every window is asked in every pass.
    count: usize,
}

impl<T> Results<T> {
    /// The index of a window's oldest one.
    fn index(&self, client: u64) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        (0..self.list.len())
            .filter(|&i| self.list[i].as_ref().is_some_and(|r| r.client == client))
            .min_by_key(|&i| self.seq[i])
    }

    /// A window's oldest one.
    fn first(&self, client: u64) -> Option<&PickResult<T>> {
        self.list[self.index(client)?].as_ref()
    }

    fn take(&mut self, client: u64) -> Option<PickResult<T>> {
        let index = self.index(client)?;
        self.count -= 1;
        self.list[index].take()
    }

    fn queue(&mut self, result: PickResult<T>) -> Result<(), Failure> {
        let free = self.list.iter().position(Option::is_none);
        let free = free.ok_or(Failure::Busy)?;
        self.list[free] = Some(result);
        self.seq[free] = self.next_seq;
        self.next_seq += 1;
        self.count += 1;
        Ok(())
    }
}

pub struct Compositor<T> {
    /// By window.
    wakes: Slots<Option<Wake<T>>>,
    buffers: Buffers<Registered<T>>,
    damage: Damage,
    picker: Picker,
    results: Results<T>,
    /// The capability of the `FileChosen` just delivered: it moved with
    /// the reply ([`Self::take_delivered_handle`]).
    delivered_handle: Option<T>,
    program: Option<Program<T>>,
}

/// What came of a `StartFile`, or of a file for a Windows program to open. The app that asked does not get to know.
pub struct Program<T> {
    pub name: Name,
    /// If it is to start.
    pub file: Option<T>,
    pub kind: ProgramKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramKind {
    Linux,
    /// By its whole name, as the user was asked.
    Windows,
    /// No program: one is to open it, whose windows come with this ticket.
    Document(u64),
}

/// A program or a file for one, by the job that brings it. `None`: a window gets the file.
fn program_kind(job: &Job, name: &str) -> Option<ProgramKind> {
    match job.request.kind {
        PickKind::StartFile if is_windows_program(name) => Some(ProgramKind::Windows),
        PickKind::StartFile => Some(ProgramKind::Linux),
        PickKind::OpenInApp => job.ticket().map(ProgramKind::Document),
        _ => None,
    }
}

impl<T> Compositor<T> {
    pub const fn new(damage: Damage) -> Self {
        Self {
            wakes: Slots::new(),
            buffers: Buffers::new(),
            damage,
            picker: Picker::new(),
            results: Results {
                list: Slots::new(),
                seq: Slots::new(),
                next_seq: 1,
                count: 0,
            },
            delivered_handle: None,
            program: None,
        }
    }

    pub fn picker(&mut self) -> &mut Picker {
        &mut self.picker
    }

    /// Have room for this many windows, whose clients have the ids below that.
    pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
        self.buffers.make_room(windows)?;
        self.picker.make_room(windows)?;
        self.results.seq.make_room(windows * RESULTS)?;
        self.results.list.make_room(windows * RESULTS)?;
        self.wakes.make_room(windows)
    }

    /// Raise the window's notification if an event waits and the app may be
    /// asleep. `raise` returns false when the notification is gone.
    #[cfg_attr(test, allow(dead_code))]
    pub fn wake(&mut self, client: &Client, raise: impl FnOnce(&T, u64) -> bool) {
        let waits = client.waiting_event() != CompositorEvent::Rejected(Rejection::NoEvent)
            || self.has_pick_result(client.id);
        if let Some(slot) = self.wakes.get_mut(client.id as usize)
            && let Some(wake) = slot
            && wake.armed
            && waits
        {
            if raise(&wake.notification, wake.bits) {
                wake.armed = false;
            } else {
                *slot = None;
            }
        }
    }

    pub fn has_pick_result(&self, client: u64) -> bool {
        self.results.first(client).is_some()
    }

    fn result_event(&self, client: u64) -> Option<CompositorEvent> {
        let result = self.results.first(client)?;
        Some(match &result.chosen {
            Some((kind, _)) => CompositorEvent::FileChosen {
                serial: result.serial,
                kind: *kind,
            },
            None => CompositorEvent::PickEnded {
                serial: result.serial,
                reason: result.ended,
            },
        })
    }

    /// The name and capability of the window's next `FileChosen`.
    pub fn chosen(&self, client: u64) -> Option<(&str, &T)> {
        let result = self.results.first(client)?;
        let (_, handle) = result.chosen.as_ref()?;
        let name = core::str::from_utf8(&result.name[..result.name_len as usize]).ok()?;
        Some((name, handle))
    }

    /// The capability that left with the last delivered `FileChosen`.
    #[cfg_attr(test, allow(dead_code))]
    pub fn take_delivered_handle(&mut self) -> Option<T> {
        self.delivered_handle.take()
    }

    /// The powerbox chose an object for a pick: queue it for the window.
    pub fn pick_chosen(
        &mut self,
        serial: u64,
        kind: ObjectKind,
        name: &str,
        handle: T,
    ) -> Result<(), Failure> {
        let job = *self.picker.job(serial).ok_or(Failure::Unknown)?;
        if name.is_empty() || name.len() > MAX_PICK_NAME_BYTES {
            return Err(Failure::Malformed);
        }
        let program = program_kind(&job, name);
        // The desktop takes one at a time.
        if (program.is_some() && self.program.is_some()) || !self.picker.mark_chosen(serial) {
            return Err(Failure::Busy);
        }
        if let Some(program) = program {
            if kind != ObjectKind::File {
                return Err(Failure::Malformed);
            }
            self.picker.set_can_start(false);
            self.program = Some(Program {
                name: Name::clean(name).unwrap_or(Name::EMPTY),
                file: Some(handle),
                kind: program,
            });
            return Ok(());
        }
        let mut stored = [0; MAX_PICK_NAME_BYTES];
        stored[..name.len()].copy_from_slice(name.as_bytes());
        self.results.queue(PickResult {
            client: job.client,
            serial,
            chosen: Some((kind, handle)),
            given: job.request.kind == PickKind::OpenInApp,
            ended: PickEnd::Done,
            name: stored,
            name_len: name.len() as u8,
        })
    }

    /// A pick is over: queue its `PickEnded`.
    pub fn pick_ended(&mut self, serial: u64, reason: PickEnd) -> Result<(), Failure> {
        let name = self.picker.texts(serial).unwrap_or_default().name;
        let name = Name::clean(name.rsplit('/').next().unwrap_or(name));
        let job = self.picker.end(serial).ok_or(Failure::Unknown)?;
        if let Some(kind) = program_kind(&job, "") {
            let failed = matches!(reason, PickEnd::NotAllowed | PickEnd::Unavailable);
            if failed && self.program.is_none() {
                self.program = Some(Program {
                    name: name.unwrap_or(Name::EMPTY),
                    file: None,
                    kind,
                });
            }
            return Ok(());
        }
        self.results.queue(PickResult {
            client: job.client,
            serial,
            chosen: None,
            ended: reason,
            given: job.request.kind == PickKind::OpenInApp,
            name: [0; MAX_PICK_NAME_BYTES],
            name_len: 0,
        })
    }

    /// What the user has copied or cut in another window, if this one is of an app that may know and does not yet.
    pub fn clip_for(&self, client: &Client) -> Option<Option<Clip<'_>>> {
        let may_know = client.app.is_some_and(|app| app.grants & GRANT_HOME != 0);
        let (number, path, cut) = self.picker.clip();
        let clip = (!path.is_empty()).then_some(Clip { path, cut });
        (may_know && client.clip != number).then_some(clip)
    }

    /// Hand it over, as [`toren_gui_proto::clip`] says.
    pub fn give_clip(&mut self, client: &mut Client, handle: T) -> Result<(), Failure> {
        self.give(client.id, ObjectKind::Clip, "clip", handle)?;
        client.clip = self.picker.clip().0;
        Ok(())
    }

    /// A shortcut ([`toren_gui_proto::shortcut`]) for the desktop's own window to put there, with the program's name.
    pub fn give_shortcut(&mut self, client: u64, name: &str, handle: T) -> Result<(), Failure> {
        self.give(client, ObjectKind::Shortcut, name, handle)
    }

    /// Something that the window did not ask for.
    fn give(
        &mut self,
        client: u64,
        kind: ObjectKind,
        name: &str,
        handle: T,
    ) -> Result<(), Failure> {
        if !valid_name(name) {
            return Err(Failure::Malformed);
        }
        let mut stored = [0; MAX_PICK_NAME_BYTES];
        stored[..name.len()].copy_from_slice(name.as_bytes());
        self.results.queue(PickResult {
            client,
            serial: self.picker.take_serial(),
            chosen: Some((kind, handle)),
            given: true,
            ended: PickEnd::Done,
            name: stored,
            name_len: name.len() as u8,
        })
    }

    /// A program from a file to start, or to say that it cannot.
    pub fn take_program(&mut self) -> Option<Program<T>> {
        self.program.take()
    }

    /// The powerbox connected (its first call) or went away; going away
    /// ends every open pick with `Unavailable`.
    pub fn set_powerbox(&mut self, connected: bool) {
        let results = &mut self.results;
        self.picker.set_powerbox(connected, |job| {
            if program_kind(&job, "").is_none() {
                let _ = results.queue(PickResult {
                    client: job.client,
                    serial: job.serial,
                    chosen: None,
                    ended: PickEnd::Unavailable,
                    given: job.request.kind == PickKind::OpenInApp,
                    name: [0; MAX_PICK_NAME_BYTES],
                    name_len: 0,
                });
            }
        });
    }

    /// A window is gone: its undelivered results go with it (their
    /// capabilities close), its pick ends, and if it was a launched app
    /// the powerbox is told, so that the app's grants go.
    fn forget_client(&mut self, client: &Client) {
        if let Some(wake) = self.wakes.get_mut(client.id as usize) {
            *wake = None;
        }
        while self.results.take(client.id).is_some() {}
        self.picker.close_window(client.id);
        if let Some(app) = client.app.filter(|app| !app.is_installed()) {
            self.picker.app_exited(app.instance);
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn set_resize_limit(&mut self, damage: Damage) {
        self.damage = damage;
    }

    pub fn configure(
        &mut self,
        client: &mut Client,
        serial: u64,
        area: Damage,
        state: WindowState,
    ) -> bool {
        if !client.session.ready()
            || client.closed()
            || serial == 0
            || area.x != 0
            || area.y != 0
            || area.width == 0
            || area.height == 0
            || area.width > self.damage.width
            || area.height > self.damage.height
        {
            return false;
        }
        client.resize.configure(serial, area, state);
        self.retire_old_buffers(client);
        true
    }

    pub fn prepare(
        &mut self,
        client: &Client,
        request: Option<ClientMessage>,
        donated: Option<T>,
        now: u64,
        transport: &mut impl PixelTransport<T>,
    ) -> Result<Reply<T>, Error> {
        let mut reply = Reply {
            empty: false,
            close_answer: None,
            title: None,
            pointer: None,
            client_id: client.id,
            message: client
                .session
                .response(CompositorEvent::Rejected(Rejection::Malformed)),
            registration: None,
            wake: None,
            used: None,
            staged: None,
            resized: None,
            wait: false,
            state_only: false,
            read_key: false,
            select_pointer: false,
            size_spec: None,
            wish: None,
            pick: None,
            pick_result: false,
            now,
        };
        reply.message = match client.session.route(request) {
            Request::Reply(message) => message,
            Request::Poll => {
                let mut event = client.window_event();
                if event == CompositorEvent::Rejected(Rejection::NoEvent)
                    && let Some(result) = self.result_event(client.id)
                {
                    reply.pick_result = true;
                    event = result;
                }
                client.session.response(event)
            }
            Request::WaitEvent if client.keys.enabled => {
                let mut event = client.waiting_event();
                if event == CompositorEvent::Rejected(Rejection::NoEvent)
                    && let Some(result) = self.result_event(client.id)
                {
                    reply.pick_result = true;
                    event = result;
                }
                reply.read_key = matches!(
                    event,
                    CompositorEvent::KeyInput { .. } | CompositorEvent::Pointer { .. }
                );
                reply.wait =
                    !client.closed() && event == CompositorEvent::Rejected(Rejection::NoEvent);
                client.session.response(event)
            }
            Request::CloseAnswer { serial, decision } => {
                if client.close.accepts(serial) {
                    reply.close_answer = Some(decision);
                    if decision == CloseDecision::Close {
                        client.session.response(CompositorEvent::SurfaceClosed)
                    } else {
                        reply.empty = true;
                        reply.message
                    }
                } else {
                    reply.empty = true;
                    reply.message
                }
            }
            Request::Submit {
                configure_serial, ..
            } if configure_serial != 0 && client.resize.ack(configure_serial).is_none() => {
                reply.empty = true;
                reply.message
            }
            _ if client.closed() => client
                .session
                .response(CompositorEvent::Rejected(Rejection::Session)),
            Request::WaitEvent => client
                .session
                .response(CompositorEvent::Rejected(Rejection::Session)),
            Request::ReadKey => {
                reply.read_key = true;
                client.session.response(client.keys.event())
            }
            Request::SelectPointer => {
                reply.select_pointer = true;
                client.session.response(CompositorEvent::PointerSelected)
            }
            Request::SelectWake { bits } => match donated {
                Some(notification)
                    if transport.validate_wake(&notification)
                        && (client.id as usize) < self.wakes.len() =>
                {
                    reply.wake = Some((notification, bits));
                    client.session.response(CompositorEvent::WakeSelected)
                }
                _ => reply.message,
            },
            Request::SelectActivity => client.session.response(client.activity.event()),
            Request::AskPage => {
                let page = client.app.and_then(|app| Page::new(app.place));
                client
                    .session
                    .response(CompositorEvent::Page(page.unwrap_or_default()))
            }
            Request::AskScreen => client.session.response(match transport.screen() {
                Some((width, height)) => CompositorEvent::Screen { width, height },
                None => CompositorEvent::Rejected(Rejection::Unavailable),
            }),
            Request::RequestSize(spec) => {
                reply.size_spec = Some(spec);
                client.session.response(CompositorEvent::SizeRequested)
            }
            // Normal is always allowed; maximize and full screen only in
            // answer to a user action the app received. The compositor may
            // still not change the window (a fixed size, a pending resize).
            Request::RequestState(state)
                if client.geometry().state != WindowState::Desktop
                    && (state == WindowState::Normal
                        || (state != WindowState::Tiled
                            && client.answers_input(now, USER_REQUEST_NS))) =>
            {
                reply.wish = Some(Wish::State(state));
                client.session.response(CompositorEvent::StateRequested)
            }
            Request::RequestAction(action) if client.answers_input(now, USER_ACTION_NS) => {
                reply.wish = Some(Wish::Action(action));
                client.session.response(CompositorEvent::StateRequested)
            }
            Request::RequestState(_) | Request::RequestAction(_) => client
                .session
                .response(CompositorEvent::Rejected(Rejection::NotAllowed)),
            // A file pick (ADR-0037): the same user-action rule, one per
            // window, then the powerbox draws the dialog.
            Request::Pick(request) => {
                let recent = client.answers_input(now, USER_REQUEST_NS);
                // A result of a pick it did not ask for (`OpenInApp`) may wait.
                let waits = self.results.first(client.id);
                let waits = waits.is_some_and(|result| !result.given);
                let admitted = if waits {
                    Err(Rejection::PickerBusy)
                } else {
                    self.picker.admit(client.id, client.app, recent, &request)
                };
                let event = match admitted {
                    Ok(serial) => {
                        reply.pick = Some(request);
                        if matches!(
                            request.kind,
                            PickKind::OpenInApp
                                | PickKind::OpenWith
                                | PickKind::StartFile
                                | PickKind::ShowFolder
                                | PickKind::ShowRights
                                | PickKind::StartProgram
                                | PickKind::ChooseProgram
                                | PickKind::Clip
                        ) {
                            CompositorEvent::StateRequested
                        } else {
                            CompositorEvent::PickStarted { serial }
                        }
                    }
                    Err(reason) => CompositorEvent::Rejected(reason),
                };
                client.session.response(event)
            }
            Request::SetTitle(title) => {
                reply.title = Some(super::title::sanitize(title));
                client.session.response(CompositorEvent::TitleSet)
            }
            Request::SetPointer(shape) => {
                reply.pointer = Some(shape);
                client.session.response(CompositorEvent::StateRequested)
            }
            Request::GetOutput { index } => client.session.response(CompositorEvent::Output {
                index,
                output: transport.output(index as usize),
            }),
            Request::RegisterBuffer { buffer } => {
                if let Some(memory) = donated {
                    let geometry = client.resize.registration();
                    let event = match self.buffers.check_capacity(client.id, buffer, now) {
                        Err(reason) => CompositorEvent::Rejected(reason),
                        Ok(()) if transport.validate(&memory, geometry.area)? => {
                            reply.registration = Some((
                                buffer,
                                Registered {
                                    memory,
                                    epoch: geometry.epoch,
                                },
                            ));
                            CompositorEvent::BufferRegistered { buffer }
                        }
                        Ok(()) => CompositorEvent::Rejected(Rejection::Malformed),
                    };
                    client.session.response(event)
                } else {
                    reply.message
                }
            }
            Request::Submit {
                frame,
                buffer,
                damage,
                configure_serial,
            } => {
                let ack = client.resize.ack(configure_serial);
                let geometry = ack.unwrap_or(client.geometry());
                let state_only =
                    damage.is_empty() && ack.is_some() && geometry.shows_same(client.geometry());
                let deferred = !state_only && ack.is_some() && client.prompt();
                let registration = self
                    .buffers
                    .get(client.id, buffer)
                    .filter(|entry| entry.epoch == geometry.epoch);
                // A frame that answers a configure is a whole one. Any other
                // may name the part that changed.
                let fits = if ack.is_some() {
                    damage == geometry.area
                } else {
                    !damage.is_empty() && damage.within(geometry.area)
                };
                let damage = if client.kept == Some(geometry.epoch) {
                    damage
                } else {
                    geometry.area
                };
                let event = if !state_only && !fits {
                    CompositorEvent::Rejected(Rejection::Malformed)
                } else if !state_only && !deferred && client.follow_up != FollowUp::Idle {
                    CompositorEvent::Rejected(Rejection::Session)
                } else if deferred && registration.is_some() {
                    CompositorEvent::Rejected(Rejection::ResizeDeferred)
                } else if let Some(registration) = registration {
                    let copied = if state_only {
                        CopyResult::Copied
                    } else {
                        transport.copy_and_check(
                            client.id,
                            &registration.memory,
                            frame,
                            geometry.area,
                            damage,
                        )?
                    };
                    match copied {
                        CopyResult::Copied => {
                            reply.staged = (!state_only).then_some((geometry.area, damage));
                            reply.state_only = state_only;
                            reply.resized = ack;
                            reply.used = Some(buffer);
                            CompositorEvent::Released { frame }
                        }
                        CopyResult::Revoked => {
                            self.buffers.remove(client.id, buffer);
                            CompositorEvent::Rejected(Rejection::UnknownBuffer)
                        }
                        CopyResult::InvalidPixels => {
                            CompositorEvent::Rejected(Rejection::Malformed)
                        }
                        CopyResult::Unavailable => {
                            CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
                        }
                    }
                } else {
                    CompositorEvent::Rejected(Rejection::UnknownBuffer)
                };
                client.session.response(event)
            }
        };
        Ok(reply)
    }

    pub fn delivered(
        &mut self,
        client: &mut Client,
        reply: Reply<T>,
        transport: &mut impl PixelTransport<T>,
    ) -> Result<(), Error> {
        if client.id != reply.client_id {
            return Err(Error::InvalidArgument);
        }
        if let Some(decision) = reply.close_answer {
            client.close.answer(decision, reply.now);
            if client.closed() {
                self.remove_surface(client);
            }
        }
        if reply.empty {
            return Ok(());
        }
        if let Some(title) = reply.title {
            transport.set_title(client.id, title)?;
        }
        if let Some(shape) = reply.pointer {
            transport.set_pointer(client.id, shape)?;
        }
        if reply.read_key {
            client.keys.delivered();
            if matches!(
                reply.message.event,
                CompositorEvent::KeyInput { pressed: true, .. }
                    | CompositorEvent::Pointer {
                        event: PointerEvent::Press(_),
                        ..
                    }
            ) {
                client.input_at = Some(reply.now);
            }
        }
        if let Some(wish) = reply.wish {
            transport.window_wish(client.id, wish);
        }
        if let (Some(request), Some(app)) = (reply.pick, client.app) {
            self.picker.start(client.id, app, request);
            if request.kind == PickKind::Clip {
                client.clip = self.picker.clip().0;
            }
            let opens = matches!(request.kind, PickKind::OpenInApp | PickKind::StartFile);
            if app.is_installed() && opens
                || matches!(
                    request.kind,
                    PickKind::ShowFolder
                        | PickKind::ShowRights
                        | PickKind::StartProgram
                        | PickKind::ChooseProgram
                )
            {
                // One press opens one window.
                client.input_at = None;
            }
        }
        if reply.pick_result
            && let Some(result) = self.results.take(client.id)
        {
            self.delivered_handle = result.chosen.map(|(_, handle)| handle);
        }
        if reply.select_pointer {
            client.keys.pointer = true;
        }
        if let Some(spec) = reply.size_spec {
            client.size_spec = Some(spec);
            if let Some((width, height)) = transport.size_wish(client.id, spec)
                && client.session.initial_size_open()
            {
                // No Configure and no buffer exist yet: the first Configure
                // and the buffer geometry both take the app's size.
                client.session.set_size(width, height);
                client.session.set_scale(crate::scale::percent());
                client.resize = Resize::new(width, height).in_state(client.geometry().state);
            }
        }
        client.close.delivered(reply.message.event);
        if let CompositorEvent::Activity { focused, minimized } = reply.message.event {
            client.told = Some(Activity { focused, minimized });
        }
        if let Some((id, memory)) = reply.registration {
            self.buffers
                .insert(client.id, id, reply.now, memory)
                .map_err(|_| Error::InvalidArgument)?;
        }
        if let Some(id) = reply.used {
            self.buffers.refresh(client.id, id, reply.now);
        }
        if let Some((notification, bits)) = reply.wake {
            let wake = self.wakes.get_mut(client.id as usize);
            *wake.ok_or(Error::InvalidArgument)? = Some(Wake {
                notification,
                bits,
                armed: true,
            });
        }
        if reply.message.event == CompositorEvent::Rejected(Rejection::NoEvent)
            && let Some(Some(wake)) = self.wakes.get_mut(client.id as usize)
        {
            wake.armed = true;
        }
        let presented = match reply.staged {
            Some((area, damage)) => {
                let geometry = reply.resized.unwrap_or(client.geometry());
                let presented = transport.present(client.id, area, geometry.setup, damage)?;
                client.kept = presented.map(|_| geometry.epoch);
                presented
            }
            None => None,
        };
        if let Some(geometry) = reply.resized {
            client.resize.commit(geometry);
            self.retire_old_buffers(client);
        }
        client.resize.delivered(reply.message.event, reply.now);
        client.session.delivered(reply.message);
        if !reply.state_only {
            client.follow_up.delivered(reply.message.event, presented);
        }
        Ok(())
    }

    /// Submissions finish copying and unmapping before reply delivery.
    /// The displayed frame lives in private memory, so neither it nor a
    /// queued frame outcome needs a retired registration.
    fn retire_old_buffers(&mut self, client: &Client) {
        self.buffers
            .retain_client(client.id, |entry| client.resize.keeps_epoch(entry.epoch));
    }

    pub fn confirm_close(&mut self, client: &mut Client) {
        if client.close.confirm() {
            self.remove_surface(client);
        }
    }

    fn remove_surface(&mut self, client: &mut Client) {
        self.buffers.disconnect(client.id);
        self.forget_client(client);
        client.follow_up = FollowUp::Idle;
        client.resize.cancel();
    }

    pub fn disconnect(&mut self, client: Client) {
        self.buffers.disconnect(client.id);
        self.forget_client(&client);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FollowUp {
    Idle,
    Outcome { frame: u64, presented: Option<u64> },
    Draw,
}

impl FollowUp {
    fn event(self) -> CompositorEvent {
        match self {
            Self::Idle => CompositorEvent::Rejected(Rejection::NoEvent),
            Self::Outcome {
                frame,
                presented: Some(monotonic_ns),
            } => CompositorEvent::Presented {
                frame,
                monotonic_ns,
            },
            Self::Outcome {
                frame,
                presented: None,
            } => CompositorEvent::Discarded { frame },
            Self::Draw => CompositorEvent::DrawNext,
        }
    }

    fn delivered(&mut self, event: CompositorEvent, presented: Option<u64>) {
        *self = match (*self, event) {
            (Self::Idle, CompositorEvent::Released { frame }) => Self::Outcome { frame, presented },
            (
                Self::Outcome { .. },
                CompositorEvent::Discarded { .. } | CompositorEvent::Presented { .. },
            ) => Self::Draw,
            (Self::Draw, CompositorEvent::DrawNext) => Self::Idle,
            (state, _) => state,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use toren_gui_proto::{ClientEvent, PointerButton};

    const DAMAGE: Damage = Damage {
        x: 0,
        y: 0,
        width: 192,
        height: 80,
    };

    #[derive(Clone, Copy)]
    enum Buffer {
        Valid(u8),
        Revoked,
        Invalid,
        Unavailable,
    }

    struct HostPixels(
        Cell<Option<u8>>,
        [Output; 2],
        Option<u8>,
        Option<(u64, Title)>,
        /// The damage of the last copy.
        Option<Damage>,
        /// What `present` answers: shown at this time, or discarded.
        Option<u64>,
    );

    impl PixelTransport<Buffer> for HostPixels {
        fn output(&self, index: usize) -> Option<Output> {
            self.1.get(index).copied()
        }

        fn set_title(&mut self, client: u64, title: Title) -> Result<(), Error> {
            self.3 = Some((client, title));
            Ok(())
        }

        fn set_pointer(&mut self, _: u64, _: PointerShape) -> Result<(), Error> {
            Ok(())
        }

        fn validate(&self, memory: &Buffer, _: Damage) -> Result<bool, Error> {
            Ok(!matches!(memory, Buffer::Invalid))
        }

        fn copy_and_check(
            &mut self,
            _: u64,
            memory: &Buffer,
            _: u64,
            _: Damage,
            damage: Damage,
        ) -> Result<CopyResult, Error> {
            self.4 = Some(damage);
            Ok(match memory {
                Buffer::Valid(pixel) => {
                    self.2 = Some(*pixel);
                    CopyResult::Copied
                }
                Buffer::Revoked => CopyResult::Revoked,
                Buffer::Invalid => CopyResult::InvalidPixels,
                Buffer::Unavailable => CopyResult::Unavailable,
            })
        }
        fn validate_wake(&self, notification: &Buffer) -> bool {
            matches!(notification, Buffer::Valid(_))
        }

        fn present(
            &mut self,
            _: u64,
            _: Damage,
            _: crate::scale::Setup,
            damage: Damage,
        ) -> Result<Option<u64>, Error> {
            assert_eq!(self.4, Some(damage));
            self.0.set(self.2.take());
            Ok(self.5)
        }
    }

    struct Harness {
        compositor: Compositor<Buffer>,
        transport: HostPixels,
    }

    impl Harness {
        fn new() -> Self {
            let mut compositor = Compositor::new(DAMAGE);
            compositor.make_room(8).unwrap();
            Self {
                compositor,
                transport: HostPixels(
                    Cell::new(None),
                    [
                        Output {
                            id: 1,
                            x: 0,
                            y: 0,
                            width: 1920,
                            height: 1080,
                        },
                        Output {
                            id: 2,
                            x: -1280,
                            y: 0,
                            width: 1280,
                            height: 720,
                        },
                    ],
                    None,
                    None,
                    None,
                    None,
                ),
            }
        }

        fn call(
            &mut self,
            client: &mut Client,
            event: ClientEvent,
            cap: Option<Buffer>,
        ) -> CompositorEvent {
            let reply = self.prepare(client, event, cap);
            let event = reply.message.event;
            self.compositor
                .delivered(client, reply, &mut self.transport)
                .unwrap();
            event
        }

        fn prepare(
            &mut self,
            client: &Client,
            event: ClientEvent,
            cap: Option<Buffer>,
        ) -> Reply<Buffer> {
            self.compositor
                .prepare(
                    client,
                    Some(ClientMessage {
                        generation: 0,
                        event,
                    }),
                    cap,
                    0,
                    &mut self.transport,
                )
                .unwrap()
        }
    }

    const REGISTER: ClientEvent = ClientEvent::RegisterBuffer { buffer: 1 };
    const SUBMIT: ClientEvent = ClientEvent::Submit {
        buffer: 1,
        frame: 1,
        configure_serial: 0,
        damage: DAMAGE,
    };

    fn ready(host: &mut Harness, id: u64) -> Client {
        let mut client = Client::new(id, 0, 192, 80).unwrap();
        host.call(&mut client, ClientEvent::Connect, None);
        for _ in 0..2 {
            host.call(&mut client, ClientEvent::NextEvent, None);
        }
        client
    }

    #[test]
    fn a_frame_copies_its_damage_only_when_the_one_before_is_kept() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(1)));
        let part = Damage {
            x: 8,
            y: 16,
            width: 8,
            height: 16,
        };
        let submit = |host: &mut Harness, client: &mut Client, damage, shown| {
            host.transport.4 = None;
            host.transport.5 = shown;
            let event = ClientEvent::Submit {
                frame: 1,
                buffer: 1,
                configure_serial: 0,
                damage,
            };
            let reply = host.call(client, event, None);
            while host.call(client, ClientEvent::NextEvent, None)
                != CompositorEvent::Rejected(Rejection::NoEvent)
            {}
            (reply, host.transport.4)
        };
        let released = CompositorEvent::Released { frame: 1 };
        // Nothing kept yet: the whole window, whatever the app says.
        assert_eq!(
            submit(&mut host, &mut client, part, None),
            (released, Some(DAMAGE))
        );
        // The last frame was discarded, so once more.
        assert_eq!(
            submit(&mut host, &mut client, part, Some(5)),
            (released, Some(DAMAGE))
        );
        assert_eq!(
            submit(&mut host, &mut client, part, Some(6)),
            (released, Some(part))
        );
        // Outside the window, or empty: refused without a copy.
        let malformed = (CompositorEvent::Rejected(Rejection::Malformed), None);
        for bad in [
            Damage { x: 185, ..part },
            Damage { y: 65, ..part },
            Damage {
                x: u32::MAX - 8,
                ..part
            },
            Damage {
                width: DAMAGE.width + 1,
                ..DAMAGE
            },
        ] {
            assert_eq!(submit(&mut host, &mut client, bad, Some(7)), malformed);
        }
        // A new size: the frame that answers it is a whole one, and nothing
        // of the old size is reused.
        let area = Damage {
            width: 160,
            height: 64,
            ..DAMAGE
        };
        assert!(
            host.compositor
                .configure(&mut client, 9, area, WindowState::Normal)
        );
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(
            &mut client,
            ClientEvent::RegisterBuffer { buffer: 2 },
            Some(Buffer::Valid(2)),
        );
        let answer = |damage| ClientEvent::Submit {
            frame: 2,
            buffer: 2,
            configure_serial: 9,
            damage,
        };
        assert_eq!(
            host.call(&mut client, answer(part), None),
            CompositorEvent::Rejected(Rejection::Malformed)
        );
        assert_eq!(
            host.call(&mut client, answer(area), None),
            CompositorEvent::Released { frame: 2 }
        );
        assert_eq!(host.transport.4, Some(area));
    }

    #[test]
    fn a_sleeping_app_is_raised_once_per_batch_of_events() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let other = ready(&mut host, 1);
        let wake = ClientEvent::SelectWake { bits: 4 };
        let malformed = CompositorEvent::Rejected(Rejection::Malformed);
        assert_eq!(host.call(&mut client, wake, None), malformed);
        assert_eq!(
            host.call(&mut client, wake, Some(Buffer::Invalid)),
            malformed
        );
        for id in [1, 2] {
            // The second one replaces the first.
            assert_eq!(
                host.call(&mut client, wake, Some(Buffer::Valid(id))),
                CompositorEvent::WakeSelected
            );
        }
        let raises = |host: &mut Harness, client: &Client, works| {
            let mut raised = None;
            host.compositor.wake(client, |notification, bits| {
                let Buffer::Valid(id) = notification else {
                    panic!("an unchecked capability")
                };
                raised = Some((*id, bits));
                works
            });
            raised
        };
        let empty = CompositorEvent::Rejected(Rejection::NoEvent);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        assert_eq!(raises(&mut host, &client, true), None);
        client.key(0x1e, true);
        client.key(0x1e, false);
        assert_eq!(raises(&mut host, &client, true), Some((2, 4)));
        assert_eq!(raises(&mut host, &client, true), None);
        assert_eq!(raises(&mut host, &other, true), None);
        // One key read, one still waits: the app is awake and reads on.
        assert_ne!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        assert_eq!(raises(&mut host, &client, true), None);
        assert_ne!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        // An event that came before it slept is raised too.
        client.request_close(3, 0);
        assert_eq!(raises(&mut host, &client, false), Some((2, 4)));
        // That one failed: the notification is gone.
        host.call(&mut client, ClientEvent::ReadKey, None);
        assert_eq!(raises(&mut host, &client, true), None);
    }

    #[test]
    fn waiting_client_only_completes_when_it_has_an_event() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let wait = ClientEvent::WaitEvent;
        assert_eq!(
            host.call(&mut client, wait, None),
            CompositorEvent::Rejected(Rejection::Session)
        );
        host.call(&mut client, ClientEvent::ReadKey, None);
        assert!(host.prepare(&client, wait, None).wait);

        client.key(0x1e, true);
        client.request_close(1, 0);
        assert!(!host.prepare(&client, wait, None).wait);
        assert_eq!(
            host.call(&mut client, wait, None),
            CompositorEvent::CloseRequested { serial: 1 }
        );
        assert_eq!(
            host.call(&mut client, wait, None),
            CompositorEvent::KeyInput {
                code: 0x1e,
                pressed: true
            }
        );
        assert!(host.prepare(&client, wait, None).wait);
    }

    #[test]
    fn keyboard_read_is_opt_in_and_overflow_discards_pending_keystrokes() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.key(0x1e, true);
        let empty = CompositorEvent::Rejected(Rejection::NoEvent);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        let event = CompositorEvent::KeyInput {
            code: 0x1e,
            pressed: true,
        };
        client.key(0x1e, true);
        let pending = host.prepare(&client, ClientEvent::ReadKey, None);
        assert_eq!(pending.message.event, event);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), event);

        for _ in 0..KEY_CAPACITY + 2 {
            client.key(0x1c, true);
        }
        let reset = CompositorEvent::KeyInput {
            code: 0,
            pressed: false,
        };
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), reset);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
        client.key(0x1e, true);
        client.clear_keys();
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), reset);
        assert_eq!(host.call(&mut client, ClientEvent::ReadKey, None), empty);
    }

    #[test]
    fn activity_is_opt_in_and_reports_only_the_latest_change() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let empty = CompositorEvent::Rejected(Rejection::NoEvent);
        let activity = |focused, minimized| CompositorEvent::Activity { focused, minimized };
        // Not selected: a client that cannot decode the event never sees it.
        client.set_activity(true, false);
        assert_eq!(host.call(&mut client, ClientEvent::NextEvent, None), empty);
        assert_eq!(
            host.call(&mut client, ClientEvent::SelectActivity, None),
            activity(true, false)
        );
        assert_eq!(host.call(&mut client, ClientEvent::NextEvent, None), empty);
        // Two changes between polls: only where it ended up.
        client.set_activity(false, false);
        client.set_activity(true, true);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            activity(false, true)
        );
        assert_eq!(host.call(&mut client, ClientEvent::NextEvent, None), empty);
        // A change and back before a poll is no change.
        client.set_activity(true, false);
        client.set_activity(false, true);
        assert_eq!(host.call(&mut client, ClientEvent::NextEvent, None), empty);
        // A waiting client is woken by it.
        client.set_activity(true, false);
        host.call(&mut client, ClientEvent::ReadKey, None);
        assert!(!host.prepare(&client, ClientEvent::WaitEvent, None).wait);
        assert_eq!(
            host.call(&mut client, ClientEvent::WaitEvent, None),
            activity(true, false)
        );
    }

    #[test]
    fn pointer_input_is_opt_in_ordered_with_keys_and_coalesces_motion() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let empty = CompositorEvent::Rejected(Rejection::NoEvent);
        let read = ClientEvent::ReadKey;
        host.call(&mut client, read, None);
        // Not selected yet: dropped, so a client that cannot decode pointer
        // events never receives one.
        client.pointer(1, 2, PointerEvent::Press(PointerButton::Left));
        assert_eq!(host.call(&mut client, read, None), empty);
        assert_eq!(
            host.call(&mut client, ClientEvent::SelectPointer, None),
            CompositorEvent::PointerSelected
        );
        let at = |x, y, event| CompositorEvent::Pointer { x, y, event };
        client.pointer(1, 2, PointerEvent::Motion);
        client.pointer(3, 4, PointerEvent::Motion);
        client.pointer(5, 6, PointerEvent::Motion);
        client.key(0x1e, true);
        client.pointer(5, 6, PointerEvent::Press(PointerButton::Right));
        client.pointer(-7, 6, PointerEvent::Motion);
        client.pointer(9, 6, PointerEvent::Motion);
        for expected in [
            at(1, 2, PointerEvent::Motion),
            at(5, 6, PointerEvent::Motion),
            CompositorEvent::KeyInput {
                code: 0x1e,
                pressed: true,
            },
            at(5, 6, PointerEvent::Press(PointerButton::Right)),
            at(9, 6, PointerEvent::Motion),
            empty,
        ] {
            assert_eq!(host.call(&mut client, read, None), expected);
        }
        // Losing input while the pointer is on the surface ends with Leave,
        // after the key reset marker; a second Leave is not queued.
        client.clear_keys();
        client.pointer(0, 0, PointerEvent::Leave);
        for expected in [
            CompositorEvent::KeyInput {
                code: 0,
                pressed: false,
            },
            at(0, 0, PointerEvent::Leave),
            empty,
        ] {
            assert_eq!(host.call(&mut client, read, None), expected);
        }
        client.pointer(3, 3, PointerEvent::Wheel(-1));
        assert!(!host.prepare(&client, ClientEvent::WaitEvent, None).wait);
        assert_eq!(
            host.call(&mut client, ClientEvent::WaitEvent, None),
            at(3, 3, PointerEvent::Wheel(-1))
        );
    }

    /// GUI-153: a click right after a focus change was dropped when the
    /// client had not yet read the reset marker, so a slow app lost it.
    #[test]
    fn input_after_a_focus_change_waits_behind_the_reset_marker() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let read = ClientEvent::ReadKey;
        host.call(&mut client, read, None);
        host.call(&mut client, ClientEvent::SelectPointer, None);
        let at = |x, y, event| CompositorEvent::Pointer { x, y, event };
        let press = PointerEvent::Press(PointerButton::Left);
        let release = PointerEvent::Release(PointerButton::Left);
        let marker = CompositorEvent::KeyInput {
            code: 0,
            pressed: false,
        };
        let empty = CompositorEvent::Rejected(Rejection::NoEvent);
        client.key(0x1e, true);
        client.clear_keys();
        client.pointer(3, 4, press);
        client.pointer(9, 4, PointerEvent::Motion);
        client.pointer(9, 4, release);
        for expected in [
            marker,
            at(3, 4, press),
            at(9, 4, PointerEvent::Motion),
            at(9, 4, release),
            empty,
        ] {
            assert_eq!(host.call(&mut client, read, None), expected);
        }
        // Too much input still drops everything until the marker is read.
        for _ in 0..KEY_CAPACITY + 1 {
            client.key(0x1c, true);
        }
        client.pointer(3, 4, press);
        assert_eq!(host.call(&mut client, read, None), marker);
        client.pointer(9, 4, release);
        for expected in [at(0, 0, PointerEvent::Leave), at(9, 4, release)] {
            assert_eq!(host.call(&mut client, read, None), expected);
        }
        assert_eq!(host.call(&mut client, read, None), empty);
    }

    #[test]
    fn keep_open_and_resize_are_independent_across_two_windows() {
        let mut host = Harness::new();
        let mut resizing = ready(&mut host, 0);
        let mut staying = ready(&mut host, 1);
        for (client, page) in [(&mut resizing, 11), (&mut staying, 12)] {
            host.call(client, REGISTER, Some(Buffer::Valid(page)));
            assert_eq!(
                host.call(client, SUBMIT, None),
                CompositorEvent::Released { frame: 1 }
            );
            host.call(client, ClientEvent::NextEvent, None);
            assert_eq!(
                host.call(client, ClientEvent::NextEvent, None),
                CompositorEvent::DrawNext
            );
        }

        staying.request_close(3, 10);
        let area = Damage {
            width: 160,
            height: 64,
            ..DAMAGE
        };
        assert!(
            host.compositor
                .configure(&mut resizing, 4, area, WindowState::Normal)
        );
        assert_eq!(
            host.call(&mut staying, ClientEvent::NextEvent, None),
            CompositorEvent::CloseRequested { serial: 3 }
        );
        host.call(
            &mut staying,
            ClientEvent::CloseAnswer {
                serial: 3,
                decision: CloseDecision::KeepOpen,
            },
            None,
        );
        assert_eq!(staying.deadline(), None);
        assert!(!staying.close.accepts(3));
        staying.expire(u64::MAX);
        assert!(!staying.prompt() && !staying.closed());

        assert_eq!(
            host.call(&mut resizing, ClientEvent::NextEvent, None),
            CompositorEvent::Configure {
                width: 160,
                height: 64,
                serial: 4,
                state: WindowState::Normal,
                scale: 100,
            }
        );
        assert_eq!(resizing.geometry().area, DAMAGE);
        host.call(
            &mut resizing,
            ClientEvent::RegisterBuffer { buffer: 2 },
            Some(Buffer::Valid(13)),
        );
        assert_eq!(
            host.call(
                &mut resizing,
                ClientEvent::Submit {
                    frame: 2,
                    buffer: 2,
                    configure_serial: 4,
                    damage: area,
                },
                None
            ),
            CompositorEvent::Released { frame: 2 }
        );
        assert_eq!(resizing.geometry().area, area);
        assert_eq!(host.transport.0.get(), Some(13));
        assert_eq!(staying.geometry().area, DAMAGE);
        assert_eq!(
            host.call(&mut staying, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }

    #[test]
    fn stale_configure_is_silent_even_with_an_outstanding_frame() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Released { frame: 1 },
        );
        let empty = Damage {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        for damage in [DAMAGE, empty] {
            let reply = host.prepare(
                &client,
                ClientEvent::Submit {
                    frame: 2,
                    buffer: u64::MAX,
                    configure_serial: 99,
                    damage,
                },
                None,
            );
            assert!(reply.empty);
            host.compositor
                .delivered(&mut client, reply, &mut host.transport)
                .unwrap();
        }
        let zero_serial = ClientEvent::Submit {
            frame: 2,
            buffer: 1,
            configure_serial: 0,
            damage: empty,
        };
        assert_eq!(
            host.call(&mut client, zero_serial, None),
            CompositorEvent::Rejected(Rejection::Malformed)
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(11));
    }

    #[test]
    fn wait_keeps_the_same_serial_and_late_keep_open_cancels_it() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.request_close(1, 20);
        assert_eq!(client.id(), 0);
        assert!(client.deadline().is_some());
        let poll = ClientEvent::NextEvent;
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 1 }
        );
        client.request_close(2, 21);
        assert!(client.prompt() && !client.closed());
        client.wait_close();
        assert!(!client.prompt());
        client.expire(u64::MAX);
        assert!(!client.prompt());
        for serial in [2, 1] {
            let reply = host.prepare(
                &client,
                ClientEvent::CloseAnswer {
                    serial,
                    decision: CloseDecision::KeepOpen,
                },
                None,
            );
            assert!(reply.empty);
            host.compositor
                .delivered(&mut client, reply, &mut host.transport)
                .unwrap();
            assert_eq!(client.close.accepts(1), serial != 1);
        }
        client.request_close(3, 22);
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 3 }
        );
    }

    #[test]
    fn pending_stops_timer_second_close_prompts_and_only_confirmation_forces_teardown() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let mut other = ready(&mut host, 1);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        host.call(&mut other, REGISTER, Some(Buffer::Valid(12)));
        host.compositor.confirm_close(&mut client);
        assert!(!client.closed());
        client.request_close(1, 1);
        host.call(&mut client, ClientEvent::NextEvent, None);
        let pending = ClientEvent::CloseAnswer {
            serial: 1,
            decision: CloseDecision::Pending,
        };
        host.call(&mut client, pending, None);
        assert_eq!(client.deadline(), None);
        client.expire(u64::MAX);
        assert!(!client.prompt());
        client.request_close(2, 2);
        assert!(client.prompt() && !client.closed());
        host.call(&mut client, pending, None);
        assert!(client.prompt() && !client.closed());
        client.request_close(3, 3);
        host.compositor.confirm_close(&mut client);
        assert!(client.closed());
        assert!(host.compositor.buffers.get(0, 1).is_none());
        assert!(host.compositor.buffers.get(1, 1).is_some());
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::SurfaceClosed
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }

    #[test]
    fn timed_out_prompt_waits_for_user_or_a_delivered_app_close() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.request_close(1, 1);
        let poll = ClientEvent::NextEvent;
        let _undelivered = host.prepare(&client, poll, None);
        assert_eq!(
            host.call(&mut client, poll, None),
            CompositorEvent::CloseRequested { serial: 1 }
        );
        let deadline = client.deadline().unwrap();
        client.expire(deadline - 1);
        assert!(!client.prompt());
        client.expire(deadline);
        assert!(client.prompt() && !client.closed());
        client.wait_close();
        let close = ClientEvent::CloseAnswer {
            serial: 1,
            decision: CloseDecision::Close,
        };
        let lost = host.prepare(&client, close, None);
        assert_eq!(lost.message.event, CompositorEvent::SurfaceClosed);
        assert!(!client.closed());
        assert_eq!(
            host.call(&mut client, close, None),
            CompositorEvent::SurfaceClosed
        );
        assert!(client.closed());
    }

    #[test]
    fn active_prompt_survives_app_answers_and_rapid_keep_open_escalates() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        client.request_close(11, 0);
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(
            &mut client,
            ClientEvent::CloseAnswer {
                serial: 11,
                decision: CloseDecision::KeepOpen,
            },
            None,
        );
        client.request_close(12, 4_999_999_999);
        assert!(client.prompt());
        host.call(&mut client, ClientEvent::NextEvent, None);
        for decision in [CloseDecision::Pending, CloseDecision::KeepOpen] {
            host.call(
                &mut client,
                ClientEvent::CloseAnswer {
                    serial: 12,
                    decision,
                },
                None,
            );
            assert!(client.prompt());
            assert!(client.close.accepts(12));
        }
        client.wait_close();
        host.call(
            &mut client,
            ClientEvent::CloseAnswer {
                serial: 12,
                decision: CloseDecision::KeepOpen,
            },
            None,
        );
        client.request_close(13, 5_000_000_000);
        assert!(!client.prompt());
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::CloseRequested { serial: 13 }
        );
    }

    #[test]
    fn resize_retries_without_prompt_and_promotes_only_the_delivered_frame() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        host.call(&mut client, SUBMIT, None);
        for _ in 0..2 {
            host.call(&mut client, ClientEvent::NextEvent, None);
        }
        let smaller = Damage {
            width: 160,
            height: 64,
            ..DAMAGE
        };
        assert!(
            host.compositor
                .configure(&mut client, 5, smaller, WindowState::Normal)
        );
        let submit = |buffer, configure_serial| ClientEvent::Submit {
            frame: 2,
            buffer,
            configure_serial,
            damage: smaller,
        };
        assert!(host.prepare(&client, submit(1, 5), None).empty);
        let configuration = CompositorEvent::Configure {
            width: 160,
            height: 64,
            serial: 5,
            state: WindowState::Normal,
            scale: 100,
        };
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            configuration
        );
        let deadline = client.deadline().unwrap();
        client.expire(deadline);
        assert!(!client.prompt());
        assert_eq!(client.deadline(), None);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            configuration
        );
        assert_eq!(
            host.call(&mut client, submit(1, 5), None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        host.call(
            &mut client,
            ClientEvent::RegisterBuffer { buffer: 2 },
            Some(Buffer::Valid(20)),
        );
        let _undelivered = host.prepare(&client, submit(2, 5), None);
        assert_eq!(client.geometry().area, DAMAGE);
        assert_eq!(host.transport.0.get(), Some(11));
        assert_eq!(
            host.call(&mut client, submit(2, 5), None),
            CompositorEvent::Released { frame: 2 }
        );
        assert_eq!(client.geometry().area, smaller);
        assert_eq!(host.transport.0.get(), Some(20));
        assert!(host.prepare(&client, submit(2, 5), None).empty);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 2 }
        );
    }

    #[test]
    fn resize_ack_defers_without_reading_or_consuming_frame_during_close_prompt() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        host.call(&mut client, SUBMIT, None);
        let smaller = Damage {
            width: 160,
            height: 64,
            ..DAMAGE
        };
        assert!(
            host.compositor
                .configure(&mut client, 5, smaller, WindowState::Normal)
        );
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(
            &mut client,
            ClientEvent::RegisterBuffer { buffer: 2 },
            Some(Buffer::Valid(20)),
        );
        client.request_close(6, 1);
        client.request_close(7, 2);
        let deadline = client.deadline().unwrap();
        let submit = |buffer, configure_serial| ClientEvent::Submit {
            frame: 2,
            buffer,
            configure_serial,
            damage: smaller,
        };
        assert!(host.prepare(&client, submit(2, 4), None).empty);
        assert_eq!(
            host.call(&mut client, submit(1, 5), None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut client, submit(2, 5), None),
            CompositorEvent::Rejected(Rejection::ResizeDeferred)
        );
        assert!(client.prompt());
        assert_eq!(client.deadline(), Some(deadline));
        assert_eq!(client.geometry().area, DAMAGE);
        assert_eq!(host.transport.0.get(), Some(11));
        assert_eq!(host.transport.2, None);
        assert!(host.compositor.buffers.get(0, 2).is_some());

        client.wait_close();
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::CloseRequested { serial: 6 }
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 1 }
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::DrawNext
        );
        assert_eq!(
            host.call(&mut client, submit(2, 5), None),
            CompositorEvent::Released { frame: 2 }
        );
        assert_eq!(client.geometry().area, smaller);
        assert_eq!(host.transport.0.get(), Some(20));
    }

    #[test]
    fn obsolete_epochs_release_budget_without_evicting_active_or_other_client_buffers() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        let mut neighbor = ready(&mut host, 1);
        host.call(&mut client, REGISTER, Some(Buffer::Valid(11)));
        host.call(&mut neighbor, REGISTER, Some(Buffer::Valid(12)));
        let smaller = Damage {
            width: 160,
            height: 64,
            ..DAMAGE
        };
        let smallest = Damage {
            width: 144,
            height: 60,
            ..DAMAGE
        };
        let register = |buffer| ClientEvent::RegisterBuffer { buffer };

        assert!(
            host.compositor
                .configure(&mut client, 5, smaller, WindowState::Normal)
        );
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(&mut client, register(2), Some(Buffer::Valid(20)));
        assert_eq!(
            host.call(&mut client, register(3), Some(Buffer::Valid(30))),
            CompositorEvent::Rejected(Rejection::BufferBudget)
        );

        assert!(
            host.compositor
                .configure(&mut client, 6, smallest, WindowState::Normal)
        );
        assert!(host.compositor.buffers.get(0, 2).is_none());
        assert!(host.compositor.buffers.get(0, 1).is_some());
        assert!(host.compositor.buffers.get(1, 1).is_some());
        host.call(&mut client, ClientEvent::NextEvent, None);
        assert_eq!(
            host.call(&mut client, register(3), Some(Buffer::Valid(30))),
            CompositorEvent::BufferRegistered { buffer: 3 }
        );

        let submit = ClientEvent::Submit {
            frame: 3,
            buffer: 3,
            configure_serial: 6,
            damage: smallest,
        };
        let _undelivered = host.prepare(&client, submit, None);
        assert!(host.compositor.buffers.get(0, 1).is_some());
        assert_eq!(
            host.call(&mut client, submit, None),
            CompositorEvent::Released { frame: 3 }
        );
        assert!(host.compositor.buffers.get(0, 1).is_none());
        assert!(host.compositor.buffers.get(0, 3).is_some());
        assert!(host.compositor.buffers.get(1, 1).is_some());
        assert_eq!(
            host.call(&mut client, register(1), Some(Buffer::Valid(31))),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
    }

    #[test]
    fn state_only_ack_keeps_pixels_and_ignores_superseded_empty_ack() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 0);
        host.call(&mut client, REGISTER, Some(Buffer::Revoked));
        assert!(
            host.compositor
                .configure(&mut client, 5, DAMAGE, WindowState::Maximized)
        );
        host.call(&mut client, ClientEvent::NextEvent, None);
        assert!(
            host.compositor
                .configure(&mut client, 6, DAMAGE, WindowState::Tiled)
        );
        host.call(&mut client, ClientEvent::NextEvent, None);
        let ack = |configure_serial| ClientEvent::Submit {
            frame: 2,
            buffer: 1,
            configure_serial,
            damage: Damage {
                width: 0,
                height: 0,
                ..DAMAGE
            },
        };
        assert!(host.prepare(&client, ack(5), None).empty);
        assert_eq!(client.geometry().state, WindowState::Normal);
        assert_eq!(
            host.call(&mut client, ack(6), None),
            CompositorEvent::Released { frame: 2 }
        );
        assert_eq!(client.geometry().state, WindowState::Tiled);
        assert!(host.compositor.buffers.get(0, 1).is_some());
        assert_eq!(host.transport.0.get(), None);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }

    #[test]
    fn size_wish_is_recorded_after_delivery_and_state_requests_wait_for_extents() {
        let mut host = Harness::new();
        let mut client = Client::new(1, 0, 192, 80).unwrap();
        host.call(&mut client, ClientEvent::Connect, None);
        let wish = ClientEvent::RequestSize(SizeSpec::DEFAULT);
        let _lost = host.prepare(&client, wish, None);
        assert_eq!(client.size_spec, None);
        assert_eq!(
            host.call(&mut client, wish, None),
            CompositorEvent::SizeRequested
        );
        assert_eq!(client.size_spec, Some(SizeSpec::DEFAULT));
        for _ in 0..2 {
            host.call(&mut client, ClientEvent::NextEvent, None);
        }
        assert!(client.session.ready());
        assert_eq!(
            host.call(
                &mut client,
                ClientEvent::RequestState(WindowState::Normal),
                None
            ),
            CompositorEvent::StateRequested
        );
        assert_eq!(
            host.call(
                &mut client,
                ClientEvent::RequestState(WindowState::Fullscreen),
                None
            ),
            CompositorEvent::Rejected(Rejection::NotAllowed)
        );
    }

    #[test]
    fn full_screen_is_granted_only_right_after_user_input() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 1);
        assert!(!client.uses_escape());
        let ask = |host: &mut Harness, client: &Client, now| {
            host.compositor
                .prepare(
                    client,
                    Some(ClientMessage {
                        generation: 0,
                        event: ClientEvent::RequestState(WindowState::Fullscreen),
                    }),
                    None,
                    now,
                    &mut host.transport,
                )
                .unwrap()
                .message
                .event
        };
        assert_eq!(
            ask(&mut host, &client, 0),
            CompositorEvent::Rejected(Rejection::NotAllowed)
        );
        host.call(&mut client, ClientEvent::ReadKey, None);
        client.key(0x57, true);
        assert!(matches!(
            host.call(&mut client, ClientEvent::ReadKey, None),
            CompositorEvent::KeyInput { pressed: true, .. }
        ));
        // The key arrived at time 0: five seconds later it no longer counts.
        assert_eq!(ask(&mut host, &client, 1), CompositorEvent::StateRequested);
        assert_eq!(
            ask(&mut host, &client, USER_REQUEST_NS),
            CompositorEvent::Rejected(Rejection::NotAllowed)
        );
    }

    #[test]
    fn a_window_moves_and_minimizes_only_right_after_user_input() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 1);
        let actions = [WindowAction::Move, WindowAction::Minimize].map(ClientEvent::RequestAction);
        for action in actions {
            assert_eq!(
                host.call(&mut client, action, None),
                CompositorEvent::Rejected(Rejection::NotAllowed)
            );
        }
        host.call(&mut client, ClientEvent::ReadKey, None);
        client.key(0x1c, true);
        host.call(&mut client, ClientEvent::ReadKey, None);
        for action in actions {
            assert_eq!(
                host.call(&mut client, action, None),
                CompositorEvent::StateRequested
            );
        }
    }

    #[test]
    fn file_picks_need_the_manifest_grant_input_and_one_per_window() {
        use crate::picker::GRANT_FILES;
        use toren_gui_proto::PickRequest;
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        let open = ClientEvent::Pick(PickRequest::open_file(false, false));
        let recent = ClientEvent::Pick(PickRequest::recent_files());
        // A window the session started itself has no manifest: never.
        assert_eq!(
            host.call(&mut client, recent, None),
            CompositorEvent::Rejected(Rejection::NotAllowed)
        );
        client.set_app(AppIdentity {
            instance: 1,
            grants: GRANT_FILES,
            id: "notepad",
            label: "menu-app-notepad",
            place: "",
        });
        // A dialog only in answer to input; the input itself is fine.
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::Rejected(Rejection::NotAllowed)
        );
        host.call(&mut client, ClientEvent::ReadKey, None);
        client.key(0x1c, true);
        host.call(&mut client, ClientEvent::ReadKey, None);
        // No powerbox runs yet (ADR-0037 step 4).
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::Rejected(Rejection::Unavailable)
        );
        host.compositor.picker.set_powerbox(true, |_| {});
        // Nothing is recorded until the answer is delivered.
        let _lost = host.prepare(&client, open, None);
        assert!(host.compositor.picker.active(3).is_none());
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::PickStarted { serial: 1 }
        );
        let job = *host.compositor.picker.active(3).unwrap();
        assert_eq!((job.app, job.serial), (1, 1));
        assert_eq!(
            host.call(&mut client, recent, None),
            CompositorEvent::Rejected(Rejection::PickerBusy)
        );
        // Closing the window ends its pick.
        client.request_close(1, 1);
        client.request_close(2, 2);
        host.compositor.confirm_close(&mut client);
        assert!(host.compositor.picker.active(3).is_none());
    }

    #[test]
    fn one_press_shows_one_folder() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        client.set_app(AppIdentity::installed(5));
        let show = ClientEvent::Pick(PickRequest::show_folder());
        for _ in 0..2 {
            host.call(&mut client, ClientEvent::ReadKey, None);
            client.key(0x1c, true);
            host.call(&mut client, ClientEvent::ReadKey, None);
            let shown = host.call(&mut client, show, None);
            assert_eq!(shown, CompositorEvent::StateRequested);
            assert!(host.compositor.picker.wants_files());
            host.compositor.picker.files_started(Some(9));
            let again = host.call(&mut client, show, None);
            assert_eq!(again, CompositorEvent::Rejected(Rejection::NotAllowed));
        }
    }

    #[test]
    fn one_press_in_settings_opens_the_list_of_rights_once() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        client.set_app(crate::picker::SETTINGS_FOR_TESTS);
        host.compositor.set_powerbox(true);
        let show = ClientEvent::Pick(PickRequest::show_rights());
        host.call(&mut client, ClientEvent::ReadKey, None);
        client.key(0x1c, true);
        host.call(&mut client, ClientEvent::ReadKey, None);
        let shown = host.call(&mut client, show, None);
        assert_eq!(shown, CompositorEvent::StateRequested);
        assert!(host.compositor.picker.next_page().is_some());
        let again = host.call(&mut client, show, None);
        assert_eq!(again, CompositorEvent::Rejected(Rejection::NotAllowed));
        assert!(host.compositor.picker.next_page().is_none());
    }

    #[test]
    fn what_was_cut_is_for_the_other_windows_of_apps_with_the_home() {
        let mut host = Harness::new();
        let app = |grants| {
            Some(AppIdentity {
                instance: 1,
                grants,
                id: "files",
                label: "menu-app-files",
                place: "",
            })
        };
        let mut files = ready(&mut host, 0);
        let mut desktop = ready(&mut host, 1);
        let mut other = ready(&mut host, 2);
        (files.app, desktop.app, other.app) = (app(GRANT_HOME), app(GRANT_HOME), app(!GRANT_HOME));
        assert_eq!(host.compositor.clip_for(&desktop), None);
        let say = |host: &mut Harness, client: &mut Client, name| {
            let texts = toren_gui_proto::PickTexts {
                name,
                ..Default::default()
            };
            host.compositor.picker.stage_texts(&texts);
            let request = PickRequest::clip(!name.is_empty());
            host.call(client, ClientEvent::Pick(request), None)
        };
        let refused = CompositorEvent::Rejected(Rejection::NotAllowed);
        // Nobody has pressed anything.
        assert_eq!(say(&mut host, &mut files, "a.txt"), refused);
        files.input_at = Some(0);
        other.input_at = Some(0);
        assert_eq!(say(&mut host, &mut other, "a.txt"), refused);
        let done = CompositorEvent::StateRequested;
        assert_eq!(say(&mut host, &mut files, "a.txt"), done);
        assert_eq!(host.compositor.clip_for(&files), None);
        assert_eq!(host.compositor.clip_for(&other), None);
        let wanted = Clip {
            path: "a.txt",
            cut: true,
        };
        assert_eq!(host.compositor.clip_for(&desktop), Some(Some(wanted)));
        let given = host.compositor.give_clip(&mut desktop, Buffer::Valid(7));
        assert_eq!(given, Ok(()));
        assert_eq!(host.compositor.clip_for(&desktop), None);
        let event = host.call(&mut desktop, ClientEvent::NextEvent, None);
        let CompositorEvent::FileChosen { kind, .. } = event else {
            panic!("{event:?}");
        };
        assert_eq!(kind, ObjectKind::Clip);
        // It was pasted there: that is known here without a new press.
        desktop.input_at = None;
        assert_eq!(say(&mut host, &mut desktop, ""), done);
        assert_eq!(host.compositor.clip_for(&files), Some(None));
    }

    #[test]
    fn a_shortcut_comes_with_its_program_s_name_and_nothing_after_it() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 1);
        let give = |host: &mut Harness, name| {
            let handle = Buffer::Valid(7);
            host.compositor.give_shortcut(client.id(), name, handle)
        };
        assert_eq!(give(&mut host, "a/b"), Err(Failure::Malformed));
        assert_eq!(give(&mut host, "Mines"), Ok(()));
        let id = client.id();
        assert_eq!(host.compositor.chosen(id).unwrap().0, "Mines");
        let event = host.call(&mut client, ClientEvent::NextEvent, None);
        let CompositorEvent::FileChosen { serial, kind } = event else {
            panic!("{event:?}");
        };
        assert!(serial != 0 && kind == ObjectKind::Shortcut);
        assert!(!host.compositor.has_pick_result(id));
    }

    #[test]
    fn a_press_counts_longer_for_a_dialog_than_for_the_window() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 1);
        assert!(!client.answers_input(0, USER_REQUEST_NS));
        client.input_at = Some(7);
        let late = 7 + USER_REQUEST_NS;
        assert!(client.answers_input(late - 1, USER_REQUEST_NS));
        assert!(!client.answers_input(late, USER_REQUEST_NS));
        assert!(!client.answers_input(late - 1, USER_ACTION_NS));
    }

    #[test]
    fn a_program_from_a_file_goes_to_the_desktop_and_not_to_the_app_that_asked() {
        use crate::picker::GRANT_HOME;
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        client.set_app(AppIdentity {
            instance: 1,
            grants: GRANT_HOME,
            id: "files",
            label: "menu-app-files",
            place: "",
        });
        host.compositor.set_powerbox(true);
        let path = toren_gui_proto::PickTexts {
            name: "Downloads/tool",
            ..Default::default()
        };
        let start = PickRequest::start_file();
        let ask = |host: &mut Harness, client: &mut Client| {
            host.compositor.picker.stage_texts(&path);
            host.call(client, ClientEvent::ReadKey, None);
            client.key(0x1c, true);
            host.call(client, ClientEvent::ReadKey, None);
            host.call(client, ClientEvent::Pick(start), None)
        };
        let no = CompositorEvent::Rejected(Rejection::Unavailable);
        assert_eq!(ask(&mut host, &mut client), no);
        host.compositor.picker.set_can_start(true);
        let asked = CompositorEvent::StateRequested;
        for (serial, folder, reason) in [
            (1, false, PickEnd::Done),
            (2, false, PickEnd::Cancelled),
            (3, false, PickEnd::Unavailable),
            (4, true, PickEnd::Unavailable),
        ] {
            assert_eq!(ask(&mut host, &mut client), asked);
            // One question at a time.
            let busy = CompositorEvent::Rejected(Rejection::PickerBusy);
            assert_eq!(ask(&mut host, &mut client), busy);
            assert!(host.compositor.picker.next_undispatched(false).is_none());
            host.compositor.picker.next_undispatched(true).unwrap();
            let kind = match folder {
                true => ObjectKind::Folder,
                false => ObjectKind::File,
            };
            if reason == PickEnd::Done || folder {
                let chosen = host
                    .compositor
                    .pick_chosen(serial, kind, "tool", Buffer::Valid(7));
                assert_eq!(chosen.is_ok(), !folder);
            }
            assert_eq!(host.compositor.pick_ended(serial, reason), Ok(()));
            let program = host.compositor.take_program();
            assert_eq!(program.is_some(), reason != PickEnd::Cancelled);
            if let Some(program) = program {
                assert_eq!(program.name.as_str(), "tool");
                assert_eq!(program.file.is_some(), reason == PickEnd::Done);
                assert_eq!(program.kind, ProgramKind::Linux);
            }
            // The app hears nothing of it.
            assert!(!host.compositor.has_pick_result(3));
            if reason == PickEnd::Done {
                // Not while the last one is being read.
                assert_eq!(ask(&mut host, &mut client), no);
                host.compositor.picker.set_can_start(true);
            }
        }
    }

    #[test]
    fn pick_results_reach_their_window_in_order_with_the_capability() {
        use crate::picker::GRANT_FILES;
        use toren_gui_proto::{ObjectKind, PickEnd, PickRequest};
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        let mut other = ready(&mut host, 4);
        for (c, instance) in [(&mut client, 1), (&mut other, 2)] {
            c.set_app(AppIdentity {
                instance,
                grants: GRANT_FILES,
                id: "notepad",
                label: "menu-app-notepad",
                place: "",
            });
            host.call(c, ClientEvent::ReadKey, None);
            c.key(0x1c, true);
            host.call(c, ClientEvent::ReadKey, None);
        }
        host.compositor.set_powerbox(true);
        let open = ClientEvent::Pick(PickRequest::open_file(false, false));
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::PickStarted { serial: 1 }
        );
        // Not dispatched yet: nothing may be chosen for it.
        assert_eq!(
            host.compositor
                .pick_chosen(1, ObjectKind::File, "a.txt", Buffer::Valid(7)),
            Err(Failure::Busy)
        );
        let job = host.compositor.picker().next_undispatched(true).unwrap();
        assert_eq!(job.serial, 1);
        assert_eq!(
            host.compositor
                .pick_chosen(9, ObjectKind::File, "a.txt", Buffer::Valid(7)),
            Err(Failure::Unknown)
        );
        assert_eq!(
            host.compositor
                .pick_chosen(1, ObjectKind::File, "a.txt", Buffer::Valid(7)),
            Ok(())
        );
        assert_eq!(
            host.compositor
                .pick_chosen(1, ObjectKind::File, "b.txt", Buffer::Valid(8)),
            Err(Failure::Busy)
        );
        assert_eq!(host.compositor.pick_ended(1, PickEnd::Done), Ok(()));
        assert_eq!(
            host.compositor.pick_ended(1, PickEnd::Done),
            Err(Failure::Unknown)
        );
        // The other window sees none of it.
        assert!(!host.compositor.has_pick_result(4));
        assert_eq!(
            host.call(&mut other, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
        // While results wait, the window cannot start another pick.
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::Rejected(Rejection::PickerBusy)
        );
        assert_eq!(
            host.compositor
                .chosen(3)
                .map(|(n, b)| (n, matches!(b, Buffer::Valid(7)))),
            Some(("a.txt", true))
        );
        // A reply that is never delivered keeps the result.
        let _lost = host.prepare(&client, ClientEvent::NextEvent, None);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::FileChosen {
                serial: 1,
                kind: ObjectKind::File
            }
        );
        assert!(
            host.compositor
                .take_delivered_handle()
                .is_some_and(|b| matches!(b, Buffer::Valid(7)))
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::PickEnded {
                serial: 1,
                reason: PickEnd::Done
            }
        );
        assert!(host.compositor.take_delivered_handle().is_none());
        assert!(!host.compositor.has_pick_result(3));
        assert_eq!(
            host.call(&mut client, open, None),
            CompositorEvent::PickStarted { serial: 2 }
        );
        // The powerbox goes away: every open pick ends Unavailable, and an
        // app that exits is reported for its grants.
        host.compositor.set_powerbox(false);
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::PickEnded {
                serial: 2,
                reason: PickEnd::Unavailable
            }
        );
        host.compositor.disconnect(other);
        assert_eq!(host.compositor.picker().take_gone(), Some(2));
    }

    #[test]
    fn a_closing_window_drops_its_results_and_reports_its_app() {
        use crate::picker::GRANT_FILES;
        use toren_gui_proto::{ObjectKind, PickRequest};
        let mut host = Harness::new();
        let mut client = ready(&mut host, 3);
        client.set_app(AppIdentity {
            instance: 5,
            grants: GRANT_FILES,
            id: "notepad",
            label: "menu-app-notepad",
            place: "",
        });
        host.call(&mut client, ClientEvent::ReadKey, None);
        client.key(0x1c, true);
        host.call(&mut client, ClientEvent::ReadKey, None);
        host.compositor.set_powerbox(true);
        let save = ClientEvent::Pick(PickRequest::save_file());
        assert_eq!(
            host.call(&mut client, save, None),
            CompositorEvent::PickStarted { serial: 1 }
        );
        let job = host.compositor.picker().next_undispatched(true).unwrap();
        host.compositor.picker().set_dialog(job.serial, 6);
        host.compositor
            .pick_chosen(1, ObjectKind::File, "a.txt", Buffer::Valid(7))
            .unwrap();
        host.compositor.disconnect(client);
        assert!(!host.compositor.has_pick_result(3));
        assert_eq!(host.compositor.picker().take_gone(), Some(5));
        assert_eq!(
            host.compositor.picker().take_closing().map(|c| c.dialog),
            Some(6)
        );
    }

    /// An installed app can save a file after its last window has closed.
    #[test]
    fn an_installed_app_keeps_its_files_without_a_window() {
        let mut host = Harness::new();
        for (id, app, gone) in [
            (3, AppIdentity::installed(9), None),
            (
                4,
                AppIdentity {
                    instance: 5,
                    id: "notepad",
                    ..AppIdentity::installed(0)
                },
                Some(5),
            ),
        ] {
            let mut client = ready(&mut host, id);
            client.set_app(app);
            client.request_close(1, 1);
            client.request_close(2, 2);
            host.compositor.confirm_close(&mut client);
            assert_eq!(host.compositor.picker().take_gone(), gone);
        }
    }

    #[test]
    fn title_is_sanitized_scoped_and_applied_only_after_delivery() {
        let mut host = Harness::new();
        let mut client = ready(&mut host, 1);
        let title = Title::new("a\u{202e}\u{200b}b\u{2029}\u{feff}👩\u{200d}💻\0").unwrap();
        let event = ClientEvent::SetTitle(title);
        let _lost = host.prepare(&client, event, None);
        assert!(host.transport.3.is_none());
        assert_eq!(
            host.call(&mut client, event, None),
            CompositorEvent::TitleSet
        );
        let (id, applied) = host.transport.3.unwrap();
        assert_eq!(id, 1);
        assert_eq!(applied.as_str(), "ab👩\u{200d}💻");
        client.request_close(1, 1);
        client.request_close(2, 2);
        host.compositor.confirm_close(&mut client);
        assert_eq!(
            host.call(&mut client, event, None),
            CompositorEvent::Rejected(Rejection::Session)
        );
        assert_eq!(host.transport.3, Some((id, applied)));
    }

    #[test]
    fn output_enumeration_checks_session_and_preserves_startup() {
        let mut host = Harness::new();
        let mut client = Client::new(0, 0, 192, 80).unwrap();
        assert_eq!(
            host.call(&mut client, ClientEvent::GetOutput { index: 0 }, None),
            CompositorEvent::Rejected(Rejection::Session),
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::Connect, None),
            CompositorEvent::Connected
        );
        assert!(matches!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Configure { .. },
        ));
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::DrawNext
        );
        for index in 0..=2 {
            let expected = host.transport.1.get(index as usize).copied();
            assert_eq!(
                host.call(&mut client, ClientEvent::GetOutput { index }, None),
                CompositorEvent::Output {
                    index,
                    output: expected
                },
            );
        }
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent),
        );
    }

    #[test]
    fn interleaved_clients_keep_buffers_lifecycle_and_disconnect_independent() {
        let mut host = Harness::new();
        let mut first = Client::new(0, 0, 192, 80).unwrap();
        let mut second = Client::new(1, 0, 192, 80).unwrap();
        for client in [&mut first, &mut second] {
            assert_eq!(
                host.call(client, ClientEvent::Connect, None),
                CompositorEvent::Connected
            );
        }
        for client in [&mut second, &mut first] {
            assert_eq!(
                host.call(client, ClientEvent::NextEvent, None),
                CompositorEvent::Configure {
                    width: 192,
                    height: 80,
                    serial: 0,
                    state: toren_gui_proto::WindowState::Normal,
                    scale: 100,
                }
            );
            assert_eq!(
                host.call(client, ClientEvent::NextEvent, None),
                CompositorEvent::DrawNext
            );
        }

        {
            let lost_reply = host.prepare(&first, REGISTER, Some(Buffer::Valid(10)));
            assert_eq!(
                lost_reply.message.event,
                CompositorEvent::BufferRegistered { buffer: 1 }
            );
        }
        let wrong_endpoint = host.prepare(&first, REGISTER, Some(Buffer::Valid(10)));
        assert_eq!(
            host.compositor
                .delivered(&mut second, wrong_endpoint, &mut host.transport),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            host.call(&mut first, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut first, REGISTER, Some(Buffer::Valid(11))),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut second, REGISTER, Some(Buffer::Valid(22))),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );

        assert_eq!(
            host.call(&mut first, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(11));
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(22));

        host.compositor.disconnect(first);
        assert!(host.compositor.buffers.get(0, 1).is_none());
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::Discarded { frame: 1 }
        );
        assert_eq!(
            host.call(&mut second, ClientEvent::NextEvent, None),
            CompositorEvent::DrawNext
        );
        assert_eq!(
            host.call(&mut second, SUBMIT, None),
            CompositorEvent::Released { frame: 1 }
        );
        assert_eq!(host.transport.0.get(), Some(22));
    }

    #[test]
    fn failed_copies_do_not_consume_a_draw_or_release_a_frame() {
        let mut host = Harness::new();
        let mut client = Client::new(0, 0, 192, 80).unwrap();
        host.call(&mut client, ClientEvent::Connect, None);
        host.call(&mut client, ClientEvent::NextEvent, None);
        host.call(&mut client, ClientEvent::NextEvent, None);

        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Invalid)),
            CompositorEvent::Rejected(Rejection::Malformed)
        );
        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Revoked)),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::UnknownBuffer)
        );
        assert_eq!(
            host.call(&mut client, REGISTER, Some(Buffer::Unavailable)),
            CompositorEvent::BufferRegistered { buffer: 1 }
        );
        assert_eq!(
            host.call(&mut client, SUBMIT, None),
            CompositorEvent::Rejected(Rejection::PixelTransportUnavailable)
        );
        assert_eq!(
            host.call(&mut client, ClientEvent::NextEvent, None),
            CompositorEvent::Rejected(Rejection::NoEvent)
        );
    }
}
