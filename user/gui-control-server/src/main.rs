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
#[cfg_attr(test, allow(dead_code))]
mod enlarge;

#[cfg(any(target_os = "none", test))]
mod app_chip;
#[cfg(any(target_os = "none", test))]
mod desktop;
#[cfg(target_os = "none")]
mod desktop_settings;
#[cfg(any(test, all(target_os = "none", feature = "bundled-wallpaper")))]
mod glass;
#[cfg(target_os = "none")]
mod heap;
#[cfg(any(target_os = "none", test))]
mod slots;
#[cfg(target_os = "none")]
mod theme;
#[cfg(any(target_os = "none", test))]
mod trusted_colors;
#[cfg(target_os = "none")]
mod trusted_paint;
#[cfg(any(target_os = "none", test))]
#[cfg_attr(test, allow(dead_code))]
mod vector;
#[cfg(any(target_os = "none", test))]
mod veil;
#[cfg(any(test, all(target_os = "none", feature = "bundled-wallpaper")))]
mod wallpaper;
#[cfg(all(target_os = "none", feature = "bundled-wallpaper"))]
mod wallpaper_cache;

#[cfg(any(target_os = "none", test))]
mod autohide;
#[cfg(any(target_os = "none", test))]
mod components;
#[cfg(any(target_os = "none", test))]
mod desk;
#[cfg(any(target_os = "none", test))]
mod dock;
#[cfg(target_os = "none")]
mod drivers_worker;
#[cfg(any(target_os = "none", test))]
mod placement;
#[cfg(any(target_os = "none", test))]
mod tray;
#[cfg(any(target_os = "none", test))]
mod trial_view;

#[cfg(any(target_os = "none", test))]
mod rect;
#[cfg(any(target_os = "none", test))]
mod window_style;

#[cfg(any(target_os = "none", test))]
mod scale;

#[cfg(any(target_os = "none", test))]
mod launcher;

#[cfg(any(target_os = "none", test))]
mod launch_focus;

#[cfg(target_os = "none")]
mod shortcut;
#[cfg(any(target_os = "none", test))]
mod start_note;

#[cfg(any(target_os = "none", test))]
mod fullscreen_note;

#[cfg(any(target_os = "none", test))]
mod menu_tree;

#[cfg(any(target_os = "none", test))]
mod apps;

#[cfg(any(target_os = "none", test))]
mod app_end;

#[cfg(any(target_os = "none", test))]
mod i18n;

#[cfg(any(target_os = "none", test))]
mod usage;

#[cfg(any(target_os = "none", test))]
mod window_switch;

#[cfg(any(target_os = "none", test))]
mod plan_view;
#[cfg(any(target_os = "none", test))]
mod popup;
#[cfg(any(target_os = "none", test))]
mod power_view;
#[cfg(any(target_os = "none", test))]
mod programs;
#[cfg(any(target_os = "none", test))]
mod protect_view;
#[cfg(any(target_os = "none", test))]
mod rounded;
#[cfg(any(target_os = "none", test))]
mod secure_places;
#[cfg(any(target_os = "none", test))]
mod unlock_view;
#[cfg(target_os = "none")]
mod unlock_worker;
#[cfg(any(target_os = "none", test))]
#[cfg_attr(test, allow(dead_code))]
mod update_note;
#[cfg(target_os = "none")]
mod volume_paint;
#[cfg(any(target_os = "none", test))]
#[cfg_attr(test, allow(dead_code))]
mod volume_view;
#[cfg(target_os = "none")]
mod volume_worker;
#[cfg(target_os = "none")]
mod wifi_paint;
#[cfg(any(target_os = "none", test))]
mod wifi_view;
#[cfg(target_os = "none")]
mod wifi_worker;

#[cfg(any(target_os = "none", test))]
mod pointer;

#[cfg(any(target_os = "none", test))]
mod cursor;

#[cfg(any(target_os = "none", test))]
mod dialog_guard;

#[cfg(any(target_os = "none", test))]
mod installed;
#[cfg(target_os = "none")]
mod installed_worker;
#[cfg(any(all(target_os = "none", feature = "test-latency"), test))]
mod latency;
#[cfg(target_os = "none")]
mod launch_worker;
#[cfg(any(target_os = "none", test))]
mod own_rights;
#[cfg(target_os = "none")]
mod window_store;

#[cfg(any(target_os = "none", test))]
mod buffers;

#[cfg(any(target_os = "none", test))]
mod close;
#[cfg(any(target_os = "none", test))]
mod compositor;
#[cfg(any(target_os = "none", test))]
mod picker;
#[cfg(any(target_os = "none", test))]
mod picture;
#[cfg(any(target_os = "none", test))]
mod resize;

#[cfg(any(target_os = "none", test))]
mod connections;

#[cfg(any(target_os = "none", test))]
mod input;

#[cfg(any(target_os = "none", test))]
mod sak;

#[cfg(any(target_os = "none", test))]
mod linux;
#[cfg(any(target_os = "none", test))]
mod title;

/// More windows than this cannot be, however much memory there is: each takes up to eight of the 65,535 capabilities that
/// one program's handles can name, and the rest of the desktop needs some (ADR-0074). The computer's memory and the number of
/// programs end it long before.
#[cfg(target_os = "none")]
const MOST_WINDOWS: usize = (libtoren::CAPABILITY_SLOTS_TRUSTED - 512) / 8;

#[cfg(target_os = "none")]
mod target {
    use super::compositor::{Client, Compositor, CopyResult, PixelTransport, ProgramKind, Wish};
    use super::connections::{
        APP_ENDED, ConnectionStatus, DRIVERS_READY, INPUT_READY, INSTALLED_READY, LAUNCH_READY,
        POWERBOX_READY, RESERVED, SessionError, THEME_READY, UNLOCK_READY, VOLUME_READY,
        WIFI_READY, WINDOWS_READY, endpoint_bit, finish_disconnect, finish_reply, receive_error,
        serve_connections,
    };
    use super::cursor::Shape;
    use super::desktop::Click;
    use super::display::Display;
    use super::dock::Entry;
    use super::input::{Keyboard, Update, drain_batch};
    use super::installed::AppId;
    use super::installed_worker::{Done as InstalledDone, Worker as InstalledWorker};
    use super::launch_focus::{CommandWindows, LaunchFocus};
    use super::launch_worker::Worker;
    use super::launcher::{Menu, MenuAction};
    use super::picker::{Page, PageApp, Step, Wanted};
    use super::pixels::{BYTES, DAMAGE, Pixels, ROW};
    use super::placement::{
        Action, FIRST_ROOM, Frame, HEIGHT, Mark, Placement, Point, Refit, Side, TITLE, WIDTH,
    };
    use super::plan_view;
    use super::pointer::{At, Deliveries};
    use super::popup::{About, Answer as PopupAnswer, Popup, Row as PopupRow};
    use super::power_view::{Controls, TrustedAction, buttons};
    use super::programs::Program;
    use super::protect_view;
    use super::rect::Rect;
    use super::sak::KeyEvent;
    use super::secure_places::{self as places, Places, Question};
    use super::slots::{NoRoom, Slots};
    use super::theme::palette;
    use super::tray::Item as TrayItem;
    use super::trial_view::Answer;
    use super::trusted_colors::{TRUSTED, decoration, slot_fill};
    use super::unlock_view::{Needs, Phase, Prompt, Shown};
    use super::unlock_worker::{Answer as UnlockAnswer, Worker as UnlockWorker};
    use super::vector;
    use super::volume_view::Panel as VolumePanel;
    use super::volume_worker::Worker as VolumeWorker;
    use super::wifi_view::Panel as WifiPanel;
    use super::wifi_worker::Worker as WifiWorker;
    use super::window_store::WindowStore;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use libtoren::{
        Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, ReplyToken,
        clock_get, debug_write, input_bind, input_read, rights, startup::Startup,
    };
    use toren_gui_proto::installed::{
        self, Ending, Engine, Kind, Name, Outcome as InstalledOutcome, WINDOWS as WINDOWS_ID, WINE,
        own_id,
    };
    use toren_gui_proto::{
        ClientEvent, ClientMessage, CompositorEvent, Damage, Output, PickKind, PointerButton,
        PointerShape, Rejection, SizeSpec, Title, WindowAction, WindowState,
    };
    use toren_keymap::Layout;
    use toren_settings::AutoHide as AutoHideMode;
    use toren_settings::Changes;
    use toren_settings::Component::{
        AppsButton as AppsId, Clock as ClockId, Dock as DockId, Tray as TrayId,
    };

    /// The first stack has 16 KiB, of which the loop in `serve` takes most before it calls anything. A crash here takes
    /// the whole desktop with it, so there is room to spare, and an unmapped page below.
    const STACK: u64 = 0x2305_1000;
    const STACK_BYTES: u64 = 64 * 1024;

    libtoren::entry_on_stack!(map_stack, enter);

    extern "C" fn map_stack() -> u64 {
        let stack = libtoren::window(STACK);
        // SAFETY: a place in the window that nothing else uses.
        if unsafe { libtoren::mem_map(stack, STACK_BYTES, 1) }.is_err() {
            libtoren::exit(1);
        }
        stack + STACK_BYTES
    }

    extern "C" fn enter(block: *const u8) -> ! {
        // SAFETY: the entry kept the kernel's pointer to the startup block.
        unsafe { libtoren::enter(block, run) }
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
        libtoren::panic_exit(info)
    }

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
        // SAFETY: sole compositor entry owns the IPC connection slots.
        let connections = &raw mut CONNECTIONS;
        let connections = unsafe { &mut *connections };
        connections.make_room(FIRST_ROOM).map_err(Error::from)?;
        let input = connect_clients(&start, connections)?;
        let power = start.capability("power");
        // `--managed`, and the keyboard layout of the boot (as an app gets it).
        let mut words = start.args().split(' ');
        let is_managed = words.next() == Some("--managed");
        let layout = words.next().and_then(Layout::from_name).unwrap_or_default();
        let setup = words.next() == Some("setup");
        let launcher = if is_managed && connections.iter().all(Option::is_none) {
            start.capability("session-launcher").map(Endpoint)
        } else {
            None
        };
        if launcher.is_none() && connections.iter().all(Option::is_none) {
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
        #[cfg(feature = "test-settings-desktop")]
        if launcher.is_some() {
            verify_desktop_settings_grants(&start)?;
        }
        let mut managed = if is_managed {
            let display = display.as_ref().ok_or(Error::InvalidArgument)?;
            Some(manage(&start, connections, display, launcher, power)?)
        } else {
            None
        };
        if !setup
            && launcher.is_some()
            && let Some(managed) = &mut managed
        {
            managed.desk = super::desk::Desk::new(super::apps::files().is_some());
        }
        if setup && let Some(managed) = &mut managed {
            managed.first = super::apps::setup();
            if let Some(menu) = &mut managed.menu {
                menu.set_setup();
            }
        }
        let managed_desktop = managed.is_some();
        let mut pixels = NativePixels {
            displays: display.as_slice(),
            snapshot,
            windows,
            visible: Slots::new(),
            managed,
            store: managed_desktop.then(WindowStore::new),
            drawn: Slots::new(),
            launcher: launcher.is_some(),
            #[cfg(feature = "test-latency")]
            meter: super::latency::Meter::new(),
        };
        // Only the managed desktop follows the theme; the legacy test
        // compositors keep Toren Night.
        let settings = pixels
            .managed
            .is_some()
            .then(|| start.capability("settings"))
            .flatten();
        // The file dialog service's link (ADR-0037): the managed desktop only.
        let powerbox = pixels
            .managed
            .is_some()
            .then(|| start.capability("powerbox"))
            .flatten()
            .map(OwnedHandle::from_received);
        let windows = pixels
            .managed
            .is_some()
            .then(|| start.capability("windows"))
            .flatten()
            .map(OwnedHandle::from_received);
        // Where the password for changing system files goes (ADR-0064).
        let files = pixels
            .managed
            .is_some()
            .then(|| start.capability("tfs-unlock"))
            .flatten()
            // What the same password allows besides (ADR-0028).
            .map(|files| {
                // And what the disk manager wants to change (ADR-0078).
                let others = ["settings-desktop", "disk-plan"];
                (files, others.map(|name| start.capability(name)))
            });
        let installed = pixels
            .managed
            .is_some()
            .then(|| start.capability("installed-apps"))
            .flatten();
        // Where the user's choice of a Wi-Fi network goes (docs/DRIVER_VM.md).
        let wifi = pixels
            .managed
            .is_some()
            .then(|| start.capability("wifi"))
            .flatten();
        // The volume (docs/SOUND.md).
        let sound = pixels
            .managed
            .is_some()
            .then(|| start.capability("sound"))
            .flatten();
        // What there is to say about updates (ADR-0058 section 8).
        let updates = pixels
            .managed
            .is_some()
            .then(|| start.capability("updates"))
            .flatten();
        // What to tell the user about drivers that are fetched (docs/DRIVER_VM.md).
        let drivers = pixels
            .managed
            .is_some()
            .then(|| start.capability("drivers"))
            .flatten();
        serve(
            connections,
            input,
            (launcher, installed),
            (power, files, layout),
            [settings, wifi, sound, updates, drivers],
            [powerbox, windows],
            &mut pixels,
        )
    }

    /// Fill the slots of the clients named at startup. Returns the input,
    /// which the demo with one client has none of.
    #[inline(never)] // As `manage`.
    fn connect_clients(
        start: &Startup<'_>,
        connections: &mut [Option<Connection>],
    ) -> Result<Option<Handle>, SessionError> {
        if let Some(handle) = start.capability("gui-control") {
            connections[0] = Some(Connection::new(OwnedHandle::from_received(handle), 0)?);
            Ok(None)
        } else {
            for (index, name) in [
                "client1", "client2", "client3", "client4", "client5", "client6", "client7",
                "client8",
            ]
            .iter()
            .enumerate()
            {
                if let Some(handle) = start.capability(name) {
                    connections[index] = Some(Connection::new(
                        OwnedHandle::from_received(handle),
                        index as u64,
                    )?);
                }
            }
            let input = start.capability("input").ok_or(SessionError::Input)?;
            Ok(Some(input))
        }
    }

    /// Set up the managed desktop. Not inlined: building its state takes
    /// kilobytes of the four-page user stack, which the event loop needs
    /// back.
    #[inline(never)]
    fn manage(
        start: &Startup<'_>,
        connections: &mut [Option<Connection>],
        display: &Display,
        launcher: Option<Endpoint>,
        power: Option<Handle>,
    ) -> Result<&'static mut Managed, SessionError> {
        // The resolution and the scale come first: every layout below is logical.
        super::theme::load_initial_screen(start.capability("settings"));
        display.prepare_composition()?;
        display.set_resolution(super::theme::resolution());
        let percent = super::theme::scale(display);
        super::theme::report_scale(percent, display);
        super::scale::set(percent);
        // The slots connected above get buffers at this scale.
        for connection in connections.iter_mut().flatten() {
            connection
                .client
                .rescale(super::scale::buffer(WIDTH), super::scale::buffer(HEIGHT));
        }
        let output = display.output();
        let count = if launcher.is_some() {
            2 // Slot zero and the app button each occupy one panel entry.
        } else {
            connections.iter().rposition(Option::is_some).unwrap_or(0) + 1
        };
        let mut layout =
            Placement::with_extent(output.width, output.height, count, Point(WIDTH, HEIGHT))
                .ok_or(Error::InvalidArgument)?;
        if launcher.is_some() {
            layout.launcher_default();
        }
        let mut desktop = super::desktop::Desktop::new(
            display,
            start.capability("wallpaper-pixels"),
            launcher.is_some(),
        )?;
        desktop.load_settings(start.capability("settings-desktop"));
        desktop.load_usage(start.capability("system-info"));
        let autohide = desktop.autohide() == AutoHideMode::Maximized;
        layout.set_autohide(autohide);
        // SAFETY: The sole entry invocation owns the desktop state. It
        // lives off the four-page user stack, like the compositor.
        let slot = &raw mut MANAGED;
        let slot = unsafe { &mut *slot };
        Ok(slot.insert(Managed {
            layout,
            drawn_pointer: None,
            desktop,
            titles: Slots::new(),
            shapes: Slots::new(),
            pending_titles: Slots::new(),
            title_after: Slots::new(),
            menu: launcher.map(|_| {
                let mut menu = Menu::new(power.is_some());
                menu.autohide = autohide;
                menu
            }),
            launch_focus: LaunchFocus::default(),
            start_note: Default::default(),
            told_coming: false,
            started: super::installed::Started::EMPTY,
            without_proton: None,
            start_ticket: 0,
            start_opens: false,
            document: None,
            started_from: Slots::new(),
            command_windows: CommandWindows::default(),
            commands: 0,
            launch: None,
            launch_app: 0,
            launch_place: "",
            launch_opens: false,
            launch_shows: false,
            desk: super::desk::Desk::new(false),
            queued: None,
            first: None,
            app_instances: 0,
            watch: super::app_end::Watch::default(),
            notice: None,
            trial: None,
            pointer: super::pointer::Route::default(),
            guard: super::dialog_guard::DialogGuard::default(),
            wishes: Slots::new(),
            fullscreen_note: Default::default(),
            swallowed: 0,
            uses_escape: Slots::new(),
            refit: Slots::new(),
            autohide_deadline: None,
            trusted: Slots::new(),
            veiled: false,
            linux: Slots::new(),
            unshown: None,
            wifi: WifiPanel::new(start.capability("wifi").is_some()),
            wifi_drawn: None,
            popup: Popup::default(),
            popup_drawn: None,
            volume: VolumePanel::new(),
            volume_drawn: None,
        }))
    }

    #[inline(never)] // As `manage`.
    fn run_desktop(start: Startup<'_>) -> Result<(), SessionError> {
        let input = start.capability("input").ok_or(SessionError::Input)?;
        let screen = start.capability("display").ok_or(Error::InvalidArgument)?;
        let display = Display::map(screen, 0)?;
        let notification = Notification::create()?;
        let ready = Notification(notification.handle());
        require_input(input, input_bind(input, Some((ready, INPUT_READY))))?;

        let mut desktop =
            super::desktop::Desktop::new(&display, start.capability("wallpaper-pixels"), false)?;
        desktop.refresh_glass();
        desktop.paint_widgets(&display)?;
        let scratch = &raw mut SNAPSHOT;
        // SAFETY: This entry owns the staging buffer for the lifetime of the desktop.
        let scratch = unsafe { &mut *scratch };
        let trusted = Cell::new(false);
        let mut trusted_power = TrustedPower::new(start.capability("power"), false);
        let mut keyboard = Keyboard::default();
        let _ = debug_write("gui-desktop: ready\n");
        loop {
            let deadline = if trusted.get() {
                Deadline::Never
            } else {
                let (deadline, changed) = desktop.refresh_clock(clock_get()?);
                if changed {
                    desktop.paint_clock(&display, scratch)?;
                }
                Deadline::At(deadline)
            };
            match ready.wait(deadline) {
                Ok(bits) if bits & INPUT_READY != 0 => {
                    let more = drain_input(
                        input,
                        &mut keyboard,
                        core::slice::from_ref(&display),
                        &trusted,
                        &mut trusted_power,
                        |_, _| Ok(()),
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

    /// The windows' clients, by slot.
    type Connections = Slots<Option<Connection>>;

    /// A call that is answered when there is an event.
    struct WaitingCall {
        token: ReplyToken,
        _place: WaitingPlace,
    }

    /// The kernel lets a process hold 16 calls unanswered, and takes no new one from anybody beyond that. So only a few
    /// may wait. The toolkits' programs sleep on a notification of their own instead (`SelectWake`).
    struct WaitingPlace;

    static WAITING: AtomicUsize = AtomicUsize::new(0);

    impl WaitingPlace {
        const MOST: usize = 8;

        fn take() -> Option<Self> {
            let more = |count| (count < Self::MOST).then_some(count + 1);
            let taken = WAITING.try_update(Ordering::Relaxed, Ordering::Relaxed, more);
            taken.ok().map(|_| Self)
        }
    }

    impl Drop for WaitingPlace {
        fn drop(&mut self) {
            WAITING.fetch_sub(1, Ordering::Relaxed);
        }
    }

    struct Connection {
        _handle: OwnedHandle,
        endpoint: Endpoint,
        client: Client,
        waiting: Option<WaitingCall>,
        /// A powerbox dialog window: the serial of the pick it shows.
        dialog: Option<u64>,
    }

    impl Connection {
        fn new(handle: OwnedHandle, id: u64) -> Result<Self, Error> {
            // Connected before the scale is known: the legacy slots are
            // fixed physical windows.
            let client = Client::new(id, 0, WIDTH, HEIGHT).ok_or(Error::InvalidArgument)?;
            Ok(Self {
                endpoint: Endpoint(handle.handle()),
                _handle: handle,
                client,
                waiting: None,
                dialog: None,
            })
        }

        fn with_extent(
            handle: OwnedHandle,
            id: u64,
            Point(width, height): Point,
        ) -> Result<Self, Error> {
            // The window's buffer is physical (ADR-0033 section 8).
            let (width, height) = (super::scale::buffer(width), super::scale::buffer(height));
            let client = Client::new(id, 0, width, height).ok_or(Error::InvalidArgument)?;
            Ok(Self {
                endpoint: Endpoint(handle.handle()),
                _handle: handle,
                client,
                waiting: None,
                dialog: None,
            })
        }
    }

    fn serve(
        connections: &mut Connections,
        input: Option<Handle>,
        (launcher, installed): (Option<Endpoint>, Option<Handle>),
        (power, files, layout): (Option<Handle>, Option<UnlockWays>, Layout),
        [settings, wifi, sound, updates, drivers]: [Option<Handle>; 5],
        [powerbox, windows]: [Option<OwnedHandle>; 2],
        pixels: &mut NativePixels<'_>,
    ) -> Result<(), SessionError> {
        let owned_notification = Notification::create()?;
        let notification = Notification(owned_notification.handle());
        let mut link = powerbox.and_then(|endpoint| {
            Endpoint(endpoint.handle())
                .bind(Some((notification, POWERBOX_READY)))
                .ok()?;
            Some(PowerboxLink {
                endpoint,
                waiting: None,
                waiting_gone: None,
                connected: false,
            })
        });
        let windows = windows.filter(|endpoint| {
            let bound = Endpoint(endpoint.handle()).bind(Some((notification, WINDOWS_READY)));
            bound.is_ok()
        });
        // The commands' ways to ask for windows, each with a badge (ADR-0055).
        let commands = windows.as_ref().and_then(|_| {
            let endpoint = Endpoint::create().ok()?;
            let ready = Some((notification, WINDOWS_READY));
            Endpoint(endpoint.handle()).bind(ready).ok()?;
            Some(endpoint)
        });
        // Before the first paint, so the desktop starts in the saved theme.
        super::theme::start(settings, notification);
        if let Some(m) = pixels.managed.as_mut() {
            m.desktop.sync_dock(&m.layout, &[]);
            // No installed app has a window yet.
            m.desktop.sync_chip(&m.layout, |_| None);
        }
        let mut worker =
            launcher.and_then(|endpoint| match Worker::start(endpoint, notification) {
                Ok(worker) => Some(worker),
                Err(_) => {
                    let _ = endpoint.0.close();
                    if let Some(managed) = pixels.managed.as_mut() {
                        managed.menu = None;
                    }
                    let _ = debug_write("gui-launcher: disabled (worker startup failed)\n");
                    None
                }
            });
        // Their windows come through `commands`.
        let installed = installed.filter(|_| commands.is_some());
        let mut installed = installed.and_then(|apps| {
            let worker = InstalledWorker::start(apps, notification);
            if worker.is_err() {
                let _ = debug_write("gui-apps: no installed apps in the menu (worker)\n");
            }
            worker.ok()
        });
        // Before the menu is opened: the user is to hear of programs that are still to be fetched.
        if let Some(installed) = installed.as_mut() {
            let _ = installed.look();
        }
        let mut wifi = wifi.and_then(|service| {
            let worker = WifiWorker::start(service, notification);
            if worker.is_err() {
                let _ = debug_write("gui-control-server: no Wi-Fi panel (worker)\n");
            }
            worker.ok()
        });
        let sound = sound.and_then(|service| {
            let worker = VolumeWorker::start(service, settings, notification);
            if worker.is_err() {
                let _ = debug_write("gui-control-server: no volume (worker)\n");
            }
            worker.ok()
        });
        if let Some(service) = updates
            && super::update_note::start(service, notification).is_err()
        {
            let _ = debug_write("gui-control-server: no word about updates (worker)\n");
        }
        if let Some(service) = drivers
            && super::drivers_worker::start(service, notification).is_err()
        {
            let _ = debug_write("gui-control-server: no news about drivers (worker)\n");
        }
        if wifi.is_none()
            && let Some(managed) = pixels.managed.as_deref_mut()
        {
            managed.wifi = WifiPanel::new(false);
        }
        // SAFETY: The one server invocation owns this registry for the
        // lifetime of the process. Keep it off the four-page user stack.
        let compositor = &raw mut COMPOSITOR;
        let compositor = unsafe { &mut *compositor };
        // Before the first picture, which goes through the places of the layout.
        make_tables(FIRST_ROOM, compositor, pixels).map_err(Error::from)?;
        if let Some(display) = pixels.displays.first() {
            // Draw every component at its saved place, once the layout and
            // the windows are known.
            let output = display.output();
            pixels.repaint_managed(Rect(0, 0, output.width, output.height))?;
        }
        if let Some(managed) = pixels.managed.as_ref()
            && managed.menu.is_some()
        {
            pixels.repaint_managed(managed.desktop.apps_rect())?;
            let _ = debug_write("gui-launcher: ready\n");
        }
        let mut service = (compositor, pixels);
        service.0.picker().set_can_start(installed.is_some());
        let has_menu = service.1.managed.as_ref().is_some_and(|m| m.menu.is_some());
        // Until there is a list of them.
        let has_openers = installed.is_some() && has_menu;
        service.0.picker().set_has_openers(has_openers);
        if service.1.store.is_some() && service.1.managed.is_some() {
            // Placement keeps every window within its own limits and the
            // buffer limit; a full-screen window is the largest of them.
            // At the screen's own resolution, which can be chosen at any time.
            let (width, height) = service.1.displays[0].screen();
            service.0.set_resize_limit(Damage {
                width,
                height,
                ..DAMAGE
            });
        }
        let mut window_serial = 0u64;
        let mut selected = if service.1.managed.is_some() {
            usize::MAX
        } else {
            0
        };
        // The codec rejects oversized titles with Malformed, so receive
        // the entire ABI-bounded message before applying the protocol limit.
        // SAFETY: only this compositor event loop uses the receive buffer.
        let storage = &raw mut RECEIVE_STORAGE;
        let storage = unsafe { &mut *storage };
        let mut keyboard = Keyboard::default();
        let mut window_switch = super::window_switch::WindowSwitch::default();
        let trusted = Cell::new(false);
        let mut trusted_power = TrustedPower::new(power, service.1.managed.is_some());
        trusted_power.layout = layout;
        trusted_power.files = files.and_then(|(files, others)| {
            let worker = UnlockWorker::start(files, others, notification);
            if worker.is_err() {
                let _ = debug_write("gui-control-server: no unlock of system files (worker)\n");
            }
            worker.ok()
        });
        // The desktop may have started again while the system is unlocked.
        if let Some(files) = &mut trusted_power.files {
            let _ = files.look();
        }
        let displays = service.1.displays;
        for (index, connection) in connections.iter().enumerate() {
            if let Some(connection) = connection {
                connection
                    .endpoint
                    .bind(Some((notification, endpoint_bit(index))))?;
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
                let mut opened = 0;
                if let Some(managed) = pixels.managed.as_deref_mut() {
                    managed.watch_front(trusted.get())?;
                }
                if !trusted.get() {
                    let installed = installed.as_mut();
                    opened = serve_powerbox(
                        &mut link,
                        slots,
                        compositor,
                        pixels,
                        installed,
                        notification,
                    )?;
                }
                let title_deadline = if trusted.get() {
                    None
                } else {
                    pixels.apply_pending_titles()?
                };
                let indicator_deadline = if trusted.get() {
                    None
                } else {
                    pixels.sync_indicator()?
                };
                let notice_deadline = if trusted.get() {
                    None
                } else {
                    let deadline = pixels.expire_notice()?;
                    if pixels.say_coming()? || pixels.say_update()? {
                        pixels.expire_notice()?
                    } else {
                        deadline
                    }
                };
                let trial_deadline = if trusted.get() {
                    None
                } else {
                    pixels.sync_trial()?
                };
                let desk_deadline = pixels
                    .managed
                    .as_deref()
                    .filter(|managed| !trusted.get() && managed.launch.is_none())
                    .and_then(|managed| managed.desk.deadline());
                let wifi_deadline = pixels.sync_wifi(wifi.as_mut(), trusted.get())?;
                pixels.sync_volume(sound.as_ref(), trusted.get())?;
                pixels.sync_popup(trusted.get())?;
                let clock_deadline = if !trusted.get()
                    && let (Some(_), Some(managed)) =
                        (pixels.displays.first(), pixels.managed.as_mut())
                {
                    let now = clock_get()?;
                    let (deadline, changed) = managed.desktop.refresh_clock(now);
                    let usage = managed.desktop.refresh_usage(now);
                    trusted_power.watch(now);
                    let tray = managed.desktop.set_unlocked(trusted_power.unlocked);
                    // Nothing to draw under a full-screen window or while
                    // auto-hide has the component away.
                    let covered = managed.layout.fullscreen_top().is_some();
                    let clock = changed && managed.desktop.shown(ClockId);
                    let clock = clock.then(|| managed.desktop.clock_rect());
                    if !covered {
                        if let Some(rect) = clock {
                            pixels.repaint_managed(rect)?;
                        }
                        if let Some(rect) = tray {
                            pixels.repaint_managed(rect)?;
                        }
                        if let Some(rect) = usage {
                            pixels.compose_exactly(rect)?;
                            pixels.sync_pointer()?;
                            #[cfg(feature = "test-menu-trace")]
                            if let Some(managed) = pixels.managed.as_ref() {
                                managed.desktop.trace_usage(rect);
                            }
                        }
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
                            .chain(
                                pixels
                                    .managed
                                    .as_ref()
                                    .and_then(|m| m.menu.as_ref())
                                    .and_then(Menu::hover_deadline),
                            )
                            .chain(clock_deadline)
                            .chain(title_deadline)
                            .chain(indicator_deadline)
                            .chain(notice_deadline)
                            .chain(trial_deadline)
                            .chain(wifi_deadline)
                            .chain(desk_deadline)
                            .chain(
                                pixels
                                    .managed
                                    .as_ref()
                                    .and_then(|managed| managed.autohide_deadline),
                            )
                            .min()
                            .map_or(Deadline::Never, Deadline::At)
                    }
                } else {
                    Deadline::Now
                };
                if !trusted.get() {
                    raise_wakes(slots, compositor);
                }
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
                } | opened;
                if bits & POWERBOX_READY != 0 && !trusted.get() {
                    let installed = installed.as_mut();
                    bits |= serve_powerbox(
                        &mut link,
                        slots,
                        compositor,
                        pixels,
                        installed,
                        notification,
                    )?;
                }
                // Calls that arrived behind the secure attention view are answered after it.
                if !trusted.get()
                    && let Some(windows) = &windows
                {
                    let commands = commands.as_ref();
                    let paint = !trusted.get();
                    open_linux_windows(
                        windows,
                        commands,
                        slots,
                        pixels,
                        compositor,
                        notification,
                        paint,
                    )?;
                    if let Some(commands) = commands {
                        open_linux_windows(
                            commands,
                            None,
                            slots,
                            pixels,
                            compositor,
                            notification,
                            paint,
                        )?;
                    }
                    if let Some(managed) = pixels.managed.as_deref_mut()
                        && let Some(installed) = installed.as_mut()
                    {
                        while let Some(id) = managed.started.ask_about_home() {
                            installed.look_home(id)?;
                        }
                    }
                }
                // An installer that is done can have put a shortcut on the desktop, which the list says.
                if let Some(managed) = pixels.managed.as_deref_mut()
                    && managed.started.take_installs()
                    && let Some(installed) = installed.as_mut()
                {
                    installed.look()?;
                }
                // What is cut or copied in a window of Files is for the others too. One that there is no room for hears it later.
                for connection in slots.iter_mut().flatten() {
                    let client = &mut connection.client;
                    if let Some(clip) = compositor.clip_for(client)
                        && let Ok(memory) = super::shortcut::of_clip(clip)
                    {
                        let _ = compositor.give_clip(client, memory);
                    }
                }
                // Something with a program in Files. Nothing is started or asked behind the secure attention view.
                let mut started = None;
                if let Some(wanted) = compositor.picker().take_wanted()
                    && !trusted.get()
                {
                    match wanted {
                        Wanted::Start(id) => {
                            let managed = pixels.managed.as_deref();
                            match managed.and_then(|managed| managed.program(&id)) {
                                Some(program) => {
                                    started = Some(start_of(program));
                                    // It goes the way of a click in the menu.
                                    bits |= INPUT_READY;
                                }
                                None => pixels.notify("shortcut-no-program", "", true)?,
                            }
                        }
                        Wanted::Choice => pixels.ask_program()?,
                    }
                }
                let mut left_trusted = false;
                if bits & INPUT_READY != 0
                    && let Some(handle) = input
                {
                    // The shared wait services input before dispatching client
                    // requests, including frame submissions, in this pass.
                    let old_components = pixels.managed.as_deref().map(Managed::component_rects);
                    // The window whose question a key has answered: it is not on the screen any more.
                    let mut answered = None;
                    let previous = pixels.managed.as_mut().map(|m| m.layout.mark());
                    let title_before = pixels.managed.as_ref().and_then(|m| m.title_hover());
                    let dock_before = pixels
                        .managed
                        .as_ref()
                        .map(|m| m.desktop.dock_pointer(m.layout.cursor()));
                    let button_before = pixels.managed.as_ref().and_then(|m| m.button_state());
                    let menu_visible = pixels
                        .managed
                        .as_ref()
                        .and_then(|m| m.menu.as_ref())
                        .map(Menu::state);
                    let mut menu_action = started;
                    let mut popup_answer = None;
                    // Relative motion arrives one axis at a time. Evaluate
                    // intent once per input batch, after both axes have moved.
                    let mut menu_motion = false;
                    let mut tray_clicked = None;
                    let mut pointer_changed = false;
                    #[cfg(feature = "test-menu-trace")]
                    let mut pointer_moved = false;
                    let on_input = |event, time| {
                        menu_motion = matches!(event, Update::PointerMove { .. });
                        #[cfg(feature = "test-menu-trace")]
                        {
                            pointer_moved |= menu_motion;
                        }
                        match event {
                            Update::KeyChanged(key) => {
                                #[cfg(feature = "test-latency")]
                                if key.pressed {
                                    pixels.meter.pressed(time, clock_get()?);
                                }
                                #[cfg(feature = "test-glass")]
                                if key.scancode == 0x41 && !trusted.get() {
                                    if key.pressed {
                                        pixels.measure_glass()?;
                                    }
                                    return Ok(());
                                }
                                if let Some(managed) = pixels.managed.as_mut() {
                                    let (consumed, cycle) = window_switch.key(key);
                                    let old = managed.layout.focus();
                                    if cycle {
                                        managed.launch_focus.cancel();
                                        managed.layout.switch_window();
                                        pointer_changed = true;
                                    }
                                    let new = managed.layout.focus();
                                    selected = managed.key_target(slots);
                                    if cycle && old != new {
                                        for slot in [old, new].into_iter().flatten() {
                                            if let Some(connection) = &mut slots[slot] {
                                                connection.client.clear_keys();
                                            }
                                        }
                                    }
                                    if cycle {
                                        managed.wifi.close();
                                        managed.volume.close();
                                        managed.popup.close();
                                    }
                                    if consumed {
                                        return Ok(());
                                    }
                                    // Super opens the Apps menu instead.
                                    let menu = managed.menu.as_ref();
                                    if !matches!(key.scancode, SUPER | OTHER_SUPER)
                                        && !menu.is_some_and(Menu::super_held)
                                        && (managed.wifi.key(key) || managed.volume.key(key))
                                    {
                                        return Ok(());
                                    }
                                    if !matches!(key.scancode, SUPER | OTHER_SUPER)
                                        && !managed.menu.as_ref().is_some_and(Menu::super_held)
                                    {
                                        let (taken, answer) = managed.popup.key(key);
                                        popup_answer = popup_answer.or(answer);
                                        if taken {
                                            return Ok(());
                                        }
                                    }
                                    // F11 toggles full screen; Esc leaves it unless the
                                    // app uses Esc (ADR-0033 section 8). Their releases
                                    // stay with the compositor too.
                                    if let Some(bit) = state_key_bit(key.scancode) {
                                        if !key.pressed {
                                            if managed.swallowed & bit != 0 {
                                                managed.swallowed &= !bit;
                                                return Ok(());
                                            }
                                        } else if let Some(slot) = managed.layout.focus() {
                                            let full = managed.layout.state(slot)
                                                == WindowState::Fullscreen;
                                            let state = if bit == F11_BIT && !full {
                                                Some(WindowState::Fullscreen)
                                            } else if full
                                                && (bit == F11_BIT
                                                    || slots[slot]
                                                        .as_ref()
                                                        .is_some_and(|c| !c.client.uses_escape()))
                                            {
                                                Some(WindowState::Normal)
                                            } else {
                                                None
                                            };
                                            if let Some(state) = state {
                                                managed.swallowed |= bit;
                                                request_state(
                                                    managed,
                                                    slots,
                                                    compositor,
                                                    &mut window_serial,
                                                    slot,
                                                    state,
                                                )?;
                                                return Ok(());
                                            }
                                        }
                                    }
                                }
                                if let Some(managed) = pixels.managed.as_deref_mut()
                                    && let Some(menu) = managed.menu.as_mut()
                                {
                                    let (handled, app) = menu.key(key);
                                    // Keep the selected row in view.
                                    menu.fit(managed.desktop.apps_rect(), managed.desktop.output());
                                    if menu.visible {
                                        managed.wifi.close();
                                        managed.volume.close();
                                        managed.popup.close();
                                    }
                                    #[cfg(feature = "test-menu-trace")]
                                    if handled && !key.pressed {
                                        let mut line = [0; 160];
                                        let length = menu.trace(&mut line);
                                        if let Ok(line) = core::str::from_utf8(&line[..length]) {
                                            let _ = debug_write(line);
                                        }
                                    }
                                    menu_action = menu_action.or(app);
                                    if handled
                                        && key.pressed
                                        && key.scancode == KEEP_LOOK
                                        && menu.super_held()
                                        && managed.trial.as_ref().is_some_and(|p| p.ready(time))
                                    {
                                        super::theme::end_trial(true);
                                    }
                                    // Super+Up maximizes the focused window,
                                    // Super+Down restores it and Super+Left or
                                    // Super+Right tiles it on that half.
                                    if handled
                                        && key.pressed
                                        && !menu.visible
                                        && menu.super_held()
                                        && let Some(slot) = managed.layout.focus()
                                    {
                                        let target = match key.scancode {
                                            SUPER_UP => managed
                                                .layout
                                                .state_frame(slot, WindowState::Maximized)
                                                .map(|frame| (frame, WindowState::Maximized)),
                                            SUPER_DOWN => managed
                                                .layout
                                                .state_frame(slot, WindowState::Normal)
                                                .map(|frame| (frame, WindowState::Normal)),
                                            SUPER_LEFT => {
                                                managed.layout.half_frame(slot, Side::Left)
                                            }
                                            SUPER_RIGHT => {
                                                managed.layout.half_frame(slot, Side::Right)
                                            }
                                            _ => None,
                                        };
                                        if let Some((frame, state)) = target {
                                            request_frame(
                                                managed,
                                                slots,
                                                compositor,
                                                &mut window_serial,
                                                slot,
                                                frame,
                                                state,
                                            )?;
                                        }
                                    }
                                    if handled {
                                        return Ok(());
                                    }
                                }
                                // Typing on in the focused window keeps the focus
                                // there when a started app shows its window.
                                if key.pressed
                                    && let Some(managed) = pixels.managed.as_deref_mut()
                                {
                                    let enter = matches!(key.scancode, ENTER | KEYPAD_ENTER);
                                    let focus = managed.layout.focus();
                                    managed.launch_focus.pressed(focus, enter, time);
                                }
                                if pixels.managed.is_none()
                                    || (slots
                                        .get(selected)
                                        .and_then(Option::as_ref)
                                        .is_some_and(|slot| !slot.client.closed())
                                        && key.scancode != 0x43
                                        // The desktop itself does not close.
                                        && !(key.scancode == 0x44
                                            && pixels.managed.as_deref().is_some_and(|managed| {
                                                managed.layout.is_desk(selected)
                                            }))
                                        && (!pixels.launcher || key.scancode != 0x42))
                                {
                                    let held = key.pressed
                                        && match pixels.managed.as_deref_mut() {
                                            Some(managed) => managed.holds_press(time)?,
                                            None => false,
                                        };
                                    window_key(
                                        slots,
                                        compositor,
                                        &mut selected,
                                        &mut window_serial,
                                        (key, held),
                                        &pixels.visible,
                                        &mut answered,
                                    )?;
                                }
                            }
                            Update::PointerMove { axis, delta } => {
                                if let Some(managed) = pixels.managed.as_mut() {
                                    managed.layout.motion(axis, delta);
                                    managed
                                        .desktop
                                        .autohide_pointer(managed.layout.cursor(), clock_get()?);
                                    // The top edge asks which program fills the screen.
                                    managed.fullscreen_note.pointer(
                                        managed.layout.cursor().1 == 0
                                            && managed.layout.fullscreen_top().is_some(),
                                        clock_get()?,
                                    );
                                    if managed.desktop.motion(managed.layout.cursor())
                                        && let Some(menu) = managed.menu.as_mut()
                                    {
                                        // A moving Apps button takes its press from the menu.
                                        menu.dismiss();
                                    }
                                    managed.route_pointer(
                                        slots,
                                        &pixels.drawn,
                                        |r, under, grabbed| r.motion(under, grabbed),
                                    );
                                    pointer_changed = true;
                                }
                            }
                            Update::PointerWheel { steps } => {
                                if let Some(managed) = pixels.managed.as_mut() {
                                    let cursor = managed.layout.cursor();
                                    let place = managed.wifi_place();
                                    if managed.wifi.wheel(steps, place, cursor) {
                                        return Ok(());
                                    }
                                    let place = managed.volume_place();
                                    let icon = managed.layout.fullscreen_top().is_none()
                                        && managed.desktop.tray_item(cursor)
                                            == Some(TrayItem::Sound);
                                    if managed.volume.wheel(steps, place, cursor, icon) {
                                        return Ok(());
                                    }
                                    // An open menu scrolls; nothing under it does.
                                    if let Some(menu) = managed.menu.as_mut()
                                        && menu.wheel(
                                            steps,
                                            managed.layout.cursor(),
                                            managed.desktop.apps_rect(),
                                            managed.desktop.output(),
                                        )
                                    {
                                        return Ok(());
                                    }
                                    managed.route_pointer(
                                        slots,
                                        &pixels.drawn,
                                        |r, under, grabbed| r.wheel(steps, under, grabbed),
                                    );
                                }
                            }
                            Update::PointerOtherButton { button, pressed } => {
                                let button = if button == 1 {
                                    PointerButton::Right
                                } else {
                                    PointerButton::Middle
                                };
                                if pressed && let Some(managed) = pixels.managed.as_mut() {
                                    managed.launch_focus.cancel();
                                }
                                if button == PointerButton::Right
                                    && let Some(managed) = pixels.managed.as_mut()
                                    && let Some(menu) = managed.menu.as_mut()
                                    && menu.right_button(
                                        managed.layout.cursor(),
                                        managed.desktop.apps_rect(),
                                        managed.desktop.output(),
                                        pressed,
                                    )
                                {
                                    return Ok(());
                                }
                                if button == PointerButton::Right
                                    && let Some(managed) = pixels.managed.as_mut()
                                    && managed.right_button(pressed)
                                {
                                    return Ok(());
                                }
                                if let Some(managed) = pixels.managed.as_mut()
                                    && !(pressed && managed.holds_press(time)?)
                                {
                                    // The desktop hears it at once, whatever had the focus.
                                    let old = managed.layout.focus();
                                    if pressed && managed.press_desk() {
                                        selected = managed.layout.focus().unwrap_or(usize::MAX);
                                        for slot in
                                            [old, managed.layout.focus()].into_iter().flatten()
                                        {
                                            if let Some(connection) = &mut slots[slot] {
                                                connection.client.clear_keys();
                                            }
                                        }
                                        managed.pointer.reset();
                                        pointer_changed = true;
                                    }
                                    managed.route_pointer(
                                        slots,
                                        &pixels.drawn,
                                        |r, under, grabbed| {
                                            if pressed {
                                                r.press(button, under, grabbed)
                                            } else {
                                                r.release(button, under, grabbed)
                                            }
                                        },
                                    );
                                }
                            }
                            Update::PointerButton { pressed } => {
                                if let Some(managed) = pixels.managed.as_mut() {
                                    // The question over everything comes first.
                                    if let Some(panel) = managed.trial.as_mut() {
                                        let cursor = managed.layout.cursor();
                                        let (taken, answer) = panel.button(pressed, cursor, time);
                                        if let Some(answer) = answer {
                                            super::theme::end_trial(answer == Answer::Keep);
                                        }
                                        if taken {
                                            return Ok(());
                                        }
                                    }
                                    let cursor = managed.layout.cursor();
                                    let place = managed.wifi_place();
                                    if managed.wifi.button(pressed, place, cursor) {
                                        return Ok(());
                                    }
                                    let place = managed.volume_place();
                                    if managed.volume.button(pressed, place, cursor) {
                                        return Ok(());
                                    }
                                    let output = managed.desktop.output();
                                    let (taken, answer) =
                                        managed.popup.button(pressed, output, cursor);
                                    popup_answer = popup_answer.or(answer);
                                    if taken {
                                        return Ok(());
                                    }
                                    if pressed {
                                        managed.launch_focus.cancel();
                                    } else {
                                        // A window holding the grab hears the
                                        // release before anything else acts on it.
                                        managed.route_pointer(
                                            slots,
                                            &pixels.drawn,
                                            |r, under, grabbed| {
                                                r.release(PointerButton::Left, under, grabbed)
                                            },
                                        );
                                    }
                                    // A full-screen window covers the components.
                                    // So does a system dialog, but a move that began
                                    // before it opened still ends.
                                    let covered = managed.layout.fullscreen_top().is_some()
                                        || (pressed && managed.on_dialog());
                                    if !pressed && !covered {
                                        let (consumed, click) =
                                            managed.desktop.release(managed.layout.cursor());
                                        if consumed {
                                            if let Some(menu) = managed.menu.as_mut() {
                                                menu.dismiss();
                                            }
                                            if let Some(Click::Tray(item)) = click {
                                                tray_clicked = Some(item);
                                            }
                                            // Not over a dialog the app has open: the
                                            // page would stack on it.
                                            if let Some(Click::Permissions(slot)) = click
                                                && managed.layout.dialog_of(slot).is_none()
                                            {
                                                // An installed app has an identity too,
                                                // for its picks, without a name in it.
                                                let (id, _) = managed.installed_app(slot);
                                                if !id.is_empty() {
                                                    // The page opens when it is known what
                                                    // the app may do.
                                                    if let Some(installed) = installed.as_mut() {
                                                        installed.look_rights(id, slot)?;
                                                    }
                                                } else if let Some(app) = slots[slot]
                                                    .as_ref()
                                                    .and_then(|c| c.client.app())
                                                {
                                                    compositor.picker().request_page(Page {
                                                        app: PageApp::Own {
                                                            id: app.id,
                                                            label: app.label,
                                                            grants: app.grants,
                                                        },
                                                        parent: Some(slot as u64),
                                                        asks_home: false,
                                                    });
                                                }
                                            }
                                            // The numbers open Performance, or show
                                            // the window it has.
                                            let performance = (click == Some(Click::Usage))
                                                .then(super::launcher::performance)
                                                .flatten();
                                            let entry = match click {
                                                Some(Click::Dock(entry)) => Some(entry),
                                                _ => performance.map(|app| {
                                                    managed
                                                        .running(app)
                                                        .map_or(Entry::App(app), Entry::Window)
                                                }),
                                            };
                                            // One click after another goes through a group.
                                            let entry = match entry {
                                                Some(Entry::Group(front))
                                                    if managed.layout.focus() == Some(front) =>
                                                {
                                                    let (desktop, layout) =
                                                        (&managed.desktop, &managed.layout);
                                                    Some(Entry::Group(
                                                        desktop.next_of_group(layout, front),
                                                    ))
                                                }
                                                entry => entry,
                                            };
                                            match entry {
                                                Some(Entry::Installed(app)) => {
                                                    menu_action =
                                                        Some(MenuAction::Installed(app, None));
                                                }
                                                Some(Entry::App(index)) => {
                                                    menu_action = Some(MenuAction::Launch {
                                                        index: index as u32,
                                                        place: "",
                                                    });
                                                }
                                                Some(
                                                    shown @ (Entry::Window(slot)
                                                    | Entry::Group(slot)),
                                                ) => {
                                                    let old_focus = managed.layout.focus();
                                                    if shown == Entry::Group(slot) {
                                                        managed.layout.focus_window(slot);
                                                    } else if performance.is_none() {
                                                        managed.layout.toggle_window(slot);
                                                    } else if managed.layout.has_window(slot) {
                                                        managed.layout.focus_window(slot);
                                                    } else {
                                                        // Started, but not drawn yet.
                                                        managed.launch_focus.start();
                                                        managed.launch_focus.connected(slot);
                                                    }
                                                    let focus = managed.layout.focus();
                                                    selected = focus.unwrap_or(usize::MAX);
                                                    if focus != old_focus {
                                                        for slot in
                                                            [old_focus, focus].into_iter().flatten()
                                                        {
                                                            if let Some(connection) =
                                                                &mut slots[slot]
                                                            {
                                                                connection.client.clear_keys();
                                                            }
                                                        }
                                                    }
                                                }
                                                None => {}
                                            }
                                            pointer_changed = true;
                                            return Ok(());
                                        }
                                    }
                                    // An open menu takes the press first, as it closes
                                    // on any click; nothing starts moving under it.
                                    let menu_open =
                                        managed.menu.as_ref().is_some_and(|menu| menu.visible);
                                    // A press on any component but the Apps button.
                                    let clock = pressed
                                        && !menu_open
                                        && !covered
                                        && managed.desktop.press(managed.layout.cursor());
                                    // A hidden Apps button takes no click either.
                                    let button_hidden = covered || !managed.desktop.shown(AppsId);
                                    if let Some(menu) = managed
                                        .menu
                                        .as_mut()
                                        .filter(|menu| !clock && (menu.visible || !button_hidden))
                                    {
                                        let (handled, app) = menu.pointer(
                                            managed.layout.cursor(),
                                            managed.desktop.apps_rect(),
                                            managed.desktop.output(),
                                            pressed,
                                        );
                                        menu_action = menu_action.or(app);
                                        if handled {
                                            return Ok(());
                                        }
                                    }
                                    if clock {
                                        return Ok(());
                                    }
                                    let old_focus = managed.layout.focus();
                                    managed.layout.set_now(clock_get()?);
                                    let action = managed.layout.button(pressed);
                                    let focus = managed.layout.focus();
                                    selected = focus.unwrap_or(usize::MAX);
                                    if focus != old_focus {
                                        for slot in [old_focus, focus].into_iter().flatten() {
                                            if let Some(connection) = &mut slots[slot] {
                                                connection.client.clear_keys();
                                            }
                                        }
                                        managed.pointer.reset();
                                    }
                                    if pressed
                                        && action == Action::None
                                        && !managed.holds_press(time)?
                                    {
                                        managed.route_pointer(
                                            slots,
                                            &pixels.drawn,
                                            |r, under, grabbed| {
                                                r.press(PointerButton::Left, under, grabbed)
                                            },
                                        );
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
                                    if let Action::Resize(slot, frame) = action
                                        && let Some(connection) = &mut slots[slot]
                                        && !connection.client.prompt()
                                    {
                                        window_serial = window_serial
                                            .checked_add(1)
                                            .ok_or(Error::InvalidArgument)?;
                                        let Point(width, height) = frame.extent;
                                        let (width, height) = (
                                            super::scale::buffer(width),
                                            super::scale::buffer(height),
                                        );
                                        if compositor.configure(
                                            &mut connection.client,
                                            window_serial,
                                            Damage {
                                                width,
                                                height,
                                                ..DAMAGE
                                            },
                                            WindowState::Normal,
                                        ) {
                                            managed.layout.pending_resize(
                                                slot,
                                                frame,
                                                WindowState::Normal,
                                            );
                                        }
                                    }
                                    if let Action::State(slot, state) = action {
                                        request_state(
                                            managed,
                                            slots,
                                            compositor,
                                            &mut window_serial,
                                            slot,
                                            state,
                                        )?;
                                    }
                                    pointer_changed = true;
                                }
                            }
                            _ => {}
                        }
                        Ok(())
                    };
                    let more = drain_input(
                        handle,
                        &mut keyboard,
                        displays,
                        &trusted,
                        &mut trusted_power,
                        on_input,
                    )
                    .map_err(|_| input_failure(handle))?;
                    left_trusted = core::mem::take(&mut trusted_power.left) && !trusted.get();
                    if let Some(answer) = popup_answer.filter(|_| !trusted.get())
                        && let Some(managed) = pixels.managed.as_deref_mut()
                    {
                        match answer {
                            PopupAnswer::Start(id) => {
                                menu_action = managed.program(&id).map(start_of);
                            }
                            PopupAnswer::Pin(id, on) => {
                                let program = managed.program(&id);
                                menu_action = program.map(|program| MenuAction::Pin(program, on));
                            }
                            PopupAnswer::Close(slot, several) => {
                                let (desktop, layout) = (&managed.desktop, &managed.layout);
                                for (other, connection) in slots.iter_mut().enumerate() {
                                    let same = several && desktop.alike(layout, slot, other);
                                    if let Some(connection) = connection
                                        && (other == slot || same)
                                    {
                                        window_serial = window_serial
                                            .checked_add(1)
                                            .ok_or(Error::InvalidArgument)?;
                                        connection
                                            .client
                                            .request_close(window_serial, clock_get()?);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(item) = tray_clicked
                        && !trusted.get()
                        && let Some(managed) = pixels.managed.as_deref_mut()
                    {
                        let layout = super::theme::chosen_layout().unwrap_or(layout);
                        let keyboard = trusted_power.prompt.keyboard();
                        if item == TrayItem::Sound {
                            managed.volume.open(keyboard);
                        } else {
                            managed.wifi.open(keyboard, layout, clock_get()?);
                        }
                        // The keys are the panel's now.
                        for connection in slots.iter_mut().flatten() {
                            connection.client.clear_keys();
                        }
                    }
                    #[cfg(feature = "test-menu-trace")]
                    if pointer_moved && let Some(managed) = pixels.managed.as_ref() {
                        let Point(x, y) = managed.layout.cursor();
                        super::input::trace_cursor(x, y);
                    }
                    if pointer_changed
                        && !trusted.get()
                        && let Some(before) = previous
                    {
                        pixels.repaint_pointer_damage(before)?;
                        if let Some((old, new)) = old_components
                            .zip(pixels.managed.as_deref().map(Managed::component_rects))
                            && old != new
                        {
                            for rect in old.into_iter().chain(new) {
                                if rect.2 != 0 && rect.3 != 0 {
                                    pixels.repaint_managed(rect)?;
                                }
                            }
                        }
                    }
                    if !trusted.get() {
                        let title_after = pixels.managed.as_ref().and_then(|m| m.title_hover());
                        if title_before != title_after {
                            for (_, _, rect) in [title_before, title_after].into_iter().flatten() {
                                pixels.repaint_managed(rect)?;
                            }
                        }
                        // Focus, minimize and Alt+Tab all show in the dock.
                        pixels.sync_dock()?;
                        if let Some(m) = pixels.managed.as_ref()
                            && dock_before != Some(m.desktop.dock_pointer(m.layout.cursor()))
                        {
                            pixels.repaint_managed(m.desktop.rect(DockId))?;
                        }
                        if menu_motion
                            && let Some(m) = pixels.managed.as_mut()
                            && let Some(menu) = m.menu.as_mut().filter(|menu| menu.visible)
                        {
                            menu.motion(
                                m.layout.cursor(),
                                m.desktop.apps_rect(),
                                m.desktop.output(),
                                clock_get()?,
                                super::theme::menu_delay_ns(),
                            );
                        }
                        if let Some(m) = pixels.managed.as_ref()
                            && button_before != m.button_state()
                        {
                            pixels.repaint_managed(m.desktop.apps_rect())?;
                        }
                        if let Some(managed) = pixels.managed.as_ref()
                            && let Some(menu) = managed.menu.as_ref()
                            && Some(menu.state()) != menu_visible
                        {
                            pixels.repaint_managed(menu.menu_rect(
                                managed.desktop.apps_rect(),
                                managed.desktop.output(),
                            ))?;
                        }
                        // What the user started while the desktop's own program did.
                        if menu_action.is_none()
                            && let Some(managed) = pixels.managed.as_deref_mut()
                            && managed.launch.is_none()
                            && let Some((index, place)) = managed.queued.take()
                        {
                            menu_action = Some(MenuAction::Launch { index, place });
                        }
                        // One that is still to be fetched has nothing to start, pin or move. The app library shows how far it is.
                        if let Some(
                            MenuAction::Installed(app, _)
                            | MenuAction::Shortcut(Program::Installed(app))
                            | MenuAction::Pin(Program::Installed(app), _)
                            | MenuAction::Move(Program::Installed(app), _),
                        ) = menu_action
                            && let Some(managed) = pixels.managed.as_deref()
                            && managed.menu.as_ref().is_some_and(|m| m.apps.waits(app))
                            && let Some(library) = super::apps::installer()
                        {
                            let index = library as u32;
                            menu_action = Some(MenuAction::Launch { index, place: "" });
                        }
                        if let Some(MenuAction::Power(action)) = menu_action {
                            trusted_power.request(action);
                        }
                        if menu_action == Some(MenuAction::Permissions) {
                            compositor.picker().request_page(Page::LIST);
                        }
                        if menu_action == Some(MenuAction::ToggleAutoHide)
                            && let Some(managed) = pixels.managed.as_deref_mut()
                        {
                            let mode = match managed.desktop.autohide() {
                                AutoHideMode::Off => AutoHideMode::Maximized,
                                AutoHideMode::Maximized => AutoHideMode::Off,
                            };
                            managed.set_autohide(mode);
                            if let Some(menu) = managed.menu.as_ref() {
                                let rect = menu.menu_rect(
                                    managed.desktop.apps_rect(),
                                    managed.desktop.output(),
                                );
                                pixels.repaint_managed(rect)?;
                            }
                        }
                        if let Some(MenuAction::Pin(Program::Own(app), on)) = menu_action
                            && !super::theme::pin(app, on)
                        {
                            let name = super::i18n::text(super::apps::APPS[app].label);
                            let message = if on { "dock-full" } else { "dock-not-pinned" };
                            pixels.notify(message, name, true)?;
                        }
                        if let Some(MenuAction::Shortcut(program)) = menu_action
                            && let Some(managed) = pixels.managed.as_deref()
                            && let Some(apps) = managed.menu.as_ref().map(|menu| menu.apps)
                        {
                            let made = put_shortcut(managed, slots, compositor, program, apps);
                            if made.is_err() {
                                pixels.notify("shortcut-not-made", program.name(apps), true)?;
                            }
                        }
                        if let Some(MenuAction::OpenWithOwn(app)) = menu_action {
                            let path = compositor.picker().opening().map(|(_, path)| path);
                            if let Some(ending) = path.and_then(Ending::of)
                                && let Some(installed) = installed.as_mut()
                            {
                                installed.forget_opener(ending)?;
                            }
                            compositor.picker().set_step(Step::Start(app));
                        }
                        if let Some(MenuAction::OpenWith(app)) = menu_action
                            && let Some(managed) = pixels.managed.as_deref_mut()
                            && let Some(apps) = managed.menu.as_ref().map(|menu| menu.apps)
                            && let Some(commands) = commands.as_ref()
                            && let Some(name) = Name::clean(apps.name(app))
                        {
                            let id = AppId::new(apps.id(app));
                            open_with(commands, managed, compositor.picker(), id, name)?;
                        }
                        if let Some(installed) = installed.as_mut()
                            && let Some(managed) = pixels.managed.as_deref_mut()
                            && let Some(menu) = managed.menu.as_mut()
                        {
                            if core::mem::take(&mut menu.opened) {
                                installed.look()?;
                            }
                            if let Some(MenuAction::Remove(app)) = menu_action {
                                let apps = menu.apps;
                                installed.remove(apps.id(app), apps.name(app))?;
                            }
                            if let Some(MenuAction::Pin(Program::Installed(app), on)) = menu_action
                            {
                                let id = AppId::new(menu.apps.id(app));
                                if installed.pin(id, on)? {
                                    menu.docked.set(app, on);
                                }
                            }
                            if let Some(MenuAction::Move(program, kind)) = menu_action {
                                let id = menu.id_of(program);
                                if !installed.move_to(id, kind)? {
                                    menu.is_moved(&id, kind, false);
                                }
                            }
                            let start = match menu_action {
                                Some(MenuAction::Installed(app, engine)) => {
                                    let apps = menu.apps;
                                    let name = Name::clean(apps.name(app)).unwrap_or(Name::EMPTY);
                                    Some((AppId::new(apps.id(app)), name, engine))
                                }
                                Some(MenuAction::WithoutProton) => {
                                    let asked = managed.without_proton.take();
                                    asked.map(|(id, name)| (id, name, Some(Engine::Wine)))
                                }
                                _ => None,
                            };
                            if let Some((id, name, engine)) = start
                                && let Some(commands) = commands.as_ref()
                            {
                                let layout = linux_layout(layout);
                                let (ticket, windows) = new_command(commands, managed, 0)?;
                                let id = id.as_str();
                                managed.launch_focus.installed(ticket);
                                managed.started.start(ticket, id);
                                (managed.start_ticket, managed.start_opens) = (ticket, false);
                                managed.start_note.start(ticket, name, clock_get()?);
                                installed.launch((id, engine), name.as_str(), layout, windows)?;
                            }
                        }
                        if matches!(menu_action, Some(MenuAction::Pin(Program::Installed(_), _))) {
                            pixels.sync_dock()?;
                        }
                        if let Some(MenuAction::Launch { index, place }) = menu_action
                            && let Some(worker) = worker.as_mut()
                        {
                            // A pending launch already represents the same action.
                            let off = is_without_internet(installed.as_ref(), index);
                            let slot = free_slot(For::App(index), slots, compositor, pixels);
                            match slot.map(|slot| (slot, worker.submit(index, off))) {
                                None => pixels.say_no_memory(!trusted.get())?,
                                Some((slot, Ok(()))) => {
                                    if let Some(managed) = pixels.managed.as_deref_mut() {
                                        managed.launch_focus.start();
                                        managed.launch = Some(slot);
                                        managed.launch_app = index;
                                        managed.launch_place = place;
                                    }
                                }
                                Some((_, Err(Error::WouldBlock))) => {
                                    // Not a second click: nobody asked for the desktop's own start.
                                    if let Some(managed) = pixels.managed.as_deref_mut()
                                        && managed.desk.is_starting()
                                    {
                                        managed.launch_focus.start();
                                        managed.queued = Some((index, place));
                                    } else
                                    // The second click of a double click.
                                    if let Some(managed) = pixels.managed.as_deref_mut()
                                        && managed.launch.is_some()
                                        && managed.launch_app == index
                                    {
                                        managed.launch_focus.start();
                                    }
                                }
                                Some((_, Err(error))) => return Err(error.into()),
                            }
                        }
                    }
                    // Carry work into the next pass even with no new kernel events.
                    if more {
                        notification.signal(INPUT_READY)?;
                    }
                }
                // A file from Files: which app is it for?
                if let Some((step, path)) = compositor.picker().opening() {
                    let next = match (step, installed.as_mut()) {
                        (Step::Look, Some(installed)) => match Ending::of(path) {
                            Some(ending) => {
                                installed.find_opener(ending)?;
                                Some(Step::Looks)
                            }
                            None => Some(Step::List),
                        },
                        (Step::List, Some(installed)) => {
                            installed.look()?;
                            Some(Step::Lists)
                        }
                        (Step::Asks, _) => {
                            let managed = pixels.managed.as_deref();
                            let menu = managed.and_then(|managed| managed.menu.as_ref());
                            if !menu.is_some_and(|menu| menu.asks_opener()) {
                                compositor.picker().cancel_opening();
                            }
                            None
                        }
                        _ => None,
                    };
                    if let Some(next) = next {
                        compositor.picker().set_step(next);
                    }
                }
                // Start Toren's app for its type. While another
                // app starts, it waits.
                if let Some((Step::Start(index), _)) = compositor.picker().opening()
                    && pixels.managed.as_ref().is_some_and(|m| m.launch.is_none())
                {
                    let slot = free_slot(For::App(index as u32), slots, compositor, pixels);
                    match (worker.as_mut(), slot, pixels.managed.as_deref_mut()) {
                        (Some(worker), Some(slot), Some(managed)) => {
                            let off = is_without_internet(installed.as_ref(), index as u32);
                            match worker.submit(index as u32, off) {
                                Ok(()) => {
                                    managed.launch_focus.start();
                                    managed.launch = Some(slot);
                                    managed.launch_app = index as u32;
                                    managed.launch_place = "";
                                    managed.launch_opens = true;
                                }
                                Err(Error::WouldBlock) => {}
                                Err(error) => return Err(error.into()),
                            }
                        }
                        _ => {
                            compositor.picker().cancel_opening();
                            pixels.say_no_memory(!trusted.get())?;
                        }
                    }
                }
                // The window that installs Toren, in the boot for that.
                if let Some(index) = pixels.managed.as_deref_mut().and_then(|m| m.first.take())
                    && let Some(slot) = free_slot(For::App(index), slots, compositor, pixels)
                    && let Some(worker) = worker.as_mut()
                    && let Some(managed) = pixels.managed.as_deref_mut()
                {
                    match worker.submit(index, false) {
                        Ok(()) => {
                            managed.launch_focus.start();
                            managed.launch = Some(slot);
                            managed.launch_app = index;
                            managed.launch_place = "";
                        }
                        Err(Error::WouldBlock) => managed.first = Some(index),
                        Err(error) => return Err(error.into()),
                    }
                }
                // Files, as the desktop itself (ADR-0081). It gets no focus, and waits for any other app.
                let now = clock_get()?;
                let desk = pixels.managed.as_deref().is_some_and(|managed| {
                    managed.launch.is_none() && managed.desk.deadline().is_some_and(|at| at <= now)
                });
                if desk && let Some(index) = super::apps::files() {
                    let slot = free_slot(For::App(index), slots, compositor, pixels);
                    let off = is_without_internet(installed.as_ref(), index);
                    if let (Some(worker), Some(managed)) =
                        (worker.as_mut(), pixels.managed.as_deref_mut())
                    {
                        match slot.map(|slot| (slot, worker.submit(index, off))) {
                            Some((slot, Ok(()))) => {
                                managed.desk.starts();
                                managed.launch = Some(slot);
                                managed.launch_app = index;
                                managed.launch_place = DESKTOP;
                            }
                            Some((_, Err(Error::WouldBlock))) => {}
                            Some((_, Err(error))) => return Err(error.into()),
                            None => managed.desk.failed(now),
                        }
                    }
                }
                // Files, to show a folder. While another app starts, it waits.
                if compositor.picker().wants_files()
                    && pixels.managed.as_ref().is_some_and(|m| m.launch.is_none())
                {
                    let files = super::apps::files();
                    let slot = files.and_then(|index| {
                        let slot = free_slot(For::App(index), slots, compositor, pixels);
                        slot.map(|slot| (index, slot))
                    });
                    match (worker.as_mut(), slot, pixels.managed.as_deref_mut()) {
                        (Some(worker), Some((index, slot)), Some(managed)) => {
                            match worker
                                .submit(index, is_without_internet(installed.as_ref(), index))
                            {
                                Ok(()) => {
                                    managed.launch_focus.start();
                                    managed.launch = Some(slot);
                                    managed.launch_app = index;
                                    managed.launch_place = compositor.picker().showing_place();
                                    managed.launch_shows = true;
                                }
                                Err(Error::WouldBlock) => {}
                                Err(error) => return Err(error.into()),
                            }
                        }
                        _ => {
                            compositor.picker().files_started(None);
                            pixels.say_no_memory(!trusted.get())?;
                        }
                    }
                }
                // A program from a file: the user said yes, or it could not be asked.
                if let Some(program) = compositor.take_program() {
                    let (name, for_windows) = (program.name, program.kind == ProgramKind::Windows);
                    if let ProgramKind::Document(_) = program.kind {
                        let managed = pixels.managed.as_deref_mut();
                        if let Some(file) = program.file
                            && let Some(installed) = installed.as_mut()
                            && let Some(managed) = managed
                            && let Some(document) = managed.document.take()
                        {
                            let id = document.id.as_str();
                            managed.launch_focus.installed(document.ticket);
                            managed.started.start(document.ticket, id);
                            (managed.start_ticket, managed.start_opens) = (document.ticket, true);
                            let now = clock_get()?;
                            managed
                                .start_note
                                .start(document.ticket, document.name, now);
                            let layout = linux_layout(layout);
                            let windows = document.windows;
                            installed.open_with(id, document.name, file, layout, windows)?;
                        } else {
                            let paint = !trusted.get();
                            pixels.notify("linux-file-not-opened", name.as_str(), paint)?;
                        }
                    } else if let Some(file) = program.file
                        && let Some(installed) = installed.as_mut()
                        && let Some(managed) = pixels.managed.as_deref_mut()
                        && let Some(commands) = commands.as_ref()
                    {
                        // Wine's windows are those of an installed app, also with a stranger's program in them.
                        let kind = match for_windows {
                            true => 0,
                            false => super::installed::Started::LOOSE,
                        };
                        let (ticket, windows) = new_command(commands, managed, kind)?;
                        managed.launch_focus.installed(ticket);
                        (managed.start_ticket, managed.start_opens) = (ticket, false);
                        managed.start_note.start(ticket, name, clock_get()?);
                        if for_windows {
                            managed.started.start(ticket, WINE);
                        }
                        let program = (file, name, for_windows);
                        installed.launch_file(program, linux_layout(layout), windows)?;
                    } else {
                        pixels.notify("linux-app-failed", name.as_str(), !trusted.get())?;
                    }
                }
                if bits & LAUNCH_READY != 0
                    && let Some(worker) = worker.as_mut()
                {
                    let result = worker.complete();
                    let off = worker.without_internet;
                    let mut badges = [0; 2];
                    #[cfg(feature = "test-trace")]
                    if trusted.get() {
                        let _ = debug_write("gui-launcher: completion discarded in SAK\n");
                    }
                    // The slot chosen at submit; a window that opened there
                    // meanwhile keeps it.
                    let slot = pixels
                        .managed
                        .as_deref_mut()
                        .and_then(|managed| managed.launch.take())
                        .filter(|&slot| slots[slot].is_none());
                    let opens = pixels
                        .managed
                        .as_deref_mut()
                        .is_some_and(|managed| core::mem::take(&mut managed.launch_opens));
                    let shows = pixels
                        .managed
                        .as_deref_mut()
                        .is_some_and(|managed| core::mem::take(&mut managed.launch_shows));
                    let desk = pixels
                        .managed
                        .as_deref()
                        .is_some_and(|m| m.desk.is_starting());
                    if desk && let Some(managed) = pixels.managed.as_deref_mut() {
                        match slot.filter(|_| !trusted.get() && result.is_ok()) {
                            Some(slot) => {
                                managed.desk.runs(slot, clock_get()?);
                                managed.layout.set_desk(slot);
                            }
                            None => managed.desk.failed(clock_get()?),
                        }
                        // What the user started meanwhile goes on.
                        notification.signal(INPUT_READY)?;
                    }
                    if !trusted.get()
                        && let Some(slot) = slot
                    {
                        let mut process = None;
                        let no_memory = matches!(result, Err(Error::NoMemory));
                        let connection = result.ok().and_then(|app| {
                            let handle = app.gui;
                            (process, badges) = (app.process, app.badges);
                            let extent = pixels.managed.as_ref()?.layout.extent(slot);
                            let connection =
                                Connection::with_extent(handle, slot as u64, extent).ok()?;
                            let bit = endpoint_bit(slot);
                            connection.endpoint.bind(Some((notification, bit))).ok()?;
                            Some((connection, bit))
                        });
                        if connection.is_none()
                            && desk
                            && let Some(managed) = pixels.managed.as_deref_mut()
                        {
                            managed.layout.remove(slot);
                            managed.desk.closed(slot, clock_get()?);
                        }
                        if let Some((mut connection, bit)) = connection {
                            if desk {
                                connection.client.set_desk();
                            }
                            // The app's manifest grants decide what it may
                            // ask for, such as a file pick (ADR-0037).
                            if let Some(managed) = pixels.managed.as_deref_mut()
                                && let Some(app) =
                                    super::apps::APPS.get(managed.launch_app as usize)
                            {
                                if !desk {
                                    managed.desktop.dock_apps[slot] =
                                        Some(managed.launch_app as usize);
                                }
                                managed.app_instances += 1;
                                let identity = super::picker::AppIdentity {
                                    instance: managed.app_instances,
                                    grants: app.grants,
                                    id: app.id,
                                    label: app.label,
                                    place: managed.launch_place,
                                };
                                connection.client.set_app(identity);
                                if opens {
                                    compositor.picker().opened(slot as u64, identity);
                                }
                                if shows {
                                    let started = Some(identity.instance);
                                    compositor.picker().files_started(started);
                                }
                            }
                            pixels.visible[slot] = WindowView::Normal;
                            slots[slot] = Some(connection);
                            if let Some(managed) = pixels.managed.as_deref_mut() {
                                if !desk {
                                    managed.launch_focus.connected(slot);
                                }
                                // Told when the app has ended (DOS-202). A
                                // handle that cannot be bound is dropped:
                                // only the notice is lost.
                                if let Some(process) = process
                                    && libtoren::process_bind(
                                        process.handle(),
                                        Some((notification, APP_ENDED)),
                                    )
                                    .is_ok()
                                {
                                    let (app, number) =
                                        (managed.launch_app as usize, process.handle().raw());
                                    // The services are told what the user has chosen since, or chooses while it runs.
                                    if managed.watch.add(process, app).is_ok()
                                        && let Some(installed) = installed.as_mut()
                                    {
                                        installed.own.starts(app, number, badges, off);
                                        installed.go_on()?;
                                    }
                                }
                            }
                            bits |= bit;
                        } else {
                            if let Some(managed) = pixels.managed.as_mut().filter(|_| !desk) {
                                managed.launch_focus.cancel();
                            }
                            let _ = debug_write("gui-launcher: app start unavailable\n");
                            if no_memory {
                                pixels.say_no_memory(true)?;
                            }
                        }
                    }
                    if opens {
                        // Nothing is left if the app started.
                        compositor.picker().cancel_opening();
                    }
                }
                if bits & WIFI_READY != 0
                    && let Some(wifi) = wifi.as_mut()
                    && let Some(managed) = pixels.managed.as_deref_mut()
                {
                    let now = clock_get()?;
                    wifi.complete(|op, answer| managed.wifi.answered(op, answer, now));
                }
                if bits & VOLUME_READY != 0
                    && let (Some(sound), Some(managed)) =
                        (sound.as_ref(), pixels.managed.as_deref_mut())
                {
                    managed.volume.answered(sound.state());
                }
                if bits & INSTALLED_READY != 0
                    && let Some(installed) = installed.as_mut()
                {
                    match installed.complete() {
                        Some(InstalledDone::List(apps)) => {
                            let has_openers = apps.openers().next().is_some();
                            compositor.picker().set_has_openers(has_openers);
                            pixels.show_installed(
                                apps,
                                installed.waiting_pins(),
                                !trusted.get(),
                            )?;
                            // With its picture, which the shortcut keeps, and when there is a desktop to put it on.
                            if apps.without_icon().is_none()
                                && let Some(app) = apps.for_desktop()
                                && let Some(managed) = pixels.managed.as_deref()
                                && desk_slot(managed, slots).is_some()
                            {
                                installed.put_on_desktop(AppId::new(apps.id(app)))?;
                            }
                            if let Some((Step::Lists, path)) = compositor.picker().opening() {
                                let own = super::apps::opener(path);
                                let next = match own {
                                    // Nothing is asked behind the secure attention view.
                                    _ if trusted.get() => None,
                                    _ if pixels.ask_opener(own)? => Some(Step::Asks),
                                    own => own.map(Step::Start),
                                };
                                if let Some(next) = next {
                                    compositor.picker().set_step(next);
                                } else {
                                    let name = path.rsplit('/').next().unwrap_or_default();
                                    let paint = !trusted.get();
                                    pixels.notify("linux-file-no-app", name, paint)?;
                                    compositor.picker().cancel_opening();
                                }
                            }
                        }
                        Some(InstalledDone::Opener(found)) => {
                            if let Some((Step::Looks, path)) = compositor.picker().opening() {
                                let own = super::apps::opener(path);
                                if let Some(name) = found
                                    && let Some(managed) = pixels.managed.as_deref_mut()
                                    && let Some(commands) = commands.as_ref()
                                {
                                    let picker = compositor.picker();
                                    open_with(commands, managed, picker, installed.called, name)?;
                                } else {
                                    let next = own.map_or(Step::List, Step::Start);
                                    compositor.picker().set_step(next);
                                }
                                // The next pass goes on with it.
                                notification.signal(INPUT_READY)?;
                            }
                        }
                        Some(InstalledDone::OnDesktop(id)) => {
                            if let Some(managed) = pixels.managed.as_deref()
                                && let Some(apps) = managed.menu.as_ref().map(|menu| menu.apps)
                                && let Some(app) = apps.exactly(id.as_str())
                            {
                                let program = Program::Installed(app);
                                let made = put_shortcut(managed, slots, compositor, program, apps);
                                if made.is_err() {
                                    let name = program.name(apps);
                                    pixels.notify("shortcut-not-made", name, !trusted.get())?;
                                }
                            }
                        }
                        Some(InstalledDone::Forgotten) => {}
                        Some(InstalledDone::Rights(id, slot)) => {
                            let managed = pixels.managed.as_deref();
                            let still = managed.is_some_and(|managed| {
                                managed.installed_app(slot).0 == id.as_str()
                            });
                            compositor.picker().request_page(Page {
                                app: PageApp::Installed(id),
                                parent: still.then_some(slot as u64),
                                asks_home: false,
                            });
                            // The next pass opens it.
                            notification.signal(INPUT_READY)?;
                        }
                        Some(InstalledDone::Question(id)) => {
                            let managed = pixels.managed.as_deref();
                            compositor.picker().request_page(Page {
                                app: PageApp::Installed(id),
                                parent: managed.and_then(|managed| managed.window_of(id.as_str())),
                                asks_home: true,
                            });
                            // The next pass opens it.
                            notification.signal(INPUT_READY)?;
                        }
                        Some(InstalledDone::NotChanged(id)) => {
                            let name = pixels.name_of(id);
                            let paint = !trusted.get();
                            pixels.notify("app-rights-not-changed", name.as_str(), paint)?;
                        }
                        Some(InstalledDone::NotPinned(id)) => {
                            let name = pixels.name_of(id);
                            let paint = !trusted.get();
                            pixels.notify("dock-not-pinned", name.as_str(), paint)?;
                        }
                        Some(InstalledDone::Moved(id, kind, is_done)) => {
                            let paint = !trusted.get();
                            pixels.show_moved(&id, kind, is_done, paint)?;
                            if !is_done {
                                let name = pixels.name_of(id);
                                pixels.notify("menu-not-moved", name.as_str(), paint)?;
                            }
                        }
                        Some(InstalledDone::Start(outcome, name)) => {
                            compositor.picker().set_can_start(true);
                            if installed.called.as_str().starts_with(WINDOWS_ID) {
                                // It may install more, which the next list has.
                                compositor.picker().set_has_openers(true);
                            }
                            if let Some(managed) = pixels.managed.as_deref_mut() {
                                managed.started.is_called(installed.called.as_str());
                                let ticket = managed.start_ticket;
                                match outcome {
                                    InstalledOutcome::Started => {}
                                    InstalledOutcome::Preparing => {
                                        managed.start_note.is_first(ticket);
                                    }
                                    _ => {
                                        if outcome != InstalledOutcome::Passed {
                                            managed.start_note.over(ticket);
                                        }
                                        managed.started.ended(ticket);
                                        // Nobody has the file that it was to open.
                                        let app = super::picker::AppIdentity::installed(ticket);
                                        compositor.picker().app_exited(app.instance);
                                    }
                                }
                            }
                            let latest = pixels.managed.as_deref();
                            let latest = latest.map_or("", |managed| managed.started.latest());
                            let latest = AppId::new(latest);
                            if outcome == InstalledOutcome::Passed
                                && let Some(managed) = pixels.managed.as_deref_mut()
                            {
                                let opens = managed.start_opens;
                                let has_window = managed.started.has_window(latest.as_str());
                                let before = managed.started.ran_before();
                                managed.start_note.passed(before.filter(|_| !has_window));
                                match before {
                                    Some(ticket) => managed.launch_focus.installed(ticket),
                                    None => managed.launch_focus.cancel(),
                                }
                                // Many programs show another file in the window that they have. If a new one comes, it
                                // gets the focus then.
                                if opens {
                                    pixels.bring_forward(latest)?;
                                }
                            }
                            let is_shown = outcome == InstalledOutcome::Running
                                && pixels.bring_forward(latest)?;
                            if is_shown && let Some(managed) = pixels.managed.as_deref_mut() {
                                managed.launch_focus.cancel();
                            }
                            // Nothing is asked behind the secure attention view.
                            let is_shown = is_shown
                                || outcome == InstalledOutcome::NoProton
                                    && !trusted.get()
                                    && pixels.ask_proton((installed.called, name))?;
                            let message = super::installed::message(outcome);
                            if let Some(message) = message
                                && !is_shown
                            {
                                if let Some(managed) = pixels.managed.as_deref_mut() {
                                    managed.launch_focus.cancel();
                                }
                                let _ = debug_write("gui-apps: an installed app did not start\n");
                                pixels.notify(message, name.as_str(), !trusted.get())?;
                            }
                        }
                        Some(InstalledDone::Removed(outcome, name)) => {
                            let message = super::installed::removal_message(outcome);
                            pixels.notify(message, name.as_str(), !trusted.get())?;
                            // The menu can be open again.
                            installed.look()?;
                        }
                        None => {}
                    }
                    installed.go_on()?;
                }
                // In the secure attention view the notice is only kept: the
                // repaint on leaving it shows it.
                if bits & APP_ENDED != 0 {
                    pixels.app_ended(!trusted.get(), installed.as_mut())?;
                    if let Some(installed) = installed.as_mut() {
                        installed.go_on()?;
                    }
                }
                if bits & UNLOCK_READY != 0
                    && let Some(display) = pixels.displays.first()
                    && trusted_power.answered(display, trusted.get())?
                {
                    trusted.set(false);
                    left_trusted = core::mem::take(&mut trusted_power.left);
                }
                if core::mem::take(&mut trusted_power.skipped) {
                    let _ = debug_write("gui-desktop: the user's system files are left out\n");
                    let paint = !trusted.get();
                    pixels.show_notice(SKIPPED, "", SKIPPED_NS, paint)?;
                }
                if bits & DRIVERS_READY != 0 {
                    let _ = debug_write("gui-desktop: says that a driver is fetched\n");
                    pixels.show_notice(FETCHES, "", SKIPPED_NS, !trusted.get())?;
                }
                // The releases sent as the view opened end with the Super of
                // Super+Esc, a bare tap to the Apps menu.
                if left_trusted
                    && let Some(menu) = pixels.managed.as_mut().and_then(|m| m.menu.as_mut())
                {
                    menu.dismiss();
                }
                if (bits & THEME_READY != 0 || left_trusted) && !trusted.get() {
                    pixels.follow_scale(slots)?;
                    pixels.sync_dock()?;
                }
                // A new theme repaints everything once. In the secure
                // attention view the repaint on leaving it applies the theme.
                if (bits & THEME_READY != 0 || left_trusted)
                    && !trusted.get()
                    && let Some(display) = pixels.displays.first()
                {
                    let output = display.output();
                    pixels.repaint_managed(Rect(0, 0, output.width, output.height))?;
                    if bits & THEME_READY != 0 {
                        let _ = debug_write("gui-theme: applied\n");
                    }
                }
                if left_trusted {
                    // Calls that arrived behind the view were left waiting,
                    // and their notifications are used up.
                    bits |= !RESERVED;
                    #[cfg(feature = "test-trace")]
                    let _ = debug_write("gui-control-server: secure attention left\n");
                }
                if !trusted.get() {
                    if let Some(managed) = pixels.managed.as_deref() {
                        tell_scale(managed, slots, compositor, &mut window_serial)?;
                    }
                    for slot in 0..slots.len() {
                        let Some(managed) = pixels.managed.as_deref_mut() else {
                            break;
                        };
                        match managed.wishes[slot].take() {
                            None => {}
                            Some(Wish::State(state)) => request_state(
                                managed,
                                slots,
                                compositor,
                                &mut window_serial,
                                slot,
                                state,
                            )?,
                            Some(Wish::Action(WindowAction::Move)) => {
                                // Only if the press was in its content.
                                if managed.pointer.grabbed() == Some(slot)
                                    && managed.layout.grab(slot)
                                    && let Some(connection) = &mut slots[slot]
                                {
                                    connection.client.clear_keys();
                                    managed.pointer.reset();
                                }
                            }
                            Some(Wish::Action(WindowAction::Minimize)) => {
                                let layout = &mut managed.layout;
                                let before = layout.mark();
                                layout.minimize(slot);
                                if !layout.minimized(slot) || before.focus != Some(slot) {
                                    continue;
                                }
                                selected = usize::MAX;
                                managed.pointer.reset();
                                if let Some(connection) = &mut slots[slot] {
                                    connection.client.clear_keys();
                                }
                                pixels.repaint_pointer_damage(before)?;
                                pixels.sync_dock()?;
                            }
                        }
                    }
                }
                // Give clicks and keys priority over a simultaneous hover expiry.
                if let Some(m) = pixels.managed.as_mut()
                    && let Some(menu) = m.menu.as_mut()
                    && menu.hover_deadline().is_some()
                {
                    let button = m.desktop.apps_rect();
                    let output = m.desktop.output();
                    if trusted.get() {
                        menu.cancel_hover();
                    } else if menu.hover_due(clock_get()?, button, output) {
                        let rect = menu.menu_rect(button, output);
                        pixels.repaint_managed(rect)?;
                    }
                }
                // Auto-hide (issue #491): refit maximized windows after the
                // setting changed, then hide or reveal the components.
                if !trusted.get() {
                    refit_windows(slots, compositor, pixels, &mut window_serial)?;
                    let mut components = None;
                    if let Some(managed) = pixels.managed.as_deref_mut() {
                        let menu_open = managed.menu.as_ref().is_some_and(|menu| menu.visible);
                        let maximized = managed.layout.maximized_top();
                        let (rects, deadline) = managed.desktop.sync_autohide(
                            maximized,
                            menu_open,
                            managed.wifi.is_open()
                                || managed.volume.is_open()
                                || managed.popup.is_open(),
                            clock_get()?,
                        );
                        managed.autohide_deadline = deadline;
                        components = rects;
                    }
                    for rect in components.into_iter().flatten() {
                        if rect.2 != 0 && rect.3 != 0 {
                            pixels.repaint_managed(rect)?;
                        }
                    }
                }
                close_unshown(slots, compositor, pixels, !trusted.get())?;
                if !trusted.get() {
                    let now = clock_get()?;
                    // The focus also moves without input: to a started app's
                    // first frame or a dialog, and back from one. The window
                    // that lost it must not wait for the release of a key.
                    if let Some(managed) = pixels.managed.as_deref() {
                        let target = managed.key_target(slots);
                        if target != selected {
                            if let Some(connection) =
                                slots.get_mut(selected).and_then(Option::as_mut)
                            {
                                connection.client.clear_keys();
                            }
                            selected = target;
                        }
                    }
                    for (index, slot) in slots.iter_mut().enumerate() {
                        if let Some(connection) = slot {
                            // Keys go to the selected window (GUI-112).
                            let minimized = pixels
                                .managed
                                .as_ref()
                                .is_some_and(|managed| managed.layout.minimized(index));
                            connection.client.set_activity(index == selected, minimized);
                            connection.client.expire(now);
                            pixels.sync(&connection.client)?;
                            if connection.wait_ready(compositor) {
                                bits |= endpoint_bit(index);
                            }
                        }
                    }
                    raise_wakes(slots, compositor);
                }
                Ok(if trusted.get() { 0 } else { bits & !RESERVED })
            },
            |connection, (compositor, pixels)| {
                if trusted.get() {
                    return Ok(ConnectionStatus::Idle);
                }
                let status = receive(connection, compositor, storage, pixels)?;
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

    /// Wake every app that sleeps on its own notification and has an event
    /// to read (protocol 14). Raising never blocks.
    fn raise_wakes(slots: &[Option<Connection>], compositor: &mut Compositor<OwnedHandle>) {
        for connection in slots.iter().flatten() {
            compositor.wake(&connection.client, |notification, bits| {
                Notification(notification.handle()).signal(bits).is_ok()
            });
        }
    }

    impl Connection {
        fn wait_ready(&self, compositor: &Compositor<OwnedHandle>) -> bool {
            self.waiting.is_some()
                && (self.client.waiting_event() != CompositorEvent::Rejected(Rejection::NoEvent)
                    || compositor.has_pick_result(self.client.id()))
        }
    }

    /// What a new window is for.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum For {
        /// One of Toren's own apps, by launch index.
        App(u32),
        /// A Linux or Windows program.
        Program,
        /// The powerbox's dialog.
        Dialog,
    }

    /// When there are too few slots, so many more are made.
    const MORE_SLOTS: usize = 8;

    /// Whether one of Toren's own apps is to start without the internet. Without the worker nobody can say so, or change it.
    fn is_without_internet(installed: Option<&InstalledWorker>, app: u32) -> bool {
        installed.is_some_and(|installed| installed.own.is_without_internet(app as usize))
    }

    /// The window that the desktop's icons are in.
    fn desk_slot(managed: &Managed, slots: &Connections) -> Option<usize> {
        (0..slots.len()).find(|&slot| managed.layout.is_desk(slot) && slots[slot].is_some())
    }

    /// Have the desktop put a shortcut to this program there.
    fn put_shortcut(
        managed: &Managed,
        slots: &Connections,
        compositor: &mut Compositor<OwnedHandle>,
        program: Program,
        apps: &super::installed::List,
    ) -> Result<(), Error> {
        let desk = desk_slot(managed, slots).ok_or(Error::WouldBlock)?;
        let (name, memory) = super::shortcut::make(program, apps)?;
        compositor
            .give_shortcut(desk as u64, name.as_str(), memory)
            .map_err(|_| Error::WouldBlock)
    }

    /// What a click on the program in the menu does.
    fn start_of(program: Program) -> MenuAction {
        match program {
            Program::Own(app) => MenuAction::Launch {
                index: app as u32,
                place: "",
            },
            Program::Installed(app) => MenuAction::Installed(app, None),
        }
    }

    /// A free slot for a new window, in tables that have room for it. There are as many as the computer has memory for
    /// (ADR-0074). `None`: it has none for one more.
    ///
    /// The terminal pinned in the dock takes slot 0 while it is free. Other apps take the first one after it and all
    /// other windows the last one. A program's window leaves one, so that a system dialog can always open.
    fn free_slot(
        purpose: For,
        slots: &mut Connections,
        compositor: &mut Compositor<OwnedHandle>,
        pixels: &mut NativePixels<'_>,
    ) -> Option<usize> {
        // One that a launch in progress has.
        let reserved = pixels.managed.as_ref()?.launch;
        let is_free =
            |slots: &Connections, slot: usize| slots[slot].is_none() && reserved != Some(slot);
        if purpose == For::App(0) && is_free(slots, 0) {
            return Some(0);
        }
        let kept = usize::from(purpose != For::Dialog);
        let free = (1..slots.len()).filter(|&slot| is_free(slots, slot));
        if free.count() <= kept {
            let count = (slots.len() + MORE_SLOTS).min(super::MOST_WINDOWS);
            let has_room = purpose == For::Dialog || pixels.has_room_for_dialog();
            if count == slots.len()
                || !has_room
                || make_tables(count, compositor, pixels).is_err()
                || slots.make_room(count).is_err()
            {
                return None;
            }
        }
        let mut free = (1..slots.len()).filter(|&slot| is_free(slots, slot));
        match purpose {
            For::App(_) => free.next(),
            For::Program | For::Dialog => free.next_back(),
        }
    }

    /// Have room for this many windows in every table but that of the connections, which comes last: whatever goes
    /// through the windows does so by those or by the layout, and finds them in all others. Without memory there may be
    /// more room in some than in others, which the next try uses.
    fn make_tables(
        windows: usize,
        compositor: &mut Compositor<OwnedHandle>,
        pixels: &mut NativePixels<'_>,
    ) -> Result<(), NoRoom> {
        compositor.make_room(windows)?;
        pixels.drawn.make_room(windows)?;
        pixels
            .visible
            .make_room_with(windows, || WindowView::Normal)?;
        if let Some(store) = pixels.store.as_mut() {
            store.make_room(windows)?;
        }
        match pixels.managed.as_deref_mut() {
            Some(managed) => managed.make_room(windows),
            None => Ok(()),
        }
    }

    /// The two ends of a new window: the compositor's, and the program's. The compositor keeps only the receive side, so
    /// the window closes when the program drops its end.
    fn window_ends() -> Result<(OwnedHandle, OwnedHandle), Error> {
        let root = Endpoint::create()?;
        let receiver = root.handle().derive(rights::RECEIVE, 0)?;
        let sender = root
            .handle()
            .derive(rights::SEND | rights::GRANT, libtoren::flags::TRANSFERABLE)?;
        Ok((receiver, sender))
    }

    /// Close the window that there was no memory to show, as if the user had, and say why: the program would run on with
    /// nothing to be seen of it.
    fn close_unshown(
        slots: &mut Connections,
        compositor: &mut Compositor<OwnedHandle>,
        pixels: &mut NativePixels<'_>,
        paint: bool,
    ) -> Result<(), Error> {
        let managed = pixels.managed.as_deref_mut();
        let Some(slot) = managed.and_then(|managed| managed.unshown.take()) else {
            return Ok(());
        };
        if let Some(connection) = slots[slot].take() {
            let _ = connection.endpoint.bind(None);
            compositor.disconnect(connection.client);
            pixels.show(slot, WindowView::Closed)?;
        }
        pixels.say_no_memory(paint)
    }

    /// Bring maximized windows to the maximized frame after `desktop.autohide` changed.
    fn refit_windows(
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        pixels: &mut NativePixels<'_>,
        window_serial: &mut u64,
    ) -> Result<(), Error> {
        for slot in 0..slots.len() {
            let Some(managed) = pixels.managed.as_deref_mut() else {
                return Ok(());
            };
            if !managed.refit[slot] {
                continue;
            }
            let refit = managed.layout.refit_maximized(slot);
            managed.refit[slot] = refit == Refit::Later;
            match refit {
                Refit::Later | Refit::Done => {}
                Refit::Moved(old) => {
                    // The old frame and the new one.
                    let Rect(x, y, w, h) = Rect(
                        old.origin.0,
                        old.origin.1,
                        old.extent.0,
                        old.extent.1 + TITLE,
                    );
                    let top = managed.layout.origin(slot).map_or(y, |p| p.1.min(y));
                    pixels.repaint_managed(Rect(x, top, w, h + (y - top)))?;
                }
                Refit::Configure(frame) => request_frame(
                    managed,
                    slots,
                    compositor,
                    window_serial,
                    slot,
                    frame,
                    WindowState::Maximized,
                )?,
            }
        }
        Ok(())
    }

    /// The compositor's end of the powerbox link (ADR-0037).
    struct PowerboxLink {
        endpoint: OwnedHandle,
        /// The powerbox's `NEXT`, held until there is a job or a page.
        waiting: Option<ReplyToken>,
        /// Its `WAIT_GONE`, held until an app exits.
        waiting_gone: Option<ReplyToken>,
        /// It has called once: picks are no longer `Unavailable`.
        connected: bool,
    }

    /// The app the `test-powerbox` picks come from: the first manifest app
    /// (the compositor names no app, `tools/check-apps.py`), as instance 1
    /// of a window that does not exist.
    #[cfg(feature = "test-powerbox")]
    fn test_powerbox_app() -> super::picker::AppIdentity {
        let app = super::apps::APPS.get(1).unwrap_or(&super::apps::APPS[0]);
        super::picker::AppIdentity {
            instance: 1,
            grants: super::picker::GRANT_FILES,
            id: app.id,
            label: app.label,
            place: "",
        }
    }

    /// Answer the powerbox's calls, hand it the next job (with a new
    /// trusted dialog window) or exited app when it waits, and take away
    /// dialog windows whose pick ended. Returns the endpoint bits of
    /// dialog windows it opened, so their first calls are served.
    fn serve_powerbox(
        link: &mut Option<PowerboxLink>,
        slots: &mut Connections,
        compositor: &mut Compositor<OwnedHandle>,
        pixels: &mut NativePixels<'_>,
        mut installed: Option<&mut InstalledWorker>,
        notification: Notification,
    ) -> Result<u64, Error> {
        use toren_gui_proto::powerbox::{
            AppInfo, Event, Failure, Job, Request, app_label, encode_answer, encode_app,
            encode_rights,
        };
        while let Some(closing) = compositor.picker().take_closing() {
            let slot = closing.dialog as usize;
            if let Some(connection) = slots.get_mut(slot)
                && connection
                    .as_ref()
                    .is_some_and(|c| c.dialog == Some(closing.serial))
                && let Some(connection) = connection.take()
            {
                let _ = connection.endpoint.bind(None);
                compositor.disconnect(connection.client);
                pixels.show(slot, WindowView::Closed)?;
            }
        }
        let Some(current) = link.as_mut() else {
            return Ok(0);
        };
        // SAFETY: only the compositor's event loop uses this buffer.
        let storage = &raw mut POWERBOX_STORAGE;
        let storage = unsafe { &mut *storage };
        loop {
            let mut message = Message::new(storage)?;
            let mut token =
                match Endpoint(current.endpoint.handle()).recv(&mut message, Deadline::Now) {
                    Ok(token) => token,
                    Err(Error::WouldBlock | Error::TimedOut) => break,
                    Err(_) => {
                        // The powerbox is gone: every open pick ends.
                        let _ = debug_write("gui-control-server: powerbox gone\n");
                        compositor.set_powerbox(false);
                        *link = None;
                        return Ok(0);
                    }
                };
            let mut received = message.caps().map(OwnedHandle::from_received);
            let handle = received.next();
            let extra = received.next();
            drop(received);
            if !current.connected {
                current.connected = true;
                compositor.set_powerbox(true);
                let _ = debug_write("gui-control-server: powerbox connected\n");
                // A pick for an app window that does not exist: the dialog
                // shows without a parent (apps/check-powerbox.py).
                #[cfg(feature = "test-powerbox")]
                {
                    let picker = compositor.picker();
                    picker.stage_texts(&toren_gui_proto::PickTexts::NONE);
                    let app = test_powerbox_app();
                    picker.start(
                        99,
                        app,
                        toren_gui_proto::PickRequest::open_file(false, false),
                    );
                }
            }
            let answer = match Request::decode(message.bytes()) {
                Ok(request)
                    if request.takes_capability() != handle.is_some() || extra.is_some() =>
                {
                    Err(Failure::Malformed)
                }
                Ok(Request::Next) if current.waiting.is_none() => {
                    current.waiting = Some(token);
                    continue;
                }
                Ok(Request::WaitGone) if current.waiting_gone.is_none() => {
                    current.waiting_gone = Some(token);
                    continue;
                }
                Ok(Request::Next | Request::WaitGone) => Err(Failure::Malformed),
                Ok(Request::Rights { id }) => {
                    match installed.as_ref().and_then(|own| own.rights(id)) {
                        Some(rights) => {
                            let mut reply = Message::new(storage)?;
                            let len = encode_rights(rights, reply.buffer_mut());
                            reply.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
                            let _ = token.reply(reply);
                            continue;
                        }
                        None => Err(Failure::Unknown),
                    }
                }
                Ok(Request::App { index }) => {
                    let index = usize::try_from(index).unwrap_or(usize::MAX);
                    let worker = installed.as_deref();
                    let listed = pixels.managed.as_ref();
                    match listed.and_then(|managed| managed.listed(index, worker)) {
                        Some((info, rights)) => {
                            let mut reply = Message::new(storage)?;
                            let len = encode_app(&info, rights, reply.buffer_mut());
                            reply.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
                            let _ = token.reply(reply);
                            continue;
                        }
                        None => Err(Failure::Unknown),
                    }
                }
                Ok(Request::SetRights { id, has }) => {
                    let taken = installed.as_mut().map(|own| own.set_rights(id, has));
                    match taken.transpose()? {
                        Some(true) => Ok(()),
                        _ => Err(Failure::Busy),
                    }
                }
                Ok(Request::Chosen { serial, kind, name }) => match handle {
                    Some(handle) => {
                        #[cfg(feature = "test-powerbox")]
                        {
                            // One write, so that the line never interleaves
                            // with the shell's output (apps/powerbox/check-qemu.py).
                            const HEAD: &[u8] = b"gui-control-server: pick chosen ";
                            let mut line = [0u8; HEAD.len() + 256];
                            let mut end = name.len().min(255);
                            while !name.is_char_boundary(end) {
                                end -= 1;
                            }
                            let name = &name.as_bytes()[..end];
                            line[..HEAD.len()].copy_from_slice(HEAD);
                            line[HEAD.len()..HEAD.len() + name.len()].copy_from_slice(name);
                            line[HEAD.len() + name.len()] = b'\n';
                            let line = &line[..HEAD.len() + name.len() + 1];
                            let _ = debug_write(core::str::from_utf8(line).unwrap_or(""));
                        }
                        compositor.pick_chosen(serial, kind, name, handle)
                    }
                    None => Err(Failure::Malformed),
                },
                Ok(Request::End { serial, reason }) => {
                    let ended = compositor.pick_ended(serial, reason);
                    #[cfg(feature = "test-powerbox")]
                    {
                        let _ = debug_write(match reason {
                            toren_gui_proto::PickEnd::Done => {
                                "gui-control-server: pick ended done\n"
                            }
                            toren_gui_proto::PickEnd::Cancelled => {
                                "gui-control-server: pick ended cancelled\n"
                            }
                            _ => "gui-control-server: pick ended unavailable\n",
                        });
                        // The first pick was an open (the user keeps it);
                        // the second saves; the third asks for the kept
                        // files; then the app's Permissions page opens and
                        // the app exits while it shows.
                        let picker = compositor.picker();
                        let app = test_powerbox_app();
                        if serial == 1 {
                            picker.stage_texts(&toren_gui_proto::PickTexts {
                                name: "new.txt",
                                ..toren_gui_proto::PickTexts::NONE
                            });
                            picker.start(99, app, toren_gui_proto::PickRequest::save_file());
                        } else if serial == 2 {
                            picker.stage_texts(&toren_gui_proto::PickTexts::NONE);
                            picker.start(99, app, toren_gui_proto::PickRequest::recent_files());
                        } else if serial == 3 {
                            picker.request_page(Page {
                                app: PageApp::Own {
                                    id: app.id,
                                    label: app.label,
                                    grants: app.grants,
                                },
                                parent: None,
                                asks_home: false,
                            });
                            picker.app_exited(app.instance);
                        }
                    }
                    ended
                }
                Err(_) => Err(Failure::Malformed),
            };
            let mut reply = Message::new(storage)?;
            let len =
                encode_answer(answer, reply.buffer_mut()).map_err(|_| Error::InvalidArgument)?;
            reply.set_len(len)?;
            let _ = token.reply(reply);
        }
        // An exited app's grants go at once, whatever the powerbox shows.
        if current.waiting_gone.is_some()
            && let Some(app) = compositor.picker().take_gone()
        {
            let mut message = Message::new(storage)?;
            let len = Event::AppGone(app)
                .encode(message.buffer_mut())
                .map_err(|_| Error::InvalidArgument)?;
            message.set_len(len)?;
            if let Some(mut token) = current.waiting_gone.take() {
                let _ = token.reply(message);
            }
        }
        if current.waiting.is_none() {
            return Ok(0);
        }
        // A pick may wait here for a window to close.
        if !compositor.picker().waits() {
            return Ok(0);
        }
        let free = free_slot(For::Dialog, slots, compositor, pixels);
        let picker = compositor.picker();
        let (event_job, page) = match picker.next_undispatched(free.is_some()) {
            Some(job) => (Some(job), None),
            None if free.is_some() => match picker.next_page() {
                Some(page) => (None, Some(page)),
                None => return Ok(0),
            },
            None => return Ok(0),
        };
        let mut message = Message::new(storage)?;
        let window = match &event_job {
            Some(job) => job.request.kind.shows_dialog(),
            None => true,
        };
        // The compositor keeps only the receive side, so the window closes
        // when the powerbox drops its end.
        let ends = match window.then(window_ends).transpose() {
            Ok(ends) => ends,
            Err(_) => {
                if let Some(job) = &event_job {
                    let _ =
                        compositor.pick_ended(job.serial, toren_gui_proto::PickEnd::Unavailable);
                }
                return Ok(0);
            }
        };
        let len = match (&event_job, &page) {
            (Some(job), _) => {
                let texts = compositor
                    .picker()
                    .texts(job.serial)
                    .unwrap_or(toren_gui_proto::PickTexts::NONE);
                let installed = pixels.managed.as_ref().filter(|_| job.id.is_empty());
                let (id, label) = match installed {
                    Some(managed) if job.request.kind == PickKind::OpenInApp => {
                        let document = managed.document.as_ref();
                        let id = document.map_or("", |document| document.id.as_str());
                        managed.named_app(own_id(id))
                    }
                    Some(managed) => managed.installed_app(job.client as usize),
                    None => (job.id, super::i18n::text(job.label)),
                };
                Event::Job(Job {
                    serial: job.serial,
                    app: job.app,
                    request: job.request,
                    texts,
                    info: AppInfo {
                        id,
                        label: app_label(label),
                        grants: job.grants,
                    },
                })
                .encode(message.buffer_mut())
            }
            (None, Some(page)) if page.app == PageApp::All => {
                Event::List.encode(message.buffer_mut())
            }
            (None, Some(page)) => {
                let (id, label, grants) = match (&page.app, pixels.managed.as_ref()) {
                    (PageApp::Own { id, label, grants }, _) => {
                        (*id, super::i18n::text(label), *grants)
                    }
                    (PageApp::Installed(id), Some(managed)) => {
                        let (id, label) = managed.named_app(id.as_str());
                        (id, label, 0)
                    }
                    (PageApp::Installed(_), None) | (PageApp::All, _) => return Ok(0),
                };
                let info = AppInfo {
                    id,
                    label: app_label(label),
                    grants,
                };
                let event = match page.asks_home {
                    true => Event::AskHome(info),
                    false => Event::Page(info),
                };
                event.encode(message.buffer_mut())
            }
            (None, None) => return Ok(0),
        };
        let len = match len {
            Ok(len) => len,
            Err(_) => {
                // An app ID or label the link cannot carry: never shown.
                if let Some(job) = &event_job {
                    let _ =
                        compositor.pick_ended(job.serial, toren_gui_proto::PickEnd::Unavailable);
                }
                return Ok(0);
            }
        };
        message.set_len(len)?;
        if let Some((_, sender)) = &ends {
            message.push_cap(sender.handle())?;
        }
        let sent = current.waiting.take().map(|mut token| token.reply(message));
        let receiver = ends.map(|(receiver, sender)| {
            // The send side moved with the reply.
            core::mem::forget(sender);
            receiver
        });
        if sent != Some(Ok(())) {
            // Never reached the powerbox: the pick cannot be answered.
            if let Some(job) = &event_job {
                let _ = compositor.pick_ended(job.serial, toren_gui_proto::PickEnd::Unavailable);
            }
            return Ok(0);
        }
        let (Some(receiver), Some(slot)) = (receiver, free) else {
            return Ok(0);
        };
        let Some(managed) = pixels.managed.as_deref_mut() else {
            return Ok(0);
        };
        let mut connection =
            Connection::with_extent(receiver, slot as u64, managed.layout.extent(slot))?;
        connection.dialog = event_job.map(|job| job.serial);
        let bit = endpoint_bit(slot);
        connection.endpoint.bind(Some((notification, bit)))?;
        // A pick's dialog is modal for its window; a page for the window
        // whose title bar opened it, or on its own from the Settings menu.
        let parent = match (&event_job, &page) {
            (Some(job), _) => Some(job.client as usize),
            (None, Some(page)) => Some(page.parent.map_or(usize::MAX, |p| p as usize)),
            (None, None) => None,
        };
        managed.layout.set_modal(slot, parent);
        managed.trusted[slot] = true;
        if let Some(store) = pixels.store.as_mut() {
            store.set_system(slot);
        }
        if let Some(job) = &event_job {
            compositor.picker().set_dialog(job.serial, slot as u64);
        }
        pixels.visible[slot] = WindowView::Normal;
        slots[slot] = Some(connection);
        Ok(bit)
    }

    /// The keyboard layout's name for Linux programs.
    fn linux_layout(default: Layout) -> &'static str {
        match super::theme::chosen_layout().unwrap_or(default) {
            Layout::Swedish => "se",
            _ => "us",
        }
    }

    /// The way for one command or app to ask for windows, with its ticket as the badge. `kind`: a bit that the ticket gets.
    fn new_command(
        commands: &OwnedHandle,
        managed: &mut Managed,
        kind: u64,
    ) -> Result<(u64, OwnedHandle), Error> {
        let number = managed.commands.checked_add(1).ok_or(Error::NoMemory)?;
        let ticket = number | kind;
        let own = Endpoint(commands.handle()).mint(
            rights::SEND,
            libtoren::flags::TRANSFERABLE,
            ticket,
        )?;
        managed.commands = number;
        Ok((ticket, own))
    }

    /// A Windows program that is to open a file.
    struct Document {
        id: AppId,
        name: Name,
        /// Of its windows, if it does not run since before.
        ticket: u64,
        windows: OwnedHandle,
    }

    /// Have the Windows program `id` open the file from Files. The powerbox gives it that file, and then it starts, or opens
    /// it if it runs since before.
    fn open_with(
        commands: &OwnedHandle,
        managed: &mut Managed,
        picker: &mut super::picker::Picker,
        id: AppId,
        name: Name,
    ) -> Result<(), Error> {
        let (ticket, windows) = new_command(commands, managed, 0)?;
        // It keeps the file until it has ended.
        let owner = managed.started.running(id.as_str()).unwrap_or(ticket);
        let document = Document {
            id,
            name,
            ticket,
            windows,
        };
        managed.document = picker.open_in_program(owner).then_some(document);
        Ok(())
    }

    /// Its first window gets the focus if the user has just typed the command.
    fn start_command(
        commands: &OwnedHandle,
        managed: &mut Managed,
        read: u64,
    ) -> Result<OwnedHandle, Error> {
        let (ticket, own) = new_command(commands, managed, 0)?;
        // `APPS[0]` is the system terminal.
        let terminal = managed.layout.focus();
        let terminal = terminal.filter(|&slot| managed.desktop.dock_apps[slot] == Some(0));
        managed.launch_focus.command(ticket, terminal, read);
        Ok(own)
    }

    /// Give a new window to each caller on the endpoint `windows` (ADR-0055), or an answer without a
    /// capability if there is no room. Its title says that it is a Linux program's.
    fn open_linux_windows(
        windows: &OwnedHandle,
        commands: Option<&OwnedHandle>,
        slots: &mut Connections,
        pixels: &mut NativePixels<'_>,
        compositor: &mut Compositor<OwnedHandle>,
        notification: Notification,
        paint: bool,
    ) -> Result<(), Error> {
        use toren_gui_proto::windows::{MAX_ENCODED, Request, Screen};
        let mut refused = None;
        loop {
            let Some(managed) = pixels.managed.as_deref_mut() else {
                return Ok(());
            };
            let mut storage = [0; MAX_ENCODED];
            let mut request = Message::new(&mut storage)?;
            let received = Endpoint(windows.handle()).recv(&mut request, Deadline::Now);
            let Ok(mut token) = received else {
                return match refused {
                    Some(ticket) => pixels.say_refused(ticket, paint),
                    None => Ok(()),
                };
            };
            // 0 for a shell's own way to ask.
            let ticket = token.badge().unwrap_or(0);
            for handle in request.caps() {
                drop(OwnedHandle::from_received(handle));
            }
            let request = Request::decode(request.bytes());
            let mut reply = Message::new(&mut storage)?;
            let len = match (request, pixels.displays.first()) {
                (Ok(Request::Screen), Some(display)) => {
                    let output = display.physical_output();
                    let screen = Screen {
                        width: output.width,
                        height: output.height,
                        scale: super::scale::percent(),
                    };
                    screen.encode(reply.buffer_mut())
                }
                (Ok(answered @ (Request::Open | Request::Start { .. })), _) => {
                    answered.encode_answer(reply.buffer_mut())
                }
                // An empty answer.
                _ => Ok(0),
            };
            reply.set_len(len.map_err(|_| Error::InvalidArgument)?)?;
            if let Ok(Request::Start { read }) = request {
                // Only a shell can start a command, never a command itself.
                let own = commands.and_then(|c| start_command(c, managed, read).ok());
                if let Some(own) = &own {
                    reply.push_cap(own.handle())?;
                }
                if token.reply(reply).is_ok() {
                    // It moved with the reply.
                    core::mem::forget(own);
                }
                continue;
            }
            if request == Ok(Request::Ended) && ticket != 0 {
                let app = super::picker::AppIdentity::installed(ticket);
                compositor.picker().app_exited(app.instance);
                managed.started.ended(ticket);
                managed.start_note.ended(ticket, clock_get()?);
            }
            if request == Ok(Request::Home) {
                managed.started.tried_home(ticket);
            }
            if request == Ok(Request::Refused) && ticket != 0 {
                let _ = token.reply(reply);
                refused = Some(ticket);
                continue;
            }
            if request != Ok(Request::Open) {
                let _ = token.reply(reply);
                continue;
            }
            // What cannot be had for one window is that window's trouble alone.
            let slot = free_slot(For::Program, slots, compositor, pixels);
            let Some((slot, (receiver, sender))) = slot.zip(window_ends().ok()) else {
                let _ = token.reply(reply);
                pixels.say_no_memory(paint)?;
                continue;
            };
            reply.push_cap(sender.handle())?;
            if token.reply(reply).is_err() {
                continue;
            }
            // It moved with the reply.
            core::mem::forget(sender);
            let Some(managed) = pixels.managed.as_deref_mut() else {
                return Ok(());
            };
            let extent = managed.layout.extent(slot);
            let mut connection = Connection::with_extent(receiver, slot as u64, extent)?;
            let bit = endpoint_bit(slot);
            connection.endpoint.bind(Some((notification, bit)))?;
            managed.linux[slot] = true;
            managed.started_from[slot] = managed.launch_focus.opened(ticket, slot);
            managed.command_windows.opened(ticket, slot);
            managed.started.opened(ticket, slot);
            if managed.started.app(slot).is_some() {
                let app = super::picker::AppIdentity::installed(ticket);
                connection.client.set_app(app);
            }
            managed.show_picture(slot);
            pixels.visible[slot] = WindowView::Normal;
            slots[slot] = Some(connection);
            // Its first call may have come before that.
            notification.signal(bit)?;
        }
    }

    fn receive(
        connection: &mut Connection,
        compositor: &mut Compositor<OwnedHandle>,
        storage: &mut [u8],
        pixels: &mut NativePixels<'_>,
    ) -> Result<ConnectionStatus, Error> {
        if connection.wait_ready(compositor) {
            let token = connection.waiting.take().ok_or(Error::InvalidArgument)?;
            let token = token.token;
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
                    let _ = pending.token.reply(Message::new(storage)?);
                }
                return Ok(status);
            }
        };
        let decoded = ClientMessage::read_with_attachment(&request).ok();
        // A pick's texts stay in the message (protocol 12); keep them
        // before the reply reuses the buffer.
        if let Some((
            ClientMessage {
                event: ClientEvent::Pick(_),
                ..
            },
            _,
        )) = decoded
        {
            compositor
                .picker()
                .stage_texts(&toren_gui_proto::PickTexts::of(request.bytes()).unwrap_or_default());
        }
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
        #[cfg(feature = "test-latency")]
        if let Some((
            ClientMessage {
                event: ClientEvent::Submit { .. },
                ..
            },
            _,
        )) = decoded
        {
            pixels.meter.submitted(clock_get()?);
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
        // With no place to wait the answer is at once that there is nothing.
        if reply.wait
            && token.capacity() >= toren_gui_proto::MAX_ENCODED
            && let Some(place) = WaitingPlace::take()
        {
            connection.waiting = Some(WaitingCall {
                token,
                _place: place,
            });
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
            if matches!(reply.message.event, CompositorEvent::FileChosen { .. }) {
                let (name, handle) = compositor
                    .chosen(connection.client.id())
                    .ok_or(Error::InvalidArgument)?;
                reply
                    .message
                    .write_with_handle(&mut message, name, handle.handle())
                    .map_err(|_| Error::InvalidArgument)?;
            } else {
                reply
                    .message
                    .write_ipc(&mut message)
                    .map_err(|_| Error::InvalidArgument)?;
            }
        }
        let fits = message.bytes().len() <= token.capacity();
        if !fits {
            message.set_len(0)?;
        }
        #[cfg(feature = "test-latency")]
        if matches!(
            reply.message.event,
            CompositorEvent::KeyInput { pressed: true, .. }
        ) {
            pixels.meter.taken(clock_get()?);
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
                    // A chosen object's capability moved with the reply.
                    if let Some(handle) = compositor.take_delivered_handle() {
                        core::mem::forget(handle);
                    }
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

    /// `tfs-unlock`, `settings-desktop` for what the same password allows besides, and `disk-plan`.
    type UnlockWays = (Handle, [Option<Handle>; 2]);

    struct TrustedPower {
        handle: Option<Handle>,
        view: Controls,
        requested: bool,
        /// A desktop to go back to.
        desktop: bool,
        /// The user left the view: everything must be painted and served again.
        left: bool,
        /// Files may ask here to change system files (ADR-0064 section 3).
        prompt: &'static mut Prompt,
        /// Somebody asks for less protection instead (ADR-0028).
        changes: Changes,
        /// Or the disk manager has a plan (ADR-0078), which comes before the others.
        plan: &'static mut Option<toren_ask::Question>,
        /// The way to the file service, for the managed desktop.
        files: Option<UnlockWorker>,
        /// The view opened again before the last request was answered: ask anew after it.
        ask_again: bool,
        /// What the panel has room for now.
        shows: Question,
        /// The keyboard layout until the user chooses one in Settings.
        layout: Layout,
        /// The system is unlocked, as far as is known.
        unlocked: bool,
        /// When to ask the file service whether it still is.
        next_look: u64,
        /// When to tell the file service that the desktop works; `None` once it knows.
        says_ran: Option<u64>,
        /// Tell the user that their own system files are left out.
        skipped: bool,
        told_skipped: bool,
    }

    /// The desktop works if it has run for this long (ADR-0064 section 5).
    const RAN_NS: u64 = 60_000_000_000;

    /// Files' own "Lock now" shows in the panel after this long at most.
    const UNLOCKED_LOOK_NS: u64 = 2_000_000_000;

    impl TrustedPower {
        fn new(handle: Option<Handle>, desktop: bool) -> Self {
            static mut PROMPT: Prompt = Prompt::new();
            let prompt = &raw mut PROMPT;
            // SAFETY: The sole entry invocation makes one view. The password's buffer lives off
            // the four-page user stack.
            let prompt = unsafe { &mut *prompt };
            static mut PLAN: Option<toren_ask::Question> = None;
            let plan = &raw mut PLAN;
            // SAFETY: as for the prompt.
            let plan = unsafe { &mut *plan };
            Self {
                handle,
                view: Controls::new(desktop),
                requested: false,
                desktop,
                left: false,
                prompt,
                changes: Changes::NONE,
                plan,
                files: None,
                ask_again: false,
                shows: Question::None,
                layout: Layout::default(),
                unlocked: false,
                next_look: 0,
                says_ran: clock_get().ok().map(|now| now.saturating_add(RAN_NS)),
                skipped: false,
                told_skipped: false,
            }
        }

        /// While the system is unlocked, ask now and then whether it still is. Not in the view,
        /// which asks for itself. Also say once that the desktop works.
        fn watch(&mut self, now: u64) {
            if self.says_ran.is_some_and(|at| now >= at)
                && let Some(files) = &mut self.files
                && files.ran().is_ok()
            {
                // Again after as long, should it not get there.
                self.says_ran = Some(now.saturating_add(RAN_NS));
            }
            if self.unlocked
                && now >= self.next_look
                && let Some(files) = &mut self.files
                && files.look().is_ok()
            {
                self.next_look = now.saturating_add(UNLOCKED_LOOK_NS);
            }
        }

        /// The view opens: find out whether Files asks for an unlock.
        fn open(&mut self) {
            self.view = Controls::new(self.desktop);
            self.shows = Question::None;
            self.changes = Changes::NONE;
            *self.plan = None;
            let Some(files) = &mut self.files else { return };
            let layout = super::theme::chosen_layout().unwrap_or(self.layout);
            self.prompt.open(files.checking(), layout);
            self.view.typing = self.prompt.typing();
            self.ask_again = files.busy();
            if !self.ask_again && files.look().is_err() {
                self.prompt.looked(None);
            }
        }

        fn leave(&mut self) {
            self.prompt.close();
            self.left = true;
        }

        /// The worker is done. Returns true when the view closes, because the system is unlocked.
        fn answered(&mut self, display: &Display, shown: bool) -> Result<bool, Error> {
            let Some(files) = &mut self.files else {
                return Ok(false);
            };
            let answer = files.complete();
            match answer {
                Some(UnlockAnswer::Look {
                    unlocked: Some(unlocked),
                    skipped,
                    ..
                }) => {
                    self.unlocked = unlocked;
                    // Said once, not at every look.
                    self.skipped = skipped && !core::mem::replace(&mut self.told_skipped, skipped);
                }
                Some(UnlockAnswer::Unlock(Ok(()))) => self.unlocked = true,
                Some(UnlockAnswer::Ran(true)) => self.says_ran = None,
                _ => {}
            }
            if core::mem::take(&mut self.ask_again) {
                // This was for the view before.
                if shown && files.look().is_err() {
                    self.prompt.looked(None);
                }
                return Ok(false);
            }
            if !shown {
                return Ok(false);
            }
            match answer {
                Some(UnlockAnswer::Look { asks, changes, .. }) => {
                    *self.plan = files.plan();
                    self.changes = match self.plan {
                        Some(_) => Changes::NONE,
                        None => changes,
                    };
                    let most = self.places(display).most_lines() as usize;
                    // All of it is shown, or nothing is asked.
                    let whole = self.plan.as_ref().is_none_or(|plan| {
                        let known = |line| plan_view::line(plan.subject, line).is_some();
                        plan.lines().len() <= most && plan.lines().iter().all(known)
                    });
                    if !whole {
                        *self.plan = None;
                    }
                    #[cfg(feature = "test-menu-trace")]
                    if let Some(plan) = self.plan.as_ref() {
                        for line in plan.lines() {
                            let text = line.text();
                            super::input::trace_line(format_args!(
                                "gui-plan: {} {text}",
                                line.what
                            ));
                        }
                        super::input::trace_line(format_args!("gui-plan: code {}", plan.code()));
                    }
                    let held = self.prompt.looked(asks.filter(|_| whole));
                    if !whole {
                        self.prompt.cannot_ask(plan_view::LONG);
                    }
                    if let Some(action) = held
                        && self.act(action)
                    {
                        return Ok(true);
                    }
                    #[cfg(feature = "test-trace")]
                    if asks.is_some() {
                        let _ = debug_write("gui-control-server: unlock asked\n");
                    }
                }
                Some(
                    UnlockAnswer::Unlock(Ok(()))
                    | UnlockAnswer::Allow(Ok(()))
                    | UnlockAnswer::Plan(Ok(())),
                ) => {
                    self.leave();
                    return Ok(true);
                }
                Some(
                    UnlockAnswer::Unlock(Err(why))
                    | UnlockAnswer::Allow(Err(why))
                    | UnlockAnswer::Plan(Err(why)),
                ) => self.prompt.refused(why),
                Some(UnlockAnswer::Ran(_)) | None => return Ok(false),
            }
            self.repaint_question(display)?;
            Ok(false)
        }

        fn request(&mut self, action: libtoren::PowerAction) {
            if let Some(handle) = self.handle
                && !self.requested
            {
                // Off so soon because the user wants it, not because the desktop failed.
                if let (Some(_), Some(files)) = (self.says_ran, &self.files) {
                    files.ran_now();
                }
                match libtoren::power(handle, action) {
                    Ok(()) => self.requested = true,
                    Err(_) => {
                        let _ = debug_write("gui-control-server: power request failed\n");
                    }
                }
            }
        }

        fn places(&self, display: &Display) -> Places {
            let output = display.output();
            Places::new(output.width, output.height, self.desktop).with_lines(
                match self.plan.as_ref() {
                    Some(plan) => plan.lines().len(),
                    None => self.changes.iter().count(),
                },
            )
        }

        /// Everything in the view but its background, marker and pointer. Trusted surface: fixed
        /// system colours, never the theme (ADR-0028 section 5).
        fn draw(&self, display: &Display) -> Result<(), Error> {
            use super::i18n::text;
            let places = self.places(display);
            let panel = places.panel(self.prompt.question());
            let Rect(x, y, w, _) = panel;
            let line = places::LINE;
            display.on(TRUSTED.background, || {
                display.rounded(panel, places::RADIUS, Some(line), TRUSTED.accent);
                for button in buttons(self.desktop, self.view.unlock) {
                    let colour = match button.action {
                        TrustedAction::Unlock => TRUSTED.accent,
                        _ => TRUSTED.surface_raised,
                    };
                    display.rounded(places.button(button.slot), 8, None, colour);
                }
            });
            // The header fills the panel's round corners, inside the gold.
            let header = Rect(x + line, y + line, w - 2 * line, places::HEADER - line);
            let Rect(left, top, width, height) = header;
            let round = Rect(left, top, width, height + places::RADIUS);
            display.on(TRUSTED.accent, || {
                display.rounded(round, places::RADIUS - line, None, TRUSTED.surface_raised);
            });
            display.fill_rect(
                left,
                top + height,
                width,
                places::RADIUS,
                TRUSTED.background,
            )?;
            display.on(TRUSTED.surface_raised, || {
                display.start_icon(x + places::PADDING, top + (height - 20) / 2, TRUSTED.accent);
                let after = places::PADDING + 28;
                let room = Rect(x + after, top, w - after - places::PADDING, height);
                display.title(room, text("window-trusted-mark"), TRUSTED.text_bright);
            });
            if let Some(Rect(x, y, w, h)) = places.separator() {
                display.fill_rect(x, y, w, h, TRUSTED.surface_raised)?;
            }
            for button in buttons(self.desktop, self.view.unlock) {
                let Rect(x, y, w, h) = places.button(button.slot);
                let label = text(button.label);
                let (ground, ink) = match button.action {
                    TrustedAction::Unlock => (TRUSTED.accent, TRUSTED.background),
                    _ => (TRUSTED.surface_raised, TRUSTED.text_bright),
                };
                let needs = Display::title_width(label).min(w - 16);
                let room = Rect(x + (w - needs) / 2, y, needs, h);
                display.on(ground, || display.title(room, label, ink));
            }
            self.draw_question(display, &places)
        }

        /// What went wrong the last time.
        fn note(&self) -> Option<&'static str> {
            let note = self.prompt.note()?;
            Some(if self.plan.is_some() {
                plan_view::note(note)
            } else if self.changes.is_empty() {
                note
            } else {
                protect_view::note(note)
            })
        }

        fn draw_question(&self, display: &Display, places: &Places) -> Result<(), Error> {
            use super::i18n::text;
            let question = self.prompt.question();
            let title = |id| {
                display.on(TRUSTED.background, || {
                    display.title(places.title(question), text(id), TRUSTED.text_bright);
                });
            };
            let line =
                |Rect(x, y, w, _): Rect, id, colour| display.text_in(x, y, w, text(id), colour);
            if question == Question::Field {
                self.draw_field(display, places.field())?;
            }
            match self.prompt.phase() {
                Phase::Asks(_) if let Some(plan) = self.plan.as_ref() => {
                    self.draw_plan(display, places, plan)?;
                    let (note, colour) = match self.note() {
                        Some(note) => (note, TRUSTED.text_bright),
                        None => ("trusted-plan-hint", TRUSTED.text),
                    };
                    line(places.note(question), note, colour)?;
                }
                Phase::Asks(needs) => {
                    if self.changes.is_empty() {
                        title("trusted-unlock-ask");
                        let what = match needs {
                            Needs::Yes => "trusted-unlock-confirm",
                            Needs::Password => "trusted-unlock-password",
                            // Only a plan has a code, and it is drawn above.
                            Needs::Words | Needs::Code => "trusted-unlock-words",
                        };
                        line(places.detail(question, 0), what, TRUSTED.text)?;
                    } else {
                        title(protect_view::TITLE);
                        for (at, change) in self.changes.iter().enumerate() {
                            let place = places.detail(question, at);
                            line(place, protect_view::line(change), TRUSTED.text_bright)?;
                        }
                    }
                    if let Some(note) = self.note() {
                        line(places.note(question), note, TRUSTED.text_bright)?;
                    } else if !self.changes.is_empty() {
                        line(
                            places.note(question),
                            protect_view::hint(needs),
                            TRUSTED.text,
                        )?;
                    }
                    if needs == Needs::Password && self.prompt.caps_lock() {
                        line(places.caps(), "trusted-unlock-caps", TRUSTED.text)?;
                    }
                }
                Phase::Checking => title("trusted-unlock-checking"),
                Phase::Quiet => {
                    if let Some(note) = self.note() {
                        title(note);
                    }
                }
                Phase::Looking => {}
            }
            Ok(())
        }

        /// All of what will be done, and the code that allows it.
        fn draw_plan(
            &self,
            display: &Display,
            places: &Places,
            plan: &toren_ask::Question,
        ) -> Result<(), Error> {
            use super::i18n::text;
            let question = self.prompt.question();
            let title = text(plan_view::title(plan.subject));
            let room = places.title(question);
            let after = Display::title_width(title) + 8;
            display.on(TRUSTED.background, || {
                display.title(room, title, TRUSTED.text_bright);
                let Rect(x, y, w, h) = room;
                let code = Rect(x + after, y, w.saturating_sub(after), h);
                display.title(code, plan.code(), TRUSTED.accent);
            });
            for (at, line) in plan.lines().iter().enumerate() {
                let Some(verb) = plan_view::line(plan.subject, line).map(text) else {
                    continue;
                };
                let Rect(x, y, w, _) = places.detail(question, at);
                let before = display.text_width(verb) + 8;
                display.text_in(x, y, w, verb, TRUSTED.text)?;
                let (x, w) = (x + before, w.saturating_sub(before));
                let (what, is_cut) = plan_view::cut(line.text(), (w / 8) as usize);
                display.text_in(x, y, w, what, TRUSTED.text_bright)?;
                if is_cut {
                    let used = what.chars().count() as u32 * 8;
                    display.text_in(x + used, y, w - used, "...", TRUSTED.text_bright)?;
                }
            }
            Ok(())
        }

        /// Where the password is typed, and what is typed so far.
        fn draw_field(&self, display: &Display, field: Rect) -> Result<(), Error> {
            const DOT: u32 = 8;
            let Rect(x, y, w, h) = field;
            let shown = self.prompt.shown(((w - 24) / 8) as usize);
            display.on(TRUSTED.background, || {
                display.rounded(field, 8, Some(places::LINE), TRUSTED.accent);
                if let Shown::Dots(count) = shown {
                    // As many as fit; the count tells nobody much, as at startup.
                    for dot in 0..(count as u32).min((w - 24) / (DOT + 4)) {
                        let place = Rect(x + 12 + dot * (DOT + 4), y + (h - DOT) / 2, DOT, DOT);
                        display.shape(place, super::vector::DISC, TRUSTED.text_bright);
                    }
                }
            });
            if let Shown::Text(text) = shown {
                display.text_in(x + 12, y + (h - 16) / 2, w - 24, text, TRUSTED.text_bright)?;
            }
            Ok(())
        }

        /// Draw `area` anew. The first eight rows are the readiness marker's.
        fn repaint(&self, display: &Display, area: Rect) -> Result<(), Error> {
            let output = display.output();
            let Some(area) = area.intersect(Rect(0, 8, output.width, output.height - 8)) else {
                return Ok(());
            };
            display.draw_clipped(area, || {
                let Rect(x, y, w, h) = area;
                display.fill_rect(x, y, w, h, TRUSTED.background)?;
                self.draw(display)?;
                if let Some(Point(x, y)) = self.view.cursor() {
                    display.pointer(x, y, Shape::Arrow, TRUSTED.background, TRUSTED.text_bright);
                }
                Ok(())
            })
        }

        fn repaint_question(&mut self, display: &Display) -> Result<(), Error> {
            self.view.unlock = matches!(self.prompt.phase(), Phase::Asks(_));
            self.view.typing = self.prompt.typing();
            let places = self.places(display);
            let question = self.prompt.question();
            if question == Question::None && self.shows == question {
                // Nobody asks, as the view shows already: drawing it again would only flicker.
                return Ok(());
            }
            let area = if core::mem::replace(&mut self.shows, question) == question {
                places.answers(question)
            } else {
                // The panel changes its size: the largest one covers all.
                places.panel(Question::Field)
            };
            self.repaint(display, area)
        }

        /// Do what the user chose. Returns true when the view closes.
        fn act(&mut self, action: TrustedAction) -> bool {
            match action {
                TrustedAction::Power(action) => {
                    self.request(action);
                    false
                }
                TrustedAction::ResetAppearance => {
                    super::theme::reset();
                    self.leave();
                    true
                }
                TrustedAction::Back => {
                    self.leave();
                    true
                }
                TrustedAction::Unlock => {
                    if let Some(files) = &mut self.files
                        && self.prompt.may_submit()
                    {
                        let typed = self.prompt.password();
                        let sent = match self.plan.as_ref() {
                            Some(plan) => files.allow_plan(plan.number, typed),
                            None => files.unlock(typed, self.changes),
                        };
                        self.prompt.submitted();
                        if sent.is_err() {
                            self.prompt.refused(super::unlock_view::FAILED);
                        }
                    }
                    false
                }
            }
        }

        /// Returns true when the user goes back to the desktop.
        fn input(&mut self, update: Update, display: &Display) -> Result<bool, Error> {
            let output = display.output();
            let old = self.view.cursor();
            let (mut typed, mut answered) = (false, false);
            let update = match update {
                Update::KeyChanged(mut key) => {
                    typed = self.prompt.key(key, true);
                    if key.scancode == KEYPAD_ENTER {
                        key.scancode = ENTER;
                    }
                    Update::KeyChanged(key)
                }
                other => other,
            };
            if let Some(action) = self.view.input(update, output.width, output.height)
                && let Some(action) = self.prompt.shortcut(action)
            {
                if self.act(action) {
                    return Ok(true);
                }
                answered = action == TrustedAction::Unlock;
            }
            if answered || typed && self.shows != Question::Field {
                self.repaint_question(display)?;
            } else if typed {
                self.repaint(display, self.places(display).typed())?;
            }
            let current = self.view.cursor();
            if old != current {
                for Point(x, y) in [old, current].into_iter().flatten() {
                    self.repaint(display, Shape::Arrow.bounds(x, y))?;
                }
            }
            Ok(false)
        }
    }

    #[cfg(feature = "test-settings-desktop")]
    fn verify_desktop_settings_grants(start: &Startup<'_>) -> Result<(), Error> {
        use toren_settings::{Client, ClientError, Key, Status, Theme, Value};

        let client = |name| {
            start
                .capability(name)
                .map(|handle| Client(Endpoint(handle)))
                .ok_or(Error::CapDenied)
        };
        let general = client("settings")?;
        let desktop = client("settings-desktop")?;
        let deadline = Deadline::At(clock_get()?.saturating_add(5_000_000_000));
        let Ok((Value::LayoutLocked(previous), before)) = general.get(Key::LayoutLocked, deadline)
        else {
            return Err(Error::InvalidArgument);
        };
        let new = Value::LayoutLocked(!previous);
        let denied = Err(ClientError::Service(Status::Malformed));
        if general.set(new, deadline) != denied
            || desktop.set(Value::Theme(Theme::HighContrast), deadline) != denied
        {
            return Err(Error::CapDenied);
        }
        let after = desktop
            .set(new, deadline)
            .map_err(|_| Error::InvalidArgument)?;
        if after <= before || general.get(Key::LayoutLocked, deadline) != Ok((new, after)) {
            return Err(Error::InvalidArgument);
        }
        debug_write("gui-settings: endpoint isolation verified\n")?;
        Ok(())
    }

    fn drain_input(
        input: Handle,
        keyboard: &mut Keyboard,
        displays: &[Display],
        trusted: &Cell<bool>,
        trusted_power: &mut TrustedPower,
        mut on_input: impl FnMut(Update, u64) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        drain_batch(
            keyboard,
            |events| input_read(input, events),
            |update, time| {
                match update {
                    Update::Overflow => {
                        let _ = debug_write("gui-control-server: input overflow; keys released\n");
                        return Err(Error::InvalidArgument);
                    }
                    Update::SecureAttention(..) => {
                        if !trusted.replace(true) {
                            trusted_power.open();
                            for display in displays {
                                display.begin_secure_attention()?;
                                if trusted_power.handle.is_some() {
                                    trusted_power.draw(display)?;
                                }
                                display.finish_secure_attention()?;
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
                        trusted_power.prompt.key(key, false);
                        on_input(Update::KeyChanged(key), time)?;
                        #[cfg(feature = "test-trace")]
                        let _ = debug_write("gui-control-server: input key\n");
                    }
                    update if trusted.get() && trusted_power.handle.is_some() => {
                        if let Some(display) = displays.first()
                            && trusted_power.input(update, display)?
                        {
                            trusted.set(false);
                        }
                    }
                    Update::PointerMove { .. }
                    | Update::PointerButton { .. }
                    | Update::PointerOtherButton { .. }
                    | Update::PointerWheel { .. }
                        if !trusted.get() =>
                    {
                        on_input(update, time)?
                    }
                    Update::Ignored
                    | Update::KeyChanged(_)
                    | Update::PointerMove { .. }
                    | Update::PointerButton { .. }
                    | Update::PointerOtherButton { .. }
                    | Update::PointerWheel { .. } => {}
                }
                Ok(())
            },
        )
    }

    const F11_BIT: u8 = 1;
    const ESC_BIT: u8 = 2;
    /// With Super: keep what is on trial (K).
    /// The place that Files is started with to be the desktop itself (`PLACES` in `apps/files`).
    const DESKTOP: &str = "desktop";
    const KEEP_LOOK: u16 = 0x25;
    const ENTER: u16 = 0x1c;
    const SUPER: u16 = 0x15b;
    const OTHER_SUPER: u16 = 0x15c;
    const KEYPAD_ENTER: u16 = 0x11c;
    const SUPER_UP: u16 = 0x148;
    const SUPER_DOWN: u16 = 0x150;
    const SUPER_LEFT: u16 = 0x14b;
    const SUPER_RIGHT: u16 = 0x14d;
    /// The row of the full-screen indicator (ADR-0024): top centre, above everything.
    const INDICATOR_TOP: u32 = 8;
    const INDICATOR_HEIGHT: u32 = 24;

    /// A trusted surface: fixed colours, never the theme, and the name Toren knows the program by,
    /// never the window's title, which the program chooses.
    fn draw_indicator(display: &Display, managed: &Managed, slot: usize) -> Result<(), Error> {
        let template = super::i18n::text(if managed.uses_escape[slot] {
            "window-fullscreen-leave-f11"
        } else {
            "window-fullscreen-leave"
        });
        let name = if managed.linux[slot] {
            "Linux"
        } else {
            managed.desktop.dock_apps[slot]
                .and_then(|app| super::apps::APPS.get(app))
                .map_or("?", |app| super::i18n::text(app.label))
        };
        let mut buffer = [0; super::app_end::TEXT_MAX];
        let text = super::app_end::text(template, name, &mut buffer);
        let screen_width = display.output().width;
        let width = (text.chars().count() as u32 * 8 + 16).min(screen_width);
        let (x, y) = ((screen_width - width) / 2, INDICATOR_TOP);
        display.fill_rect(x, y, width, INDICATOR_HEIGHT, TRUSTED.surface_raised)?;
        display.text_in(x + 8, y + 4, width - 16, text, TRUSTED.text)
    }

    /// The notice that the user's own system files are left out (ADR-0064 section 5).
    const SKIPPED: &str = "system-files-skipped";
    /// A driver is about to be fetched, and nobody was asked (`drivers_worker`).
    const FETCHES: &str = "driver-fetched";
    /// What was chosen when Toren was installed is fetched now, or when there is a network.
    const COMING: &str = "programs-coming";
    /// Longer than the notice of an app: these come while the desktop starts.
    const SKIPPED_NS: u64 = 20_000_000_000;

    /// A notice, as "stopped unexpectedly" (DOS-202): top centre, below the
    /// top bar, above the windows, in theme colours. Its text is kept, so
    /// the notice does not change with the language while it shows.
    struct Notice {
        rect: Rect,
        until: u64,
        /// It says that an app starts, and stays for as long as `StartNote` says that.
        starting: Option<super::start_note::Message>,
        text: [u8; super::app_end::TEXT_MAX],
        len: usize,
    }

    impl Notice {
        /// The screen has another width.
        fn centre(&mut self, screen_width: u32) {
            let Rect(x, _, width, _) = &mut self.rect;
            *width = (*width).min(screen_width);
            *x = (screen_width - *width) / 2;
        }

        /// `template`: the message in the user's language, with a mark for `app` if it names one.
        fn new(template: &str, app: &str, screen_width: u32, top: u32, until: u64) -> Self {
            let mut text = [0; super::app_end::TEXT_MAX];
            let len = super::app_end::text(template, app, &mut text).len();
            let chars = core::str::from_utf8(&text[..len]).map_or(0, |t| t.chars().count());
            let width = (chars as u32 * 8 + 24).min(screen_width);
            Self {
                rect: Rect((screen_width - width) / 2, top + 8, width, 28),
                until,
                starting: None,
                text,
                len,
            }
        }

        fn text(&self) -> &str {
            core::str::from_utf8(&self.text[..self.len]).unwrap_or("")
        }
    }

    /// A trusted surface: system colours and texts, never the theme on trial.
    fn draw_trial(display: &Display, panel: &super::trial_view::Panel) -> Result<(), Error> {
        use core::fmt::Write;
        let Rect(x, y, w, _) = panel.rect;
        super::trusted_paint::frame(display, panel.rect)?;
        let mut line = TextLine {
            bytes: [0; 64],
            len: 0,
        };
        let question = super::i18n::text(panel.question());
        let _ = write!(line, "{question} {} s", panel.seconds);
        // A glyph the font lacks must not stop the compositor.
        let _ = display.text_in(x + 12, y + 12, w - 24, line.as_str(), TRUSTED.text);
        for (rect, _, label) in panel.buttons() {
            super::trusted_paint::button(display, rect, super::i18n::text(label), false)?;
        }
        Ok(())
    }

    /// Where the typing meter shows: the bottom right, clear of the first
    /// terminal window.
    #[cfg(feature = "test-latency")]
    fn meter_rect(output: Output) -> Rect {
        let (width, height) = (432, 24 + 16 * (super::latency::STAGES.len() as u32 + 3));
        Rect(
            output.width.saturating_sub(width + 16),
            output.height.saturating_sub(height + 64),
            width.min(output.width),
            height.min(output.height),
        )
    }

    #[cfg(feature = "test-latency")]
    fn draw_meter(display: &Display, meter: &super::latency::Meter) -> Result<(), Error> {
        use core::fmt::Write;
        let Rect(x, y, w, h) = meter_rect(display.output());
        display.fill_rect(x, y, w, h, TRUSTED.background)?;
        let screen = display.physical_output();
        for row in 0..super::latency::STAGES.len() + 3 {
            let mut line = TextLine {
                bytes: [0; 64],
                len: 0,
            };
            let _ = match row {
                0 => write!(
                    line,
                    "Typing meter: {}x{} {} %, last {} keys",
                    screen.width,
                    screen.height,
                    super::scale::percent(),
                    meter.count()
                ),
                1 => write!(line, "{:<28}{:>9}{:>9}", "milliseconds", "average", "worst"),
                2 => Ok(()),
                _ => {
                    let (mean, worst) = meter.stage(row - 3);
                    write!(
                        line,
                        "{:<28}{:>6}.{:02}{:>6}.{:02}",
                        super::latency::STAGES[row - 3],
                        mean / 1000,
                        mean % 1000 / 10,
                        worst / 1000,
                        worst % 1000 / 10
                    )
                }
            };
            let y = y + 12 + 16 * row as u32;
            let _ = display.text_in(x + 12, y, w - 24, line.as_str(), TRUSTED.text_bright);
        }
        Ok(())
    }

    /// One short line of text. What does not fit is an error, never a cut.
    struct TextLine {
        bytes: [u8; 64],
        len: usize,
    }

    impl TextLine {
        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
        }
    }

    impl core::fmt::Write for TextLine {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            let end = self.len + text.len();
            self.bytes
                .get_mut(self.len..end)
                .ok_or(core::fmt::Error)?
                .copy_from_slice(text.as_bytes());
            self.len = end;
            Ok(())
        }
    }

    fn state_key_bit(scancode: u16) -> Option<u8> {
        match scancode {
            0x57 => Some(F11_BIT),
            0x01 => Some(ESC_BIT),
            _ => None,
        }
    }

    /// Ask the app to take a window state (ADR-0033 section 8). The window
    /// changes when the app's frame in the new size arrives.
    fn request_state(
        managed: &mut Managed,
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        serial: &mut u64,
        slot: usize,
        state: WindowState,
    ) -> Result<(), Error> {
        let Some(frame) = managed.layout.state_frame(slot, state) else {
            return Ok(());
        };
        request_frame(managed, slots, compositor, serial, slot, frame, state)
    }

    /// Configure the window to `frame` in `state`; the layout follows
    /// when the app's frame in that size arrives.
    fn request_frame(
        managed: &mut Managed,
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        serial: &mut u64,
        slot: usize,
        frame: Frame,
        state: WindowState,
    ) -> Result<(), Error> {
        let Some(connection) = slots.get_mut(slot).and_then(Option::as_mut) else {
            return Ok(());
        };
        if connection.client.prompt() {
            return Ok(());
        }
        managed.uses_escape[slot] = connection.client.uses_escape();
        *serial = serial.checked_add(1).ok_or(Error::InvalidArgument)?;
        let Point(width, height) = frame.extent;
        let (width, height) = (super::scale::buffer(width), super::scale::buffer(height));
        if compositor.configure(
            &mut connection.client,
            *serial,
            Damage {
                width,
                height,
                ..DAMAGE
            },
            state,
        ) {
            managed.layout.pending_resize(slot, frame, state);
            if state == WindowState::Fullscreen {
                managed.fullscreen_note.show(clock_get()?);
            }
        }
        Ok(())
    }

    /// Ask every window drawn for another scale or resolution to draw for the one in use, at the size
    /// that the layout has already. One that cannot be asked yet is asked in a later pass.
    fn tell_scale(
        managed: &Managed,
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        serial: &mut u64,
    ) -> Result<(), Error> {
        for (slot, connection) in slots.iter_mut().enumerate() {
            let Some(client) = connection.as_mut().map(|connection| &mut connection.client) else {
                continue;
            };
            if !client.outdated() || client.prompt() {
                continue;
            }
            let next = serial.checked_add(1).ok_or(Error::InvalidArgument)?;
            let Point(width, height) = managed.layout.extent(slot);
            let area = Damage {
                width: super::scale::buffer(width),
                height: super::scale::buffer(height),
                ..DAMAGE
            };
            if compositor.configure(client, next, area, managed.layout.state(slot)) {
                *serial = next;
            }
        }
        Ok(())
    }

    fn window_key(
        slots: &mut [Option<Connection>],
        compositor: &mut Compositor<OwnedHandle>,
        selected: &mut usize,
        serial: &mut u64,
        (key, held): (KeyEvent, bool),
        visible: &[WindowView],
        answered: &mut Option<usize>,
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
                && !held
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
            if visible[*selected] == WindowView::Prompt && *answered != Some(*selected) {
                *answered = Some(*selected);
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

    // Keep connection state and the ABI-sized message off the four-page
    // user stack, alongside the framebuffer staging state.
    static mut CONNECTIONS: Connections = Slots::new();
    static mut RECEIVE_STORAGE: [u8; libtoren::wire::MAX_MESSAGE] =
        [0; libtoren::wire::MAX_MESSAGE];
    /// For the windows of the test compositors only.
    static mut WINDOWS: [[u8; BYTES]; 8] = [[0; BYTES]; 8];

    static mut COMPOSITOR: Compositor<OwnedHandle> = Compositor::new(DAMAGE);
    static mut SNAPSHOT: [u8; BYTES] = [0; BYTES];
    static mut MANAGED: Option<Managed> = None;
    static mut POWERBOX_STORAGE: [u8; toren_gui_proto::powerbox::MAX_ENCODED] =
        [0; toren_gui_proto::powerbox::MAX_ENCODED];

    const TITLE_INTERVAL_NS: u64 = 250_000_000;

    struct Managed {
        layout: Placement,
        /// The pointer's place and shape on screen.
        drawn_pointer: Option<(Point, Shape)>,
        desktop: super::desktop::Desktop,
        titles: Slots<Option<Title>>,
        /// What each window wants the pointer to look like over its content.
        shapes: Slots<PointerShape>,
        pending_titles: Slots<Option<Title>>,
        title_after: Slots<u64>,
        menu: Option<Menu>,
        /// The focus the app the user started last gets with its first frame.
        launch_focus: LaunchFocus,
        /// What the desktop says while an installed app starts.
        start_note: super::start_note::StartNote,
        /// The user has heard that programs are still to be fetched.
        told_coming: bool,
        /// Which windows are of installed apps.
        started: super::installed::Started,
        /// The program that the menu asks about Proton for, or asked last: its id and its name.
        without_proton: Option<(AppId, Name)>,
        /// The ticket of the latest start.
        start_ticket: u64,
        /// It was to open a file.
        start_opens: bool,
        /// The Windows program that is to open a file, until the powerbox has given that.
        document: Option<Document>,
        /// The terminal window, or the window of the same command, that gets
        /// the focus back when the window of a Linux program closes that got
        /// it from there.
        started_from: Slots<Option<usize>>,
        /// Which command the windows of Linux programs are of.
        command_windows: CommandWindows,
        /// Commands of terminal windows so far, each with its own ticket.
        commands: u64,
        /// The slot reserved for the launch in progress.
        launch: Option<usize>,
        /// The app to start by itself (index into `apps::APPS`).
        first: Option<u32>,
        /// The app (index into `apps::APPS`) of the launch in progress.
        launch_app: u32,
        /// The place in the home the pending launch is for, or empty.
        launch_place: &'static str,
        /// It starts for a file from Files (`Picker::opening`).
        launch_opens: bool,
        /// It is Files, for a folder that an app shows ([`Picker::wants_files`](super::picker::Picker::wants_files)).
        launch_shows: bool,
        /// Files as the desktop itself.
        desk: super::desk::Desk,
        /// What the user started while that did.
        queued: Option<(u32, &'static str)>,
        /// Apps launched so far: names each running app to the powerbox
        /// (ADR-0037), never reused in a session.
        app_instances: u64,
        /// Launched apps, to tell when one crashed (DOS-202).
        watch: super::app_end::Watch<OwnedHandle>,
        /// The "stopped unexpectedly" notice: its place, text and end.
        notice: Option<Notice>,
        /// "Keep this look?" while a theme or a scale is on trial (ADR-0043).
        trial: Option<super::trial_view::Panel>,
        pointer: super::pointer::Route,
        /// Keeps presses from a trusted dialog that just came to the front.
        guard: super::dialog_guard::DialogGuard,
        /// What apps asked for their windows, applied in the next pass.
        wishes: Slots<Option<Wish>>,
        /// When the full-screen indicator shows.
        fullscreen_note: super::fullscreen_note::Note,
        /// F11 and Esc presses the compositor used: their releases stay too.
        swallowed: u8,
        /// Per window: its app handles Esc, so only F11 leaves full screen.
        uses_escape: Slots<bool>,
        /// Maximized windows to bring to the maximized frame after
        /// `desktop.autohide` changed.
        refit: Slots<bool>,
        /// A pointer resting on an edge reveals its components then.
        autohide_deadline: Option<u64>,
        /// Trusted windows (the powerbox's dialogs, ADR-0037): their title
        /// bar has the trusted marker no app can draw.
        trusted: Slots<bool>,
        /// The screen was last composed dark behind a system dialog.
        veiled: bool,
        /// Windows of Linux programs (ADR-0055): their title says so.
        linux: Slots<bool>,
        /// A window that there was no memory to show the first frame of.
        unshown: Option<usize>,
        /// The networks under the tray's network icon.
        wifi: WifiPanel,
        /// Where it is on screen.
        wifi_drawn: Option<Rect>,
        /// The menu of an entry in the dock, and where that is on screen.
        popup: Popup,
        popup_drawn: Option<Rect>,
        /// The volume under the loudspeaker, and where that is on screen.
        volume: VolumePanel,
        volume_drawn: Option<Rect>,
    }

    /// What the installed app is called.
    fn app_name<'a>(apps: Option<&'a super::installed::List>, id: &'a str) -> &'a str {
        // One that was removed runs on, but is not in the menu any more. A Windows program without an installer never was: it
        // is called as its file was.
        let name = apps.and_then(|apps| Some(apps.name(apps.find(id)?)));
        let own = id.strip_prefix(toren_gui_proto::installed::WINDOWS);
        name.or(own).unwrap_or(id)
    }

    impl Managed {
        /// The layout is last, as `make_tables` says, and the desktop's tables after those that they are filled from.
        fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
            self.titles.make_room(windows)?;
            self.shapes.make_room(windows)?;
            self.pending_titles.make_room(windows)?;
            self.title_after.make_room(windows)?;
            self.started_from.make_room(windows)?;
            self.wishes.make_room(windows)?;
            self.uses_escape.make_room(windows)?;
            self.refit.make_room(windows)?;
            self.trusted.make_room(windows)?;
            self.linux.make_room(windows)?;
            self.guard.make_room(windows)?;
            self.command_windows.make_room(windows)?;
            self.launch_focus.make_room(windows)?;
            self.started.make_room(windows)?;
            self.desktop.make_room(windows)?;
            self.layout.make_room(windows)
        }

        /// The topmost window of the app with this launch index, or the slot
        /// where it is starting.
        fn running(&self, app: usize) -> Option<usize> {
            let mut order = self.layout.order().iter().rev().copied();
            order.find(|&slot| self.desktop.dock_apps[slot] == Some(app))
        }

        /// The topmost window of the installed app `id`.
        fn window_of(&self, id: &str) -> Option<u64> {
            let mut order = self.layout.order().iter().rev();
            order
                .find(|slot| self.started.app(**slot) == Some(id))
                .map(|slot| *slot as u64)
        }

        /// The id and the name of the installed app that the window is of.
        fn installed_app(&self, slot: usize) -> (&str, &str) {
            // The dot is what tells them from Toren's own apps, for the powerbox.
            let id = self.started.app(slot).filter(|id| id.contains('.'));
            self.named_app(id.unwrap_or_default())
        }

        fn named_app<'a>(&'a self, id: &'a str) -> (&'a str, &'a str) {
            (id, app_name(self.menu.as_ref().map(|menu| menu.apps), id))
        }

        /// An app for the list of what all may do, and its rights: Toren's own first, but not the terminal, which is a part of the system.
        fn listed<'a>(
            &'a self,
            index: usize,
            worker: Option<&InstalledWorker>,
        ) -> Option<(toren_gui_proto::powerbox::AppInfo<'a>, [u8; 2])> {
            use toren_gui_proto::powerbox::{AppInfo, app_label};
            let own = &super::apps::APPS[1..];
            if let Some(app) = own.get(index) {
                let info = AppInfo {
                    id: app.id,
                    label: app_label(super::i18n::text(app.label)),
                    grants: app.grants,
                };
                let rights = worker.and_then(|worker| worker.rights(app.id));
                return Some((info, rights.unwrap_or_default()));
            }
            let apps = self.menu.as_ref()?.apps;
            let info = |id| AppInfo {
                id,
                label: app_label(self.named_app(id).1),
                grants: 0,
            };
            // The link cannot carry another one.
            let all = apps.owners().map(|app| info(own_id(apps.id(app))));
            let info = all.filter(AppInfo::valid).nth(index - own.len())?;
            let id = info.id;
            // Nobody knows: then there is nothing to choose.
            let rights = worker.and_then(|worker| worker.rights(id));
            Some((info, rights.unwrap_or_default()))
        }

        /// Give the windows of installed apps their icons in the dock. True: some got one.
        fn show_pictures(&mut self) -> bool {
            let mut new = false;
            self.desktop.forget_dock_press();
            for slot in 0..self.desktop.dock_pictures.len() {
                new |= self.show_picture(slot);
            }
            new
        }

        /// The same for one window.
        fn show_picture(&mut self, slot: usize) -> bool {
            use super::installed::Icon;
            let Some(menu) = self.menu.as_ref() else {
                return false;
            };
            let app = self.started.app(slot).and_then(|id| menu.apps.find(id));
            self.desktop.dock_installed[slot] = app.and_then(|app| u16::try_from(app).ok());
            // One that is removed keeps its icon as long as it runs.
            let Some(Icon::At(number)) = app.map(|app| menu.apps.icon(app)) else {
                return false;
            };
            self.desktop.dock_pictures[slot].replace(number) != Some(number)
        }

        /// The right button, which opens the menu of an entry in the dock. `false`: it is not for that.
        fn right_button(&mut self, down: bool) -> bool {
            let was_open = down && self.popup.is_open();
            if down {
                self.popup.close();
            }
            // What covers the dock takes the click.
            let covered = self.layout.fullscreen_top().is_some() || self.front_dialog().is_some();
            if down && (covered || self.wifi.is_open() || self.volume.is_open()) {
                return was_open;
            }
            let cursor = self.layout.cursor();
            let (taken, entry) = self.desktop.right_button(cursor, down);
            if let Some(entry) = entry.filter(|_| !covered) {
                let about = self.about_entry(entry);
                self.popup.open(cursor, about);
            }
            taken || was_open
        }

        fn about_entry(&self, entry: Entry) -> About {
            let program = match entry {
                Entry::App(app) => Some(Program::Own(app)),
                Entry::Installed(app) => Some(Program::Installed(app)),
                Entry::Window(slot) | Entry::Group(slot) => {
                    let own = self.desktop.dock_apps[slot].map(Program::Own);
                    let installed = self.desktop.dock_installed[slot];
                    own.or(installed.map(|app| Program::Installed(app.into())))
                }
            };
            // The window that installs Toren has a place of its own, and cannot be there.
            let setup = super::apps::setup().map(|app| Program::Own(app as usize));
            let program = program.filter(|program| Some(*program) != setup);
            let menu = self.menu.as_ref();
            let known = menu.zip(program);
            About {
                id: known.map_or(AppId::EMPTY, |(menu, own)| AppId::new(own.id(menu.apps))),
                window: match entry {
                    Entry::Window(slot) | Entry::Group(slot) => Some(slot),
                    _ => None,
                },
                several: matches!(entry, Entry::Group(_)),
                pinned: known.is_some_and(|(menu, own)| menu.is_pinned(own)),
            }
        }

        /// Another button than the left is pressed on the desktop itself, with nothing above it there.
        fn press_desk(&mut self) -> bool {
            let menu_open = self.popup.is_open()
                || self.menu.as_ref().is_some_and(|menu| menu.visible)
                || self.wifi.is_open()
                || self.volume.is_open();
            !menu_open && self.front_dialog().is_none() && self.layout.press_desk()
        }

        /// The program with exactly this id.
        fn program(&self, id: &AppId) -> Option<Program> {
            let own = super::apps::APPS.iter();
            let own = own.map(|app| app.id).position(|own| own == id.as_str());
            let installed = || self.menu.as_ref()?.apps.exactly(id.as_str());
            let own = own.map(Program::Own);
            own.or_else(|| installed().map(Program::Installed))
        }

        /// `gui-dock: <x> <y> <what>` for each entry, with where to click it, and `gui-dock-end` (`apps/menu-groups.py`).
        #[cfg(feature = "test-menu-trace")]
        fn trace_dock(&mut self) {
            use super::input::trace_line;
            if !core::mem::take(&mut self.desktop.dock_changed) {
                return;
            }
            for (entry, Point(x, y)) in self.desktop.dock_entries() {
                let about = self.about_entry(entry);
                let what = match about.window {
                    Some(_) => "window",
                    None => "app",
                };
                trace_line(format_args!(
                    "gui-dock: {x} {y} {what} {}",
                    about.id.as_str()
                ));
            }
            trace_line(format_args!("gui-dock-end"));
        }

        fn open_window(&mut self, slot: usize) {
            if self.linux[slot] {
                // Windows of one command open over each other, not beside.
                let focus = self.layout.focus();
                let beside = focus.is_none_or(|focus| focus == slot || !self.linux[focus]);
                let others = self.linux.iter().filter(|linux| **linux).count() - 1;
                self.layout.open_unfocused(slot, others, beside);
            } else {
                self.layout.open(slot);
            }
        }

        /// Change `desktop.autohide` (issue #491): the maximized area follows
        /// and every maximized window is refitted to it once.
        fn set_autohide(&mut self, mode: AutoHideMode) {
            self.desktop.set_autohide(mode);
            let on = mode == AutoHideMode::Maximized;
            if let Some(menu) = self.menu.as_mut() {
                menu.autohide = on;
            }
            if self.layout.set_autohide(on) {
                for &slot in self.layout.order() {
                    self.refit[slot] = self.layout.state(slot) == WindowState::Maximized;
                }
            }
            let _ = debug_write(if on {
                "gui-desktop: autohide maximized\n"
            } else {
                "gui-desktop: autohide off\n"
            });
        }

        /// `gui-wifi: <the icon's x> <y> <sign> <page> <state> <note>`, then a line for each row and button that shows, with
        /// where to click it (`tests/driver_vm_wifi_panel.py`). Never a password.
        #[cfg(feature = "test-menu-trace")]
        fn trace_wifi(&self, place: Option<Rect>) {
            use super::input::trace_line;
            use super::wifi_view::Page;
            let Rect(x, y, ..) = self.desktop.rect(TrayId);
            let Rect(x, y, ..) = super::tray::rect(1, x, y).unwrap_or(Rect(0, 0, 0, 0));
            let page = match (place, self.wifi.page()) {
                (None, _) => "closed",
                (_, Page::Nothing) => "nothing",
                (_, Page::List) => "list",
                (_, Page::Password) => "password",
            };
            let (sign, note) = (self.wifi.sign(), self.wifi.note().unwrap_or("-"));
            let state = self.wifi.state().0;
            trace_line(format_args!(
                "gui-wifi: {} {} {sign:?} {page} {state} {note}",
                x + 8,
                y + 8
            ));
            let rows = place.into_iter().flat_map(|place| self.wifi.rows(place));
            for (_, Rect(x, y, w, h), network) in rows {
                let mut name = [0; 32];
                let (x, y) = (x + w / 2, y + h / 2);
                let label = network.label().unwrap_or("-");
                let name = network.name.show(&mut name);
                trace_line(format_args!("gui-wifi-row: {x} {y} {label} {name}"));
            }
            let buttons = place.into_iter().flat_map(|place| self.wifi.buttons(place));
            for (Rect(x, y, w, h), _, label) in buttons {
                let (x, y) = (x + w / 2, y + h / 2);
                trace_line(format_args!("gui-wifi-button: {x} {y} {label}"));
            }
            trace_line(format_args!("gui-wifi-end"));
        }

        /// Where the Wi-Fi panel is, if it is open.
        fn wifi_place(&mut self) -> Option<Rect> {
            self.wifi
                .place(self.desktop.rect(TrayId), self.desktop.output())
        }

        fn volume_place(&self) -> Option<Rect> {
            self.volume
                .place(self.desktop.rect(TrayId), self.desktop.output())
        }

        /// `gui-volume: <the icon's x> <y> <sign> <percent> <the slider's left> <right> <y> <the button's x> <y>`: zeros for what
        /// does not show (`tests/sound_panel.py`).
        #[cfg(feature = "test-menu-trace")]
        fn trace_volume(&self, place: Option<Rect>) {
            let Rect(x, y, ..) = self.desktop.rect(TrayId);
            let Rect(x, y, ..) = super::tray::rect(2, x, y).unwrap_or(Rect(0, 0, 0, 0));
            let nowhere = Rect(0, 0, 0, 0);
            let slider = place.and_then(|place| self.volume.slider(place));
            let Rect(left, top, width, height) = slider.map_or(nowhere, |slider| slider.0);
            let switch = place.and_then(|place| self.volume.switch(place));
            let Rect(bx, by, bw, bh) = switch.map_or(nowhere, |switch| switch.0);
            super::input::trace_line(format_args!(
                "gui-volume: {} {} {:?} {} {left} {} {} {} {}",
                x + 8,
                y + 8,
                self.volume.sign(),
                self.volume.volume().map_or(0, |volume| volume.percent),
                left + width,
                top + height / 2,
                bx + bw / 2,
                by + bh / 2
            ));
        }

        fn title_hover(&self) -> Option<(usize, u32, Rect)> {
            let hover = self.layout.title_hover()?;
            if self.menu.as_ref().is_some_and(|menu| menu.visible)
                || self.wifi.is_open()
                || self.volume.is_open()
                || self.popup.is_open()
                || (self.desktop.covers(self.layout.cursor()) && !self.on_dialog())
            {
                return None;
            }
            Some(hover)
        }

        fn button_state(&self) -> Option<(bool, bool, bool)> {
            Some(
                self.menu
                    .as_ref()?
                    .button_state(self.layout.cursor(), self.desktop.apps_rect()),
            )
        }

        /// The slot that hears the keys now; `usize::MAX` for none.
        fn key_target(&self, slots: &[Option<Connection>]) -> usize {
            self.launch_focus
                .key_target(self.layout.focus())
                .filter(|&slot| slots.get(slot).is_some_and(Option::is_some))
                .unwrap_or(usize::MAX)
        }

        /// The system dialog that has the focus. Everything else on the
        /// screen is dark then (ADR-0070), and lies below it.
        fn front_dialog(&self) -> Option<usize> {
            self.layout.focus().filter(|&slot| self.trusted[slot])
        }

        /// The Wi-Fi panel asks for a password: it is a system dialog then.
        fn wifi_asks(&self) -> bool {
            self.wifi.is_open() && self.wifi.page() == super::wifi_view::Page::Password
        }

        /// The pointer is on the system dialog in front, so no desktop
        /// component takes the press: they are drawn below it.
        fn on_dialog(&self) -> bool {
            let Point(x, y) = self.layout.cursor();
            self.front_dialog()
                .and_then(|slot| self.layout.outer(slot))
                .is_some_and(|(left, top, width, height)| {
                    (left..left + width).contains(&x) && (top..top + height).contains(&y)
                })
        }

        /// Note which trusted window is in front, if one is. Called in every
        /// pass, so the wait starts when the dialog comes to the front.
        fn watch_front(&mut self, secure_attention: bool) -> Result<(), Error> {
            let front = self.front_dialog().filter(|_| !secure_attention);
            self.guard.focused(front, clock_get()?);
            Ok(())
        }

        /// Whether a press made at `time` came too soon for the trusted
        /// dialog in front (GUI-171). Releases always pass.
        fn holds_press(&mut self, time: u64) -> Result<bool, Error> {
            // The focus may have moved earlier in the same batch of input.
            self.watch_front(false)?;
            let holds = self.guard.holds(time);
            #[cfg(feature = "test-powerbox")]
            if holds {
                let _ = debug_write("gui-control-server: press held from a new dialog\n");
            }
            Ok(holds)
        }

        /// Route one pointer input to the window that should hear it
        /// (protocol version 9, see pointer.rs).
        fn route_pointer(
            &mut self,
            slots: &mut [Option<Connection>],
            drawn: &[Drawn],
            route: impl FnOnce(&mut super::pointer::Route, Option<At>, Option<At>) -> Deliveries,
        ) {
            let focus = self.layout.focus();
            // Focus moved since the last event (keyboard switch, minimize,
            // close): the old window's queue was cleared, which told it.
            if self
                .pointer
                .grabbed()
                .is_some_and(|slot| Some(slot) != focus)
            {
                self.pointer.reset();
            }
            let at = |slot: usize| self.layout.relative(slot).map(|(x, y)| At { slot, x, y });
            let under = self.content_under().and_then(at);
            let grabbed = self.pointer.grabbed().and_then(at);
            for (target, event) in route(&mut self.pointer, under, grabbed)
                .into_iter()
                .flatten()
            {
                if let Some(connection) = slots.get_mut(target.slot).and_then(Option::as_mut) {
                    let place = (target.x, target.y);
                    let (x, y) = drawn[target.slot].pointer(place, self.layout.extent(target.slot));
                    connection.client.pointer(x, y, event);
                }
            }
        }

        /// The window whose content hears the pointer where it is.
        fn content_under(&self) -> Option<usize> {
            let menu_open = self.wifi.is_open()
                || self.volume.is_open()
                || self.popup.is_open()
                || self.menu.as_ref().is_some_and(|menu| menu.visible);
            self.layout.content_under().filter(|_| !menu_open)
        }

        /// Desktop component rects whose move needs a repaint, including
        /// the Apps menu, which follows its button.
        fn component_rects(&self) -> [Rect; 7] {
            let apps = self.desktop.apps_rect();
            let menu = self
                .menu
                .as_ref()
                .filter(|menu| menu.visible)
                .map_or(Rect(0, 0, 0, 0), |menu| {
                    menu.menu_rect(apps, self.desktop.output())
                });
            let [a, b, c, d, e, f] = self.desktop.rects();
            [a, b, c, d, e, f, menu]
        }

        /// What a menu is drawn on. Returns the colour of its lines.
        fn paint_menu_panel(
            desktop: &super::desktop::Desktop,
            display: &Display,
            Rect(x, y, w, h): Rect,
            radius: u32,
        ) -> Result<[u8; 3], Error> {
            let colours = palette();
            let light = core::array::from_fn(|i| {
                ((u16::from(colours.surface_raised[i]) * 3 + u16::from(colours.text_bright[i])) / 4)
                    as u8
            });
            // Keep the unrounded centre a single glass blit.
            for depth in 0..radius {
                let inset = super::window_style::inset(radius, depth);
                for line in [y + depth, y + h - 1 - depth] {
                    desktop.panel(
                        display,
                        Rect(x + inset, line, w - 2 * inset, 1),
                        super::desktop::MENU,
                        colours.surface_raised,
                    )?;
                }
            }
            if h > 2 * radius {
                desktop.panel(
                    display,
                    Rect(x, y + radius, w, h - 2 * radius),
                    super::desktop::MENU,
                    colours.surface_raised,
                )?;
            }
            if h == 0 {
                return Ok(light);
            }
            let inset = super::window_style::inset(radius, 0);
            display.fill_rect(x + inset, y, w - 2 * inset, 1, light)?;
            Ok(light)
        }

        /// The menu of an entry in the dock.
        fn paint_popup(&self, display: &Display, place: Rect) -> Result<(), Error> {
            use super::launcher::ROW_HEIGHT;
            let Rect(x, y, width, height) = place;
            let colours = palette();
            let radius = u32::from(super::theme::style().corner_radius).min(height / 2);
            Self::paint_menu_panel(&self.desktop, display, place, radius)?;
            let id = self.popup.about().map_or(AppId::EMPTY, |about| about.id);
            let apps = self.menu.as_ref().map(|menu| menu.apps);
            let program = self.program(&id).zip(apps);
            for (at, (row, selected, pressed)) in self.popup.rows().enumerate() {
                let top = y + at as u32 * ROW_HEIGHT;
                let colour = match selected {
                    true => colours.text_bright,
                    false => colours.text,
                };
                if selected {
                    let fill = match pressed {
                        true => colours.background,
                        false => colours.surface,
                    };
                    for line in 0..20 {
                        let pad = super::window_style::inset(radius.min(6), line.min(19 - line));
                        let row = Rect(x + 4 + pad, top + 2 + line, width - 8 - 2 * pad, 1);
                        display.fill_rect(row.0, row.1, row.2, row.3, fill)?;
                    }
                    let mark = if pressed { 4 } else { 3 };
                    display.fill_rect(x + 4, top + 4, mark, 16, colours.accent)?;
                }
                let label = match row {
                    PopupRow::Text(label) => super::i18n::text(label),
                    PopupRow::Program => {
                        if let Some((program, apps)) = program {
                            Self::paint_icon(display, program.icon(apps), x + 10, top + 2, colour);
                        }
                        program.map_or("", |(program, apps)| program.name(apps))
                    }
                };
                // A letter that the font lacks must not stop the compositor.
                let _ = display.text_in(x + 38, top + 4, width - 46, label, colour);
            }
            Ok(())
        }

        /// A program's icon in a menu.
        fn paint_icon(
            display: &Display,
            icon: super::installed::Icon,
            x: u32,
            y: u32,
            colour: [u8; 3],
        ) {
            use super::installed::Icon;
            match icon {
                Icon::At(number) => {
                    display.picture(x, y, 20, super::installed_worker::picture(number));
                }
                Icon::Own(app) => {
                    display.mask(x, y, colour, super::apps::dock_mask(Some(app.into())));
                }
                Icon::Unknown | Icon::Missing => {}
            }
        }

        /// The start menu tree (ADR-0031 section 2): groups on the left,
        /// the selected group's entries on the right. The selection is an
        /// accent bar and bright text; missing apps are dimmed.
        fn paint_menu(
            desktop: &super::desktop::Desktop,
            display: &Display,
            menu: &Menu,
            rect: Rect,
        ) -> Result<(), Error> {
            use super::i18n::text;
            use super::launcher::Hit;
            use super::launcher::{ENTRIES_WIDTH, GROUPS_WIDTH, Line, ROW_HEIGHT, SCROLLBAR_WIDTH};
            let Rect(x, y, _, h) = rect;
            let colours = palette();
            let radius = u32::from(super::theme::style().corner_radius).min(h / 2);
            let light = Self::paint_menu_panel(desktop, display, rect, radius)?;
            if h == 0 {
                return Ok(());
            }
            display.fill_rect(x + GROUPS_WIDTH - 1, y + 4, 1, h - 8, light)?;
            let rows = h / ROW_HEIGHT;
            let row_y = |row: usize| y + row as u32 * ROW_HEIGHT;
            let mark =
                |left: u32, row: usize, width: u32, hit: Hit, missing: bool| -> Result<(), Error> {
                    let pressed = menu.pressed() == Some(hit);
                    let fill = if pressed {
                        colours.background
                    } else {
                        colours.surface
                    };
                    let r = radius.min(6);
                    if !missing {
                        for line in 0..20 {
                            let pad = super::window_style::inset(r, line.min(19 - line));
                            display.fill_rect(
                                left + 4 + pad,
                                row_y(row) + 2 + line,
                                width - 8 - 2 * pad,
                                1,
                                fill,
                            )?;
                        }
                    }
                    display.fill_rect(
                        left + 4,
                        row_y(row) + 4,
                        if pressed { 4 } else { 3 },
                        16,
                        colours.accent,
                    )
                };
            let (groups, selected) = menu.groups();
            for (row, label) in groups.enumerate().take(rows as usize) {
                let colour = if row == selected || menu.pressed() == Some(Hit::Group(row)) {
                    mark(x, row, GROUPS_WIDTH, Hit::Group(row), false)?;
                    for dy in 0u32..7 {
                        display.fill_rect(
                            x + GROUPS_WIDTH - 12 - dy.abs_diff(3),
                            row_y(row) + 8 + dy,
                            2,
                            1,
                            colours.accent,
                        )?;
                    }
                    colours.text_bright
                } else {
                    colours.text
                };
                display.text_in(
                    x + 12,
                    row_y(row) + 4,
                    GROUPS_WIDTH - 28,
                    text(label),
                    colour,
                )?;
            }
            let left = x + GROUPS_WIDTH;
            // More entries than fit: a scroll bar at the right edge shows
            // where the view is, and the labels make room for it.
            let thumb = menu.scroll_thumb(rect);
            let text_width = match thumb {
                Some(_) => ENTRIES_WIDTH - 12 - SCROLLBAR_WIDTH - 2,
                None => ENTRIES_WIDTH - 12,
            };
            if let Some(Rect(tx, ty, tw, th)) = thumb {
                display.fill_rect(tx, y, tw, h, colours.surface)?;
                display.fill_rect(tx, ty, tw, th, colours.accent)?;
            }
            let first = menu.first_line(rows as usize);
            for (row, line) in menu.lines().skip(first).enumerate().take(rows as usize) {
                let (label, colour) = match line {
                    Line::Program {
                        name,
                        icon,
                        selected,
                    } => {
                        let hit = Hit::Entry(first + row);
                        if selected || menu.pressed() == Some(hit) {
                            mark(left, row, ENTRIES_WIDTH - SCROLLBAR_WIDTH, hit, false)?;
                        }
                        let colour = match selected {
                            true => colours.text_bright,
                            false => colours.text,
                        };
                        let top = row_y(row);
                        Self::paint_icon(display, icon, left + 10, top + 2, colour);
                        // With no icon too, so that the names stand under each other.
                        display.text_in(left + 38, top + 4, text_width - 30, name, colour)?;
                        continue;
                    }
                    Line::Heading(label) => (label, colours.accent),
                    Line::Entry {
                        label,
                        selected,
                        missing,
                    } => {
                        let hit = Hit::Entry(first + row);
                        if selected || menu.pressed() == Some(hit) {
                            mark(left, row, ENTRIES_WIDTH - SCROLLBAR_WIDTH, hit, missing)?;
                        }
                        let colour = match (selected, missing) {
                            (_, true) => colours.menu_hint(),
                            (true, false) => colours.text_bright,
                            (false, false) => colours.text,
                        };
                        (label, colour)
                    }
                };
                display.text_in(
                    left + 12,
                    row_y(row) + 4,
                    text_width - 4,
                    text(label),
                    colour,
                )?;
            }
            Ok(())
        }

        fn pointer(&self) -> (Point, Shape) {
            let cursor = self.layout.cursor();
            let shape = match Shape::new(self.layout.resize_cursor()) {
                // Only over its own content does a window have a say: never over the dock or a dialog of Toren.
                Shape::Arrow if self.trial.is_none() && !self.desktop.over_dock(cursor) => {
                    let over = self.content_under();
                    over.map_or(Shape::Arrow, |slot| self.shapes[slot].into())
                }
                shape => shape,
            };
            (cursor, shape)
        }
    }

    /// The size of a window's last frame, and what it is drawn for.
    #[derive(Clone, Copy, Default)]
    struct Drawn {
        setup: Option<super::scale::Setup>,
        width: u32,
        height: u32,
    }

    impl Drawn {
        /// Whether the frame is for another scale than the one in use, or for the size that a
        /// window of this size had in another resolution: it is stretched until the app has drawn
        /// again.
        fn stretched(&self, Point(width, height): Point) -> bool {
            let now = super::scale::Setup::current();
            self.setup.is_some_and(|setup| {
                let size = (super::scale::buffer(width), super::scale::buffer(height));
                setup.percent != now.percent || setup != now && (self.width, self.height) != size
            })
        }

        /// The frame's pixel at a logical place in a window of this size.
        fn pointer(&self, (x, y): (i32, i32), extent: Point) -> (i32, i32) {
            let Point(width, height) = extent;
            if !self.stretched(extent) {
                return (super::scale::pointer(x), super::scale::pointer(y));
            }
            let axis = |at: i32, pixels: u32, long: u32| {
                (i64::from(at) * i64::from(pixels) / i64::from(long.max(1))) as i32
            };
            (axis(x, self.width, width), axis(y, self.height, height))
        }

        fn length(&self) -> usize {
            self.width as usize * self.height as usize * 4
        }
    }

    struct NativePixels<'a> {
        displays: &'a [Display],
        snapshot: &'static mut [u8; BYTES],
        windows: &'static mut [[u8; BYTES]; 8],
        visible: Slots<WindowView>,
        managed: Option<&'static mut Managed>,
        /// Per-window pixels on the managed desktop, where every window
        /// has its own size.
        store: Option<WindowStore>,
        /// What each window's pixels in there are.
        drawn: Slots<Drawn>,
        /// The desktop launches apps from its menu.
        launcher: bool,
        /// Times each key press until its frame is on the screen.
        #[cfg(feature = "test-latency")]
        meter: super::latency::Meter,
    }

    impl NativePixels<'_> {
        /// Repaint what is different since the last `Placement::mark`.
        fn repaint_pointer_damage(&mut self, before: Mark) -> Result<(), Error> {
            for slot in 0..self.managed.as_ref().map_or(0, |m| m.layout.order().len()) {
                let old = self.managed.as_ref().and_then(|m| m.layout.marked(slot));
                self.repaint_since(before, slot, old)?;
            }
            self.sync_pointer()
        }

        /// The focus moved to a window without input; no window moved. Draw
        /// it in front and take the focus mark from the one that had it.
        fn repaint_focus(&mut self, before: Mark) -> Result<(), Error> {
            let new = self.managed.as_ref().and_then(|m| m.layout.focus());
            let old = before.focus.filter(|_| before.focus != new);
            for slot in [old, new].into_iter().flatten() {
                let place = self.managed.as_ref().and_then(|m| m.layout.origin(slot));
                self.repaint_since(before, slot, place)?;
            }
            self.sync_pointer()
        }

        /// Repaint what is different of one window, which was at `old`.
        fn repaint_since(
            &mut self,
            before: Mark,
            slot: usize,
            old: Option<Point>,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_ref() else {
                return Ok(());
            };
            let layout = &managed.layout;
            let (new, focus) = (layout.origin(slot), layout.focus());
            let Point(width, height) = layout.extent(slot);
            let bar = layout.title_height(slot);
            let raised = layout.reordered(before) && focus == Some(slot);
            if old != new {
                for Point(x, y) in [old, new].into_iter().flatten() {
                    self.repaint_managed(Rect(x, y, width, bar + height))?;
                }
            } else if let Some(Point(x, y)) = new {
                if raised {
                    self.repaint_managed(Rect(x, y, width, bar + height))?;
                } else if bar != 0
                    && before.focus != focus
                    && [before.focus, focus].contains(&Some(slot))
                {
                    self.repaint_managed(Rect(x, y, width, bar))?;
                }
            }
            Ok(())
        }

        /// Whether a system dialog could still open. Asked before the tables get longer for programs' windows, which are
        /// in the same budget.
        fn has_room_for_dialog(&self) -> bool {
            let screen = self.displays.first().map(Display::physical_output);
            screen
                .zip(self.store.as_ref())
                .is_some_and(|(screen, store)| {
                    store.has_room_for_dialog(screen.width as usize * screen.height as usize * 4)
                })
        }

        /// The computer has no memory for one more window.
        fn say_no_memory(&mut self, paint: bool) -> Result<(), Error> {
            let _ = debug_write("gui-control-server: no memory for a window\n");
            self.notify("window-no-memory", "", paint)
        }

        // F7 in a dedicated timing image only. Keep serial output outside
        // the timed regions and discard the first (cold) iteration.
        #[cfg(feature = "test-glass")]
        fn measure_glass(&mut self) -> Result<(), Error> {
            use super::theme::{CASE, FRAME_NS, report, timing};
            use core::sync::atomic::Ordering::Relaxed;
            let Some(m) = self.managed.as_ref() else {
                return Ok(());
            };
            let Some(slot) = m.layout.focus() else {
                return Ok(());
            };
            let full = m.layout.fullscreen_top().is_some();
            let screen = m.desktop.output();
            let Point(w, h) = m.layout.extent(slot);
            report("extent", u64::from(w), u64::from(h));
            if !full {
                // Three more cold starts, plus the two mode switches and boot.
                for _ in 0..3 {
                    for case in [1000, 1100] {
                        CASE.store(case, Relaxed);
                        self.repaint_managed(Rect(0, 0, 1, 1))?;
                    }
                }
            }
            for mode in [0, 1] {
                for radius in (0..=16).step_by(8) {
                    for shadow in [0, 1] {
                        if full && (radius != 0 || shadow != 0) {
                            continue;
                        }
                        let case = 1000 + mode * 100 + radius * 2 + shadow;
                        CASE.store(case, Relaxed);
                        for n in 0..6 {
                            FRAME_NS.store(0, Relaxed);
                            let start = clock_get()?;
                            self.repaint_managed(Rect(0, 0, screen.width, screen.height))?;
                            if n != 0 {
                                timing(
                                    if full { "fullscreen" } else { "desktop" },
                                    case.into(),
                                    start,
                                );
                                if !full {
                                    report("frame", case.into(), FRAME_NS.load(Relaxed));
                                }
                            }
                            if !full {
                                let start = clock_get()?;
                                self.repaint_managed(Rect(0, 0, screen.width, 40))?;
                                if n != 0 {
                                    timing("panel", case.into(), start);
                                }
                            }
                        }
                    }
                }
            }
            CASE.store(0, Relaxed);
            self.repaint_managed(Rect(0, 0, screen.width, screen.height))?;
            report("done", u64::from(full), 0);
            Ok(())
        }

        /// Repaint where the pointer was and where it is now, if it moved or
        /// changed shape: a window that opens, closes or changes size under a
        /// still pointer can also change its shape.
        fn sync_pointer(&mut self) -> Result<(), Error> {
            let Some(managed) = self.managed.as_mut() else {
                return Ok(());
            };
            let new = managed.pointer();
            let old = managed.drawn_pointer.replace(new);
            if old != Some(new) {
                for (Point(x, y), shape) in old.into_iter().chain([new]) {
                    self.compose_managed(shape.bounds(x, y))?;
                }
            }
            Ok(())
        }

        fn repaint_managed(&mut self, damage: Rect) -> Result<(), Error> {
            self.compose_managed(damage)?;
            self.sync_pointer()
        }

        fn compose_managed(&mut self, damage: Rect) -> Result<(), Error> {
            // Include the previous frame and shadow even after a style change.
            let Rect(x, y, width, height) = damage;
            let edge = super::window_style::DAMAGE_MARGIN;
            let damage = Rect(
                x.saturating_sub(edge),
                y.saturating_sub(edge),
                width.saturating_add(x.min(edge) + edge),
                height.saturating_add(y.min(edge) + edge),
            );
            self.compose_exactly(damage)
        }

        /// The topmost window whose own rectangle fills all of `damage`: nothing
        /// below it can show there, but for its round corners. A part outside the screen counts as not
        /// filled, which only costs time.
        fn covering_window(&self, damage: Rect) -> Option<usize> {
            let managed = self.managed.as_ref()?;
            let store = self.store.as_ref()?;
            let mut windows = managed.layout.order().iter().rev().copied();
            windows.find(|&slot| {
                let Point(width, height) = managed.layout.extent(slot);
                let length = if self.drawn[slot].stretched(Point(width, height)) {
                    self.drawn[slot].length()
                } else {
                    super::scale::buffer(width) as usize * super::scale::buffer(height) as usize * 4
                };
                managed.layout.origin(slot).is_some_and(|Point(x, y)| {
                    let content = Rect(x, y + managed.layout.title_height(slot), width, height);
                    damage.intersect(content) == Some(damage)
                }) && !managed.layout.is_desk(slot)
                    && self.visible[slot] == WindowView::Normal
                    && store.frame(slot).is_some_and(|frame| frame.len() >= length)
            })
        }

        /// Compose `damage` and nothing around it: enough when only pixels
        /// inside a window changed.
        fn compose_exactly(&mut self, mut damage: Rect) -> Result<(), Error> {
            // A system dialog came to the front or left it: the light changes everywhere.
            if let (Some(display), Some(managed)) = (self.displays.first(), self.managed.as_mut()) {
                let veiled = managed.front_dialog().is_some() || managed.wifi_asks();
                if core::mem::replace(&mut managed.veiled, veiled) != veiled {
                    let Output { width, height, .. } = display.output();
                    damage = Rect(0, 0, width, height);
                }
            }
            // Below a window's round corners the desktop shows. Those are drawn by themselves, so that
            // an app that draws all of its window does not have everything below it drawn too.
            if let Some(slot) = self.covering_window(damage)
                && let Some((window, radius)) = self.round_window(slot)
                && super::window_style::at_corner(window, radius, damage)
            {
                for piece in super::window_style::around_corners(window, radius, damage) {
                    self.compose_piece(piece)?;
                }
                return Ok(());
            }
            self.compose_piece(damage)
        }

        /// The whole window and its radius, if its corners are round.
        fn round_window(&self, slot: usize) -> Option<(Rect, u32)> {
            let managed = self.managed.as_ref()?;
            let layout = &managed.layout;
            let trusted = managed.trusted[slot];
            if trusted || layout.state(slot) != WindowState::Normal {
                return None;
            }
            let Point(x, y) = layout.origin(slot)?;
            let Point(width, height) = layout.extent(slot);
            let window = Rect(x, y, width, layout.title_height(slot) + height);
            Some((window, u32::from(super::theme::style().corner_radius)))
        }

        fn compose_piece(&mut self, damage: Rect) -> Result<(), Error> {
            let covering = self.covering_window(damage).filter(|&slot| {
                self.round_window(slot).is_none_or(|(window, radius)| {
                    !super::window_style::at_corner(window, radius, damage)
                })
            });
            let displays = self.displays;
            // The legacy test compositors have no managed desktop, and no
            // staging buffer to compose in.
            let Some(display) = displays.first().filter(|_| self.managed.is_some()) else {
                return Ok(());
            };
            display.compose_clipped(damage, || {
                let Some(managed) = self.managed.as_mut() else {
                    return Ok(());
                };
                super::theme::begin_frame();
                managed.desktop.refresh_glass();
                if covering.is_none() {
                    managed.desktop.paint_background(display)?;
                }
                let order = managed.layout.order();
                let lowest = covering
                    .and_then(|slot| order.iter().position(|&s| s == slot))
                    .unwrap_or(0);
                let count = order.len();
                let dialog = managed.front_dialog();
                for place in lowest..count {
                    let slot = self.managed.as_ref().map(|m| m.layout.order()[place]);
                    if let Some(slot) = slot.filter(|&slot| Some(slot) != dialog) {
                        self.draw_window(display, slot, damage)?;
                    }
                }
                let Some(managed) = self.managed.as_mut() else {
                    return Ok(());
                };
                // Components float above the windows, unless a full-screen
                // window covers them; then only its indicator shows.
                let covered = managed.layout.fullscreen_top();
                if covered.is_none() {
                    let apps = managed.menu.as_ref().map(|menu| menu.apps);
                    managed.desktop.paint_widgets(display)?;
                    managed
                        .desktop
                        .paint_dock(display, managed.layout.cursor(), apps)?;
                    if damage.intersect(managed.desktop.clock_rect()).is_some() {
                        managed.desktop.paint_clock(display, self.snapshot)?;
                    }
                } else if let Some(slot) = covered
                    && managed.fullscreen_note.visible()
                {
                    draw_indicator(display, managed, slot)?;
                }
                if let Some(menu) = managed.menu.as_ref() {
                    let Rect(x, y, w, h) = managed.desktop.apps_rect();
                    if covered.is_none() && managed.desktop.shown(AppsId) {
                        let rect = Rect(x, y, w, h);
                        managed.desktop.start_button(
                            display,
                            menu.button_state(managed.layout.cursor(), rect),
                        )?;
                    }
                }
                // A system dialog lies above all of that, and the desktop is
                // dark around it (ADR-0070): no app can do the same.
                if let Some(slot) = dialog {
                    if covering != dialog && !managed.wifi_asks() {
                        display.veil()?;
                    }
                    self.draw_window(display, slot, damage)?;
                }
                let Some(managed) = self.managed.as_mut() else {
                    return Ok(());
                };
                if let Some(notice) = managed.notice.as_ref() {
                    let Rect(x, y, w, h) = notice.rect;
                    display.fill_rect(x, y, w, h, palette().surface_raised)?;
                    // A glyph the font lacks must not stop the compositor.
                    let _ = display.text_in(x + 12, y + 6, w - 24, notice.text(), palette().text);
                }
                if let Some(menu) = managed.menu.as_ref()
                    && menu.visible
                {
                    let rect =
                        menu.menu_rect(managed.desktop.apps_rect(), managed.desktop.output());
                    Managed::paint_menu(&managed.desktop, display, menu, rect)?;
                }
                if let Some(place) = managed.popup.place(managed.desktop.output()) {
                    managed.paint_popup(display, place)?;
                }
                if let Some(place) = managed.wifi_place() {
                    if managed.wifi_asks() {
                        display.veil()?;
                    }
                    super::wifi_paint::draw(display, &managed.wifi, place)?;
                }
                if let Some(place) = managed.volume_place() {
                    super::volume_paint::draw(display, &managed.volume, place)?;
                }
                if let Some(panel) = managed.trial.as_ref() {
                    draw_trial(display, panel)?;
                }
                #[cfg(feature = "test-latency")]
                draw_meter(display, &self.meter)?;
                let (Point(x, y), shape) = managed.pointer();
                let colours = palette();
                display.pointer(x, y, shape, colours.background, colours.text_bright);
                Ok(())
            })
        }

        /// Draw a window with its frame and title bar, as far as `damage` touches it.
        fn draw_window(
            &mut self,
            display: &Display,
            slot: usize,
            damage: Rect,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_ref() else {
                return Ok(());
            };
            let Point(width, height) = managed.layout.extent(slot);
            let bar = managed.layout.title_height(slot);
            if let Some(Point(x, y)) = managed.layout.origin(slot) {
                // The compositor's border around the whole window
                // (ADR-0024 sections 2 and 4), outside the client's
                // pixels; full screen has none.
                let trusted = managed.trusted[slot];
                let framed = !matches!(
                    managed.layout.state(slot),
                    WindowState::Fullscreen | WindowState::Desktop
                );
                if framed {
                    let style = super::theme::style();
                    let shape = super::window_style::Frame::new(
                        style.corner_radius,
                        style.window_shadow,
                        trusted,
                        managed.layout.state(slot) == WindowState::Normal,
                        super::scale::percent(),
                    );
                    let selected = palette();
                    let colours = decoration(trusted, &selected);
                    #[cfg(feature = "test-glass")]
                    let frame_start = clock_get()?;
                    let window = Rect(x, y, width, bar + height);
                    display.window_frame(
                        window,
                        shape,
                        if trusted {
                            TRUSTED.accent
                        } else {
                            colours.surface_raised
                        },
                        colours.surface,
                    )?;
                    #[cfg(feature = "test-glass")]
                    super::theme::FRAME_NS.store(
                        clock_get()?.saturating_sub(frame_start),
                        core::sync::atomic::Ordering::Relaxed,
                    );
                    return display
                        .cut_corners(window, shape, || self.draw_inside(display, slot, damage));
                }
            }
            self.draw_inside(display, slot, damage)
        }

        /// A window's own rectangle: its title bar and what its program has drawn.
        fn draw_inside(
            &mut self,
            display: &Display,
            slot: usize,
            damage: Rect,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_mut() else {
                return Ok(());
            };
            let Point(width, height) = managed.layout.extent(slot);
            let title = managed.titles[slot]
                .as_ref()
                .map_or("Window", Title::as_str);
            let bar = managed.layout.title_height(slot);
            let trusted = managed.trusted[slot];
            if let Some(Point(x, y)) = managed.layout.origin(slot) {
                if bar != 0 && damage.intersect(Rect(x, y, width, TITLE)).is_some() {
                    let focused = managed.layout.focus() == Some(slot);
                    // A trusted window (the file dialog, ADR-0037)
                    // keeps the trusted colours whatever the theme.
                    let selected = palette();
                    let colours = decoration(trusted, &selected);
                    let title_bg = if focused {
                        colours.surface
                    } else {
                        colours.background
                    };
                    let bar = Rect(x, y, width, TITLE);
                    // Trusted titles never consult a wallpaper or theme wash.
                    if trusted {
                        display.fill_rect(x, y, width, TITLE, title_bg)?;
                    } else {
                        managed
                            .desktop
                            .panel(display, bar, super::desktop::TITLE, title_bg)?;
                    }
                    // High Contrast has one colour for both: a line shows the focus there.
                    if focused && !trusted && colours.surface == colours.background {
                        display.fill_rect(x, y + TITLE - 2, width, 2, colours.accent)?;
                    }
                    let (bright, quiet) = (colours.text_bright, colours.menu_hint());
                    let text = if focused { bright } else { quiet };
                    let hot = managed
                        .title_hover()
                        .and_then(|(at, index, _)| (at == slot).then_some(index));
                    let layout = &managed.layout;
                    for index in 0..layout.buttons(slot) {
                        let Some(round) = layout.button_rect(slot, index) else {
                            continue;
                        };
                        let sign = match index {
                            0 => vector::CLOSE,
                            i if i == layout.minimize_index(slot) => vector::MINIMIZE,
                            _ if layout.state(slot) == WindowState::Normal => vector::MAXIMIZE,
                            _ => vector::RESTORE,
                        };
                        // The palette guarantees that both hover fills contrast with
                        // background, and text with the raised surface.
                        let (fill, ink) = match (hot == Some(index), index) {
                            (true, 0) => (Some(colours.error), colours.background),
                            (true, _) => (Some(colours.accent), colours.background),
                            _ if focused => (Some(colours.surface_raised), text),
                            _ => (None, text),
                        };
                        if let Some(fill) = fill {
                            display.shape(round, vector::DISC, fill);
                        }
                        display.shape(round, sign, ink);
                    }
                    let (start, room) = layout.title_room(slot);
                    if trusted {
                        // The trusted marker: the word "System" in the
                        // system's gold (never colour alone, ADR-0024
                        // section 4), which no app can put in a title bar.
                        let mark = super::i18n::text("window-trusted-mark");
                        let mark_width = Display::title_width(mark).min(room);
                        display.title(Rect(x + start, y, mark_width, TITLE), mark, TRUSTED.accent);
                        let next = (mark_width + 12).min(room);
                        display.title(Rect(x + start + next, y, room - next, TITLE), title, text);
                    } else {
                        // In the middle of the window, or as near as the buttons allow.
                        let length = Display::title_width(title).min(room);
                        let left =
                            (width.saturating_sub(length) / 2).clamp(start, start + room - length);
                        display.title(Rect(x + left, y, length, TITLE), title, text);
                    }
                }
                let y = y + bar;
                if damage.intersect(Rect(x, y, width, height)).is_some() {
                    if self.visible[slot] == WindowView::Prompt {
                        super::display::draw_close_prompt(self.snapshot);
                        display.fill_rect(x, y, width, height, TRUSTED.background)?;
                        display.present_at(x, y, WIDTH, self.snapshot)?;
                    } else {
                        let (buffer_width, buffer_height) =
                            (super::scale::buffer(width), super::scale::buffer(height));
                        let drawn = self.drawn[slot];
                        let stretched = drawn.stretched(Point(width, height));
                        let length = if stretched {
                            drawn.length()
                        } else {
                            (buffer_width * buffer_height * 4) as usize
                        };
                        let frame = match self.store.as_ref() {
                            Some(store) => store.frame(slot),
                            None => Some(self.windows[slot].as_slice()),
                        };
                        let frame = frame.filter(|frame| frame.len() >= length);
                        // The background shows around the icons. A frame for another scale is not worth a
                        // stretch: the right one comes soon.
                        if managed.layout.is_desk(slot) {
                            return match frame.filter(|_| !stretched) {
                                Some(frame) => {
                                    display.present_over(x, y, buffer_width, &frame[..length])
                                }
                                None => Ok(()),
                            };
                        }
                        // `APPS[0]` is the system terminal.
                        let selected = if managed.desktop.dock_apps[slot] == Some(0) {
                            super::theme::terminal()
                        } else {
                            palette()
                        };
                        if let Some(fill) = slot_fill(
                            trusted,
                            &selected,
                            frame.is_some(),
                            super::scale::percent() != 100,
                        ) {
                            let content = Rect(x, y, width, height);
                            let (wide, high) = match frame {
                                Some(_) => (buffer_width, buffer_height),
                                None => (0, 0),
                            };
                            display.fill_beyond(content, wide, high, fill);
                        }
                        if let Some(frame) = frame {
                            if stretched {
                                display.present_stretched(
                                    Rect(x, y, width, height),
                                    (drawn.width, drawn.height),
                                    &frame[..length],
                                )?;
                            } else {
                                display.present_at(x, y, buffer_width, &frame[..length])?;
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        /// The meter's table after each key, and one line on the serial port.
        #[cfg(feature = "test-latency")]
        fn show_meter(&mut self) -> Result<(), Error> {
            use core::fmt::Write;
            let mut line = TextLine {
                bytes: [0; 64],
                len: 0,
            };
            let _ = write!(line, "gui-latency: {}", self.meter.count());
            for stage in 0..super::latency::STAGES.len() {
                let _ = write!(line, " {}", self.meter.stage(stage).0);
            }
            let _ = writeln!(line);
            let _ = debug_write(line.as_str());
            if let Some(display) = self.displays.first() {
                let rect = meter_rect(display.output());
                self.repaint_managed(rect)?;
            }
            Ok(())
        }

        fn repaint_title(&mut self, slot: usize) -> Result<(), Error> {
            let Some(managed) = self.managed.as_ref() else {
                return Ok(());
            };
            let origin = managed
                .layout
                .origin(slot)
                .filter(|_| managed.layout.title_height(slot) != 0);
            let Point(width, _) = managed.layout.extent(slot);
            if let Some(Point(x, y)) = origin {
                self.repaint_managed(Rect(x, y, width, TITLE))?;
            }
            self.sync_dock()
        }

        /// Bring the dock up to date with the windows; repaint it if it
        /// changed.
        fn sync_dock(&mut self) -> Result<(), Error> {
            let Some(managed) = self.managed.as_mut() else {
                return Ok(());
            };
            let installed = managed.menu.as_mut().map(|menu| {
                menu.own_pins = super::theme::dock_pins();
                menu.docked.places()
            });
            let dock = managed
                .desktop
                .sync_dock(&managed.layout, installed.unwrap_or(&[]));
            #[cfg(feature = "test-menu-trace")]
            managed.trace_dock();
            let menu = managed.menu.as_ref();
            let started = &managed.started;
            let name = |slot| {
                let id = started.app(slot).filter(|id| id.contains('.'))?;
                let name = app_name(menu.map(|menu| menu.apps), id);
                Name::clean(super::app_chip::short(name))
            };
            let [old, new] = managed.desktop.sync_chip(&managed.layout, name);
            for rect in [dock, old, new].into_iter().flatten() {
                self.repaint_managed(rect)?;
            }
            Ok(())
        }

        /// Lay the desktop out for the scale in the settings, if that is another than the one in
        /// use. The caller repaints everything. What the apps have drawn is stretched until they
        /// draw for the new one.
        fn follow_scale(&mut self, slots: &mut [Option<Connection>]) -> Result<(), Error> {
            let (Some(display), Some(managed)) =
                (self.displays.first(), self.managed.as_deref_mut())
            else {
                return Ok(());
            };
            // The first: the automatic scale depends on it.
            let resolution = display.set_resolution(super::theme::resolution());
            let percent = super::theme::scale(display);
            if percent == super::scale::percent() && !resolution {
                return Ok(());
            }
            super::scale::set(percent);
            let output = display.output();
            managed.layout.rescale(output.width, output.height);
            managed.popup.close();
            let docked = managed
                .menu
                .as_ref()
                .map_or(&[][..], |menu| menu.docked.places());
            managed.desktop.rescale(&managed.layout, docked, display);
            if let Some(menu) = managed.menu.as_mut() {
                menu.dismiss();
            }
            if let Some(notice) = managed.notice.as_mut() {
                notice.centre(output.width);
            }
            // The question comes back at its new place, and takes no answer meant for the old one.
            managed.trial = None;
            managed.drawn_pointer = None;
            for (slot, connection) in slots.iter_mut().enumerate() {
                if let Some(connection) = connection {
                    // One that has not been told its size yet gets the right one at once.
                    let Point(width, height) = managed.layout.extent(slot);
                    connection
                        .client
                        .rescale(super::scale::buffer(width), super::scale::buffer(height));
                }
            }
            super::theme::report_scale(percent, display);
            Ok(())
        }

        /// A watched app has ended: drop every ended app from the watch and,
        /// if one crashed, show the notice (DOS-202). The newest crash
        /// replaces an older notice.
        fn app_ended(
            &mut self,
            paint: bool,
            mut installed: Option<&mut InstalledWorker>,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            let crashed = managed.watch.collect(|process| {
                let status = libtoren::process_status(process.handle());
                if !matches!(status, Ok(None))
                    && let Some(installed) = installed.as_deref_mut()
                {
                    installed.own.ends(process.handle().raw());
                }
                status
            });
            let Some(app) = crashed.and_then(|index| super::apps::APPS.get(index)) else {
                return Ok(());
            };
            let label = super::i18n::text(app.label);
            // One write, so that no other program's line comes in between.
            extern crate alloc;
            let line = alloc::format!("gui-desktop: app stopped unexpectedly: {}\n", app.id);
            let _ = debug_write(&line);
            self.notify(super::app_end::MESSAGE, label, paint)
        }

        /// Show the window of the installed app with this id. False: it has none.
        fn bring_forward(&mut self, id: AppId) -> Result<bool, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(false);
            };
            let (started, layout) = (&managed.started, &managed.layout);
            let has =
                |slot: usize| layout.has_window(slot) && started.app(slot) == Some(id.as_str());
            let mut order = layout.order().iter().rev().copied();
            let Some(slot) = order.find(|&slot| has(slot)) else {
                return Ok(false);
            };
            let front = managed.layout.focus();
            if front.is_some_and(|front| managed.trusted[front]) {
                // A system dialog stays in front.
                return Ok(true);
            }
            managed.layout.focus_window(slot);
            let output = managed.desktop.output();
            self.repaint_managed(Rect(0, 0, output.width, output.height))?;
            self.sync_dock()?;
            Ok(true)
        }

        /// The installed Linux programs, for the menu.
        fn show_installed(
            &mut self,
            apps: &'static super::installed::List,
            waiting: impl Iterator<Item = (AppId, bool)>,
            paint: bool,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            let Some(menu) = managed.menu.as_mut() else {
                return Ok(());
            };
            let (button, output) = (managed.desktop.apps_rect(), managed.desktop.output());
            let before = menu.menu_rect(button, output);
            menu.set_apps(apps);
            for (id, on) in waiting {
                if let Some(app) = apps.exactly(id.as_str()) {
                    menu.docked.set(app, on);
                }
            }
            menu.fit(button, output);
            let after = menu.menu_rect(button, output);
            let open = menu.visible;
            let is_new = managed.show_pictures() || !apps.docked.places().is_empty();
            let dock = is_new.then(|| managed.desktop.rect(toren_settings::Component::Dock));
            if !paint {
                return Ok(());
            }
            // What is pinned can be another, or have its icon now.
            self.sync_dock()?;
            if let Some(dock) = dock {
                self.repaint_managed(dock)?;
            }
            if !open {
                return Ok(());
            }
            self.repaint_managed(before)?;
            self.repaint_managed(after)
        }

        /// What the user knows the app by, or one of Toren's own.
        fn name_of(&self, id: AppId) -> Name {
            let own = super::apps::APPS.iter().find(|app| app.id == id.as_str());
            let managed = self.managed.as_deref();
            let name = match own {
                Some(own) => super::i18n::text(own.label),
                None => managed.map_or("", |own| own.named_app(id.as_str()).1),
            };
            Name::clean(name).unwrap_or(Name::EMPTY)
        }

        /// The app is in another group of the menu from now on, or it could not be saved.
        fn show_moved(
            &mut self,
            id: &AppId,
            kind: Kind,
            is_done: bool,
            paint: bool,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            let Some(menu) = managed.menu.as_mut() else {
                return Ok(());
            };
            menu.is_moved(id, kind, is_done);
            if is_done || !paint || !menu.visible {
                return Ok(());
            }
            self.show_question()
        }

        /// Have the Apps menu ask whether to get Proton for this program. `false`: there is no menu.
        fn ask_proton(&mut self, program: (AppId, Name)) -> Result<bool, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(false);
            };
            let Some(menu) = managed.menu.as_mut() else {
                return Ok(false);
            };
            managed.without_proton = Some(program);
            menu.ask_proton();
            self.show_question()?;
            Ok(true)
        }

        fn show_question(&mut self) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            let (button, output) = (managed.desktop.apps_rect(), managed.desktop.output());
            let Some(menu) = managed.menu.as_mut() else {
                return Ok(());
            };
            menu.fit(button, output);
            let rect = menu.menu_rect(button, output);
            self.repaint_managed(button)?;
            self.repaint_managed(rect)
        }

        /// Have the Apps menu ask which app opens a file ([`Menu::ask_opener`]).
        fn ask_opener(&mut self, own: Option<usize>) -> Result<bool, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(false);
            };
            let Some(menu) = managed.menu.as_mut().filter(|menu| menu.apps.len() != 0) else {
                return Ok(false);
            };
            if !menu.ask_opener(own) {
                return Ok(false);
            }
            self.show_question()?;
            Ok(true)
        }

        /// Have the Apps menu ask which program a new shortcut is to ([`Menu::ask_program`]).
        fn ask_program(&mut self) -> Result<(), Error> {
            let managed = self.managed.as_deref_mut();
            if let Some(menu) = managed.and_then(|managed| managed.menu.as_mut()) {
                menu.ask_program();
                self.show_question()?;
            }
            Ok(())
        }

        /// Show a notice about an app for a while.
        fn notify(&mut self, message: &'static str, app: &str, paint: bool) -> Result<(), Error> {
            self.show_notice(message, app, super::app_end::NOTICE_NS, paint)
        }

        /// The app whose windows come with this ticket runs, and did not take the file that it was to open.
        fn say_refused(&mut self, ticket: u64, paint: bool) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref() else {
                return Ok(());
            };
            let apps = managed.menu.as_ref().map(|menu| menu.apps);
            let id = managed.started.id(ticket);
            let Some((apps, app)) = apps.and_then(|apps| Some((apps, apps.find(id?)?))) else {
                return Ok(());
            };
            self.notify("linux-app-one-file", apps.name(app), paint)
        }

        /// Show a message for `ns`, with the name of an app if it has a place for one. It replaces
        /// an older notice. Without `paint` it shows when the desktop is painted again.
        fn show_notice(
            &mut self,
            message: &'static str,
            app: &str,
            ns: u64,
            paint: bool,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            let width = managed.desktop.output().width;
            let top = super::placement::TOP_ROW;
            let until = clock_get()?.saturating_add(ns);
            #[cfg(feature = "test-menu-trace")]
            super::input::trace_line(format_args!("gui-notice: {message}"));
            let template = super::i18n::text(message);
            let old = managed
                .notice
                .replace(Notice::new(template, app, width, top, until));
            let new = managed.notice.as_ref().map(|n| n.rect);
            if !paint {
                return Ok(());
            }
            if let Some(old) = old {
                self.repaint_managed(old.rect)?;
            }
            match new {
                Some(rect) => self.repaint_managed(rect),
                None => Ok(()),
            }
        }

        /// Show, count down or take away "Keep this look?" (ADR-0043).
        /// Returns when to look again.
        fn sync_trial(&mut self) -> Result<Option<u64>, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(None);
            };
            let now = clock_get()?;
            let trial = super::theme::trial().filter(|trial| now < trial.until);
            let old = managed.trial.as_ref().map(|panel| panel.rect);
            let changed = match (&mut managed.trial, trial) {
                (Some(panel), Some(trial)) if panel.trial() == trial => panel.tick(now),
                (None, None) => false,
                (panel, trial) => {
                    let width = managed.desktop.output().width;
                    // Below the place of the "stopped unexpectedly" notice.
                    let top = super::placement::TOP_ROW + 44;
                    *panel =
                        trial.map(|trial| super::trial_view::Panel::new(trial, now, width, top));
                    true
                }
            };
            let next = managed.trial.as_ref().map(|panel| panel.next());
            if changed && let Some(rect) = managed.trial.as_ref().map(|panel| panel.rect).or(old) {
                self.repaint_managed(rect)?;
            }
            Ok(next)
        }

        /// Ask the next thing about Wi-Fi, and show what changed. Returns when to look again.
        fn sync_wifi(
            &mut self,
            worker: Option<&mut WifiWorker>,
            secure_attention: bool,
        ) -> Result<Option<u64>, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(None);
            };
            if secure_attention {
                // Leaving that view paints everything.
                managed.wifi.interrupt();
                return Ok(None);
            }
            if managed.layout.fullscreen_top().is_some() {
                managed.wifi.close();
            }
            let mut deadline = None;
            if let Some(worker) = worker
                && !worker.busy()
            {
                let mut request = [0; super::wifi_view::protocol::JOIN_MAX];
                let now = clock_get()?;
                if let Some((op, length)) = managed.wifi.next(now, &mut request) {
                    let sent = worker.submit(op, &request[..length]);
                    super::wifi_view::wipe(&mut request);
                    if sent.is_err() {
                        managed.wifi.answered(op, None, now);
                    }
                }
                if !worker.busy() {
                    deadline = managed.wifi.deadline();
                }
            }
            if managed.wifi.take_changed() {
                let place = managed.wifi_place();
                let old = core::mem::replace(&mut managed.wifi_drawn, place);
                let tray = managed.desktop.set_wifi(managed.wifi.sign());
                #[cfg(feature = "test-menu-trace")]
                managed.trace_wifi(place);
                let old = old.filter(|_| old != place);
                for rect in [old, place, tray].into_iter().flatten() {
                    self.repaint_managed(rect)?;
                }
            }
            Ok(deadline)
        }

        /// Tell the sound service what the user chose, and show what changed.
        fn sync_volume(
            &mut self,
            worker: Option<&VolumeWorker>,
            secure_attention: bool,
        ) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            if secure_attention {
                // Leaving that view paints everything.
                managed.volume.interrupt();
                return Ok(());
            }
            if managed.layout.fullscreen_top().is_some() {
                managed.volume.close();
            }
            let place = managed.volume_place();
            managed.volume.follow(place, managed.layout.cursor());
            if let Some(volume) = managed.volume.next()
                && let Some(worker) = worker
            {
                worker.set(volume);
            }
            if managed.volume.take_changed() {
                let place = managed.volume_place();
                let old = core::mem::replace(&mut managed.volume_drawn, place);
                let tray = managed.desktop.set_sound(managed.volume.sign());
                #[cfg(feature = "test-menu-trace")]
                managed.trace_volume(place);
                let old = old.filter(|_| old != place);
                for rect in [old, place, tray].into_iter().flatten() {
                    self.repaint_managed(rect)?;
                }
            }
            Ok(())
        }

        /// Show what changed in the menu of an entry in the dock.
        fn sync_popup(&mut self, secure_attention: bool) -> Result<(), Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(());
            };
            if secure_attention {
                // Leaving that view paints everything.
                managed.popup.interrupt();
                managed.popup_drawn = None;
                return Ok(());
            }
            if managed.layout.fullscreen_top().is_some() || managed.front_dialog().is_some() {
                managed.popup.close();
            }
            let output = managed.desktop.output();
            managed.popup.follow(output, managed.layout.cursor());
            if managed.popup.take_changed() {
                let place = managed.popup.place(output);
                let old = core::mem::replace(&mut managed.popup_drawn, place);
                #[cfg(feature = "test-menu-trace")]
                if old != place {
                    let Rect(x, y, _, height) = place.unwrap_or(Rect(0, 0, 0, 0));
                    super::input::trace_line(format_args!("gui-popup: {x} {y} {height}"));
                }
                let old = old.filter(|_| old != place);
                for rect in [old, place].into_iter().flatten() {
                    self.repaint_managed(rect)?;
                }
            }
            Ok(())
        }

        /// Whether the notice would be in nobody's way: not over another one, and not over a film.
        fn is_free_for_notice(&self) -> bool {
            self.managed.as_deref().is_some_and(|managed| {
                managed.notice.is_none() && managed.layout.fullscreen_top().is_none()
            })
        }

        /// Say once after each start that programs are still to be fetched, and where to follow them. Returns whether it did.
        fn say_coming(&mut self) -> Result<bool, Error> {
            let is_due = self.managed.as_deref().is_some_and(|managed| {
                let menu = managed.menu.as_ref();
                !managed.told_coming && menu.is_some_and(|menu| menu.apps.any_waits())
            });
            if !is_due || !self.is_free_for_notice() {
                return Ok(false);
            }
            self.show_notice(COMING, "", SKIPPED_NS, true)?;
            if let Some(managed) = self.managed.as_deref_mut() {
                managed.told_coming = true;
            }
            let _ = debug_write("gui-desktop: says that programs are fetched\n");
            Ok(true)
        }

        /// Say what there is to say about updates, when nothing else is in the way. Returns whether it did.
        fn say_update(&mut self) -> Result<bool, Error> {
            use super::update_note::{BLIND, NEWER, SHOW_NS, waiting};
            use core::fmt::Write;
            use toren_update::watch::Status;
            let status = waiting(false);
            if status == Status::Quiet || !self.is_free_for_notice() {
                return Ok(false);
            }
            let mut what = TextLine {
                bytes: [0; 64],
                len: 0,
            };
            let message = match waiting(true) {
                Status::Quiet => return Ok(false),
                Status::Newer(version) => {
                    let _ = write!(what, "{version}");
                    NEWER
                }
                Status::Blind(days) => {
                    let _ = write!(what, "{days}");
                    BLIND
                }
            };
            self.show_notice(message, what.as_str(), SHOW_NS, true)?;
            let _ = debug_write("gui-desktop: says ");
            let _ = debug_write(message);
            let _ = debug_write("\n");
            Ok(true)
        }

        /// Hide the notice once its time is up, and say that an app starts when no other notice is in the way. Returns when
        /// to look again.
        fn expire_notice(&mut self) -> Result<Option<u64>, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(None);
            };
            let now = clock_get()?;
            let starting = managed.start_note.message(now);
            let later = managed.start_note.deadline(now);
            match &managed.notice {
                Some(notice) if notice.starting.is_none() && now < notice.until => {
                    return Ok(Some(notice.until));
                }
                Some(notice) if notice.starting.is_some() && notice.starting == starting => {
                    return Ok(later);
                }
                _ => {}
            }
            if let Some((_, message)) = starting {
                let name = managed.start_note.name();
                self.show_notice(message, name.as_str(), 0, true)?;
                let notice = self.managed.as_deref_mut().and_then(|m| m.notice.as_mut());
                if let Some(notice) = notice {
                    notice.starting = starting;
                }
            } else if let Some(notice) = managed.notice.take() {
                self.repaint_managed(notice.rect)?;
            }
            Ok(later)
        }

        /// Show or hide the full-screen indicator when it is time. Returns when to look again.
        fn sync_indicator(&mut self) -> Result<Option<u64>, Error> {
            let Some(managed) = self.managed.as_deref_mut() else {
                return Ok(None);
            };
            let changed = managed.fullscreen_note.tick(clock_get()?);
            let next = managed.fullscreen_note.deadline();
            if changed {
                let width = managed.desktop.output().width;
                self.repaint_managed(Rect(0, INDICATOR_TOP, width, INDICATOR_HEIGHT))?;
            }
            Ok(next)
        }

        fn apply_pending_titles(&mut self) -> Result<Option<u64>, Error> {
            if self.managed.is_none() {
                return Ok(None);
            }
            let now = clock_get()?;
            let mut deadline = None;
            for slot in 0..self.visible.len() {
                let Some(managed) = self.managed.as_mut() else {
                    break;
                };
                if managed.pending_titles[slot].is_none() {
                    continue;
                }
                let after = managed.title_after[slot];
                if now >= after {
                    managed.titles[slot] = managed.pending_titles[slot].take();
                    managed.title_after[slot] = now.saturating_add(TITLE_INTERVAL_NS);
                    self.repaint_title(slot)?;
                } else {
                    deadline = Some(deadline.map_or(after, |old: u64| old.min(after)));
                }
            }
            Ok(deadline)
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
                let origin = managed.layout.origin(slot);
                let Point(width, height) = managed.layout.extent(slot);
                let bar = managed.layout.title_height(slot);
                let before = managed.layout.mark_front();
                if view == WindowView::Closed {
                    managed.desk.closed(slot, clock_get()?);
                    managed.layout.remove(slot);
                    let from = managed.started_from[slot].take();
                    if before.focus == Some(slot) {
                        let windows = &managed.command_windows;
                        managed.launch_focus.passed_on(slot, windows, from);
                        if let Some(from) = from
                            && !managed.layout.minimized(from)
                        {
                            managed.layout.focus_window(from);
                        }
                    }
                    managed.command_windows.closed(slot);
                    // Those that got it from this one give it back further.
                    for other in managed.started_from.iter_mut() {
                        if *other == Some(slot) {
                            *other = from;
                        }
                    }
                    managed.launch_focus.closed(slot);
                    managed.desktop.dock_apps[slot] = None;
                    managed.desktop.dock_pictures[slot] = None;
                    managed.desktop.dock_installed[slot] = None;
                    if managed.popup.about().and_then(|about| about.window) == Some(slot) {
                        managed.popup.close();
                    }
                    managed.started.closed(slot);
                    managed.titles[slot] = None;
                    managed.shapes[slot] = PointerShape::Arrow;
                    managed.pending_titles[slot] = None;
                    managed.title_after[slot] = 0;
                    managed.trusted[slot] = false;
                    managed.linux[slot] = false;
                    managed.refit[slot] = false;
                    managed.guard.closed(slot);
                    if let Some(store) = self.store.as_mut() {
                        store.close(slot)?;
                    }
                    self.drawn[slot] = Drawn::default();
                }
                self.visible[slot] = view;
                if let Some(Point(x, y)) = origin {
                    self.repaint_managed(Rect(x, y, width, bar + height))?;
                }
                if view == WindowView::Closed {
                    // A dialog's window gets the focus back.
                    self.repaint_focus(before)?;
                    self.sync_dock()?;
                }
                return Ok(());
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
        fn screen(&self) -> Option<(u32, u32)> {
            self.displays.first().map(Display::screen)
        }

        fn output(&self, index: usize) -> Option<Output> {
            self.displays.get(index).map(Display::output)
        }

        fn set_pointer(&mut self, client: u64, shape: PointerShape) -> Result<(), Error> {
            if let Some(managed) = self.managed.as_mut() {
                managed.shapes[client as usize] = shape;
            }
            self.sync_pointer()
        }

        fn set_title(&mut self, client: u64, title: Title) -> Result<(), Error> {
            if let Some(managed) = self.managed.as_mut() {
                let slot = client as usize;
                let title = if managed.linux[slot] {
                    let started = &managed.started;
                    let mark = match started.app(slot) {
                        _ if started.is_loose(slot) => super::i18n::text("linux-file-title"),
                        Some(app) if app.starts_with(installed::WINDOWS) => {
                            super::linux::WINDOWS_MARK
                        }
                        _ => super::linux::MARK,
                    };
                    super::linux::title(&title, mark)
                } else {
                    title
                };
                let now = clock_get()?;
                if managed.titles[slot].as_ref() == Some(&title) {
                    managed.pending_titles[slot] = None;
                    return Ok(());
                }
                if now < managed.title_after[slot] {
                    managed.pending_titles[slot] = Some(title);
                    return Ok(());
                }
                managed.pending_titles[slot] = None;
                managed.titles[slot] = Some(title);
                managed.title_after[slot] = now.saturating_add(TITLE_INTERVAL_NS);
                let Point(width, height) = managed.layout.extent(slot);
                let new = !managed.layout.has_window(slot);
                managed.open_window(slot);
                // A new trusted dialog takes the focus (ADR-0037).
                let before = managed.layout.mark_front();
                let focus = new && managed.trusted[slot];
                if focus {
                    managed.layout.focus_window(slot);
                }
                if new && let Some(Point(x, y)) = managed.layout.origin(slot) {
                    let bar = managed.layout.title_height(slot);
                    self.repaint_managed(Rect(x, y + bar, width, height))?;
                }
                if focus {
                    self.repaint_focus(before)?;
                }
                return self.repaint_title(slot);
            }
            if let Some(display) = self.displays.first() {
                display.present_title(client as usize, Some(title.as_str()), self.snapshot)?;
            }
            Ok(())
        }

        fn size_wish(&mut self, client: u64, spec: SizeSpec) -> Option<(u32, u32)> {
            // Every window on the managed desktop chooses its size; the
            // unmanaged test display keeps fixed slots.
            self.store.as_ref()?;
            let layout = &mut self.managed.as_mut()?.layout;
            let slot = client as usize;
            layout.wish(slot, spec);
            let Point(width, height) = layout.extent(slot);
            Some((super::scale::buffer(width), super::scale::buffer(height)))
        }

        fn window_wish(&mut self, client: u64, wish: Wish) {
            if let Some(managed) = self.managed.as_deref_mut()
                && let Some(last) = managed.wishes.get_mut(client as usize)
            {
                *last = Some(wish);
            }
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

        fn validate_wake(&self, notification: &OwnedHandle) -> bool {
            // Kind 2: a notification (docs/ABI.md, `cap_info`).
            notification
                .handle()
                .info()
                .is_ok_and(|info| info.kind == 2 && info.rights == rights::SEND)
        }

        fn copy_and_check(
            &mut self,
            client: u64,
            memory: &OwnedHandle,
            frame: u64,
            area: Damage,
            damage: Damage,
        ) -> Result<CopyResult, Error> {
            let length = byte_length(area);
            let pixels = match map_read_only(memory.handle(), length) {
                Ok(pixels) => pixels,
                Err(Error::CapRevoked | Error::InvalidHandle) => return Ok(CopyResult::Revoked),
                Err(_) => return Ok(CopyResult::Unavailable),
            };
            let valid = if self.displays.is_empty() {
                pixels.copy_and_check(frame, &mut self.snapshot[..length])
            } else if let Some(store) = self.store.as_mut() {
                let slot = client as usize;
                let damage = store.missing(slot, area, damage);
                match store.staging(slot, length, byte_length(damage)) {
                    Ok(staging) if damage != area => {
                        pixels.copy_part(area.width as usize * 4, damage, staging)
                    }
                    Ok(staging) => pixels.copy(staging),
                    Err(_) => {
                        pixels.close()?;
                        // One that shows something keeps that, until there is memory for a frame of the new size. Its
                        // program goes on: `present` finds nothing.
                        if store.frame(slot).is_some() {
                            return Ok(CopyResult::Copied);
                        }
                        if let Some(managed) = self.managed.as_deref_mut() {
                            managed.unshown = Some(slot);
                        }
                        return Ok(CopyResult::Unavailable);
                    }
                }
            } else {
                pixels.copy(&mut self.snapshot[..length])
            };
            pixels.close()?;
            #[cfg(feature = "test-latency")]
            self.meter.copied(clock_get()?);
            Ok(if valid {
                CopyResult::Copied
            } else {
                CopyResult::InvalidPixels
            })
        }

        fn present(
            &mut self,
            client: u64,
            area: Damage,
            setup: super::scale::Setup,
            damage: Damage,
        ) -> Result<Option<u64>, Error> {
            let Some(display) = self.displays.first() else {
                return Ok(None);
            };
            let slot = client as usize;
            if self.visible[slot] == WindowView::Prompt {
                return Ok(None);
            }
            #[cfg(feature = "test-latency")]
            if self.meter.waiting()
                && damage == area
                && let Some(store) = self.store.as_ref()
            {
                let start = clock_get()?;
                let same = store.unchanged(slot, byte_length(area));
                self.meter
                    .compared(same, clock_get()?.saturating_sub(start));
            }
            if let Some(store) = self.store.as_mut() {
                let damage = store.missing(slot, area, damage);
                let kept = if damage == area {
                    store.present(slot, byte_length(area))
                } else {
                    store.present_part(slot, area, damage)
                };
                if kept.is_err() {
                    let _ = debug_write("gui-control-server: no memory for a window frame\n");
                    return Ok(None);
                }
                self.drawn[slot] = Drawn {
                    setup: Some(setup),
                    width: area.width,
                    height: area.height,
                };
                let managed = self.managed.as_mut().ok_or(Error::InvalidArgument)?;
                let stretched = self.drawn[slot].stretched(managed.layout.extent(slot));
                let new = !managed.layout.has_window(slot);
                managed.open_window(slot);
                // The first frame of the app the user started takes the
                // focus, and so does a new trusted dialog (ADR-0037).
                let focused = managed.layout.mark_front();
                let trusted_front = focused.focus.is_some_and(|front| managed.trusted[front]);
                let own = focused
                    .focus
                    .filter(|&front| new && managed.command_windows.together(front, slot));
                if let Some(ticket) = managed.command_windows.drawn(slot) {
                    managed.start_note.over(ticket);
                }
                if own.is_some() {
                    managed.started_from[slot] = own;
                }
                let focus = managed.launch_focus.first_frame(slot, trusted_front)
                    || own.is_some()
                    || (new && managed.trusted[slot]);
                if focus {
                    managed.layout.focus_window(slot);
                }
                let before = managed.layout.state(slot);
                // The layout is logical; the buffer is physical. A frame for another scale fills
                // the place that the window has.
                let (extent, damage) = if stretched {
                    (managed.layout.extent(slot), None)
                } else {
                    let extent = Point(
                        super::scale::from_buffer(area.width),
                        super::scale::from_buffer(area.height),
                    );
                    (extent, Some(damage))
                };
                let area = Damage {
                    width: extent.0,
                    height: extent.1,
                    ..area
                };
                let old = if stretched {
                    None
                } else {
                    managed.layout.commit_resize(slot, extent)
                };
                let Some(Point(x, y)) = managed.layout.origin(slot) else {
                    return Ok(None);
                };
                let bar = managed.layout.title_height(slot);
                if old.is_some() && managed.layout.state(slot) != before {
                    // Maximize, full screen or back: the components and the
                    // indicator change with the window.
                    let output = managed.desktop.output();
                    self.repaint_managed(Rect(0, 0, output.width, output.height))?;
                } else if let Some(old) = old {
                    let Point(old_x, old_y) = old.origin;
                    let Point(old_width, old_height) = old.extent;
                    let left = x.min(old_x);
                    let top = y.min(old_y);
                    let right = (x + area.width).max(old_x + old_width);
                    let bottom = (y + bar + area.height).max(old_y + bar + old_height);
                    // Commit the new origin and pixels in one damaged region.
                    self.repaint_managed(Rect(left, top, right - left, bottom - top))?;
                } else {
                    if new || focus {
                        self.repaint_title(slot)?;
                    }
                    let whole = Rect(0, 0, area.width, area.height);
                    let part = damage.map_or(Some(whole), |damage| {
                        super::scale::covering(damage).intersect(whole)
                    });
                    if new {
                        // Its frame and shadow appear with it.
                        self.repaint_managed(Rect(x, y + bar, area.width, area.height))?;
                    } else if let Some(Rect(left, top, width, height)) = part {
                        // Only pixels inside the window changed: its frame
                        // and shadow around them stay as they are.
                        self.compose_exactly(Rect(x + left, y + bar + top, width, height))?;
                        self.sync_pointer()?;
                    }
                }
                if focus {
                    self.repaint_focus(focused)?;
                }
                let now = clock_get()?;
                if let Some(managed) = self.managed.as_deref_mut()
                    && managed.trusted[slot]
                {
                    managed.guard.drawn(slot, now);
                }
                #[cfg(feature = "test-latency")]
                if self.meter.shown(now) {
                    self.show_meter()?;
                }
                return Ok(Some(now));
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
                let new = !managed.layout.has_window(slot);
                managed.open_window(slot);
                let Some(Point(x, y)) = managed.layout.origin(slot) else {
                    return Ok(None);
                };
                if new {
                    self.repaint_title(slot)?;
                }
                self.repaint_managed(Rect(x, y + TITLE, WIDTH, HEIGHT))?;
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
