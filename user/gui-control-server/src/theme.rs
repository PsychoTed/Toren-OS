// SPDX-License-Identifier: MIT OR Apache-2.0

//! The selected theme (ADR-0028 section 5). The compositor never parses
//! theme text. It receives resolved numeric roles and style settings. Without the service
//! it stays on Toren Night.
//!
//! The same reads select the desktop's language (`locale.language`) and its
//! scale (`display.scale`), so a change of those applies like a theme change.
//!
//! A watcher thread holds one `watch` call open on the general `settings`
//! endpoint and signals [`THEME_READY`] when the selected theme changes,
//! so a change applies live with one repaint.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get};
use toren_settings::{
    Client, ClientError, HardwareClock, Key, Keymap, Language, MAX_WATCH_NS, Palette, Resolution,
    Running, Scale, Status, ThemeCache, Tried, Value,
};

use toren_keymap::Layout;

use crate::{connections::THEME_READY, i18n};

const STACK: u64 = 0x2302_1000;
const STACK_BYTES: u64 = 16 * 1024;
const WRITER_STACK: u64 = STACK + STACK_BYTES + 0x1000;
static PINS: toren_settings::PinCache = toren_settings::PinCache::initial();

pub fn dock_pins() -> toren_settings::Pins {
    PINS.read()
}

static MENU_DELAY_MS: AtomicU32 = AtomicU32::new(200);

pub fn menu_delay_ns() -> u64 {
    u64::from(MENU_DELAY_MS.load(Ordering::Relaxed)) * 1_000_000
}

/// `input.keymap`, 0 while it is `Auto`: the layout that the desktop started with.
static KEYMAP: AtomicU32 = AtomicU32::new(0);
const SWEDISH: u32 = 1;
const US: u32 = 2;

/// The keyboard layout that the user has chosen in Settings.
pub fn chosen_layout() -> Option<Layout> {
    match KEYMAP.load(Ordering::Relaxed) {
        SWEDISH => Some(Layout::Swedish),
        US => Some(Layout::Us),
        _ => None,
    }
}

static LOCAL_RTC: AtomicBool = AtomicBool::new(false);

/// Whether the user says that the computer's own clock shows local time (ADR-0057).
pub fn local_rtc() -> bool {
    LOCAL_RTC.load(Ordering::Relaxed)
}

const CALL_NS: u64 = 500_000_000;
/// These write the user's settings file.
const WRITE_NS: u64 = 9_000_000_000;

// Only the compositor publishes ACTIVE. Readers of a single frame never
// mix a new text palette with a previous tint or contrast decision.
static ACTIVE: ThemeCache = ThemeCache::empty();
pub fn begin_frame() {
    ACTIVE.publish(SELECTED.read());
}
static SELECTED: ThemeCache = ThemeCache::empty();
static NOTIFY: AtomicU32 = AtomicU32::new(0);
static REVISION: AtomicU64 = AtomicU64::new(0);
/// Wakes the thread that writes; 0 until it runs.
static WRITER: AtomicU32 = AtomicU32::new(0);
/// When what is on trial goes away again (ADR-0043), 0 without a trial.
static TRIAL: AtomicU64 = AtomicU64::new(0);
/// The [`Tried`] it is.
static TRIED: AtomicU8 = AtomicU8::new(Tried::Look as u8);
/// The scale from the settings, 0 for automatic.
static SCALE: AtomicU16 = AtomicU16::new(0);
/// The resolution from the settings, in percent of the screen's.
static RESOLUTION: AtomicU16 = AtomicU16::new(100);
static LANGUAGE_CHANGED: AtomicBool = AtomicBool::new(false);

pub fn style() -> toren_settings::Style {
    let style = ACTIVE.read().style();
    #[cfg(feature = "test-glass")]
    {
        let case = CASE.load(Ordering::Relaxed);
        if case != 0 {
            return toren_settings::Style {
                wallpaper_glass: case >= 1100,
                corner_radius: ((case % 100) / 2) as u8,
                window_shadow: !case.is_multiple_of(2),
                ..style
            };
        }
    }
    style
}

/// The palette of the selected theme.
pub fn palette() -> Palette {
    ACTIVE.read().palette()
}

/// The terminal's colours, for what shows until its frame covers the window.
pub fn terminal() -> Palette {
    ACTIVE.read().terminal()
}

/// Read the selected theme once, then follow changes from a thread. An
/// unreachable service leaves Toren Night and no watcher.
pub fn start(settings: Option<Handle>, completion: Notification) {
    let Some(handle) = settings else { return };
    REVISION.store(
        load(Client(Endpoint(handle))).unwrap_or(0),
        Ordering::Release,
    );
    begin_frame();
    NOTIFY.store(completion.0.raw(), Ordering::Release);
    // SAFETY: the two entry points below, each with its own stack range.
    unsafe {
        if !spawn(STACK, theme_watch_entry, handle) {
            let _ = libtoren::debug_write("gui-theme: live theme changes disabled\n");
        }
        if let Ok(wake) = Notification::create()
            && {
                WRITER.store(wake.handle().raw(), Ordering::Release);
                spawn(WRITER_STACK, theme_writer_entry, handle)
            }
        {
            // The thread waits on it as long as the desktop runs.
            core::mem::forget(wake);
        } else {
            WRITER.store(0, Ordering::Release);
            let _ = libtoren::debug_write("gui-theme: reset and trials disabled\n");
        }
    }
}

/// Start a thread at `entry` with `handle` as its argument.
///
/// # Safety
/// `stack` is a range with unmapped guard pages around it that only this
/// thread uses, and `entry` follows the native entry convention.
unsafe fn spawn(stack: u64, entry: unsafe extern "C" fn(), handle: Handle) -> bool {
    // SAFETY: the caller's promise.
    unsafe {
        if libtoren::mem_map(libtoren::window(stack), STACK_BYTES, 1).is_err() {
            return false;
        }
        let started = libtoren::thread_create(
            entry as *const () as u64,
            libtoren::window(stack) + STACK_BYTES,
            u64::from(handle.raw()),
        )
        .is_ok();
        if !started {
            let _ = libtoren::mem_unmap(libtoren::window(stack), STACK_BYTES);
        }
        started
    }
}

/// Go back to the built-in look (ADR-0043): the base theme and every style
/// key. Saved theme files stay. Returns at once; the change arrives like any
/// other theme change.
pub fn reset() {
    write(RESET_LOOK);
}

/// The trial that is shown, if any.
pub fn trial() -> Option<Running> {
    let until = TRIAL.load(Ordering::Acquire);
    let tried = match TRIED.load(Ordering::Relaxed) {
        scale if scale == Tried::Scale as u8 => Tried::Scale,
        resolution if resolution == Tried::Resolution as u8 => Tried::Resolution,
        _ => Tried::Look,
    };
    (until != 0).then_some(Running { until, tried })
}

/// The user's answer to a trial: save what it shows, or go back now.
pub fn end_trial(keep: bool) {
    TRIAL.store(0, Ordering::Release);
    write(if keep { KEEP_LOOK } else { GO_BACK });
}

const RESET_LOOK: u64 = 1;
const KEEP_LOOK: u64 = 2;
const GO_BACK: u64 = 4;
const PIN: u64 = 8;

/// What the writer is to do with the dock: an app's place in `APPS`, from 1, twice, and 1 if it is to be there.
static PIN_CHANGES: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// One of Toren's own apps, in `APPS`, is in the dock from now on, or not any more. The change arrives like any other in the
/// settings. `false`: it cannot be, or there is no room.
pub fn pin(app: usize, on: bool) -> bool {
    let id = crate::apps::APPS.get(app).map_or("", |app| app.id);
    if WRITER.load(Ordering::Acquire) == 0 || dock_pins().with(id, on).is_none() {
        return false;
    }
    let change = (app as u32 + 1) << 1 | u32::from(on);
    let is_free = |place: &&AtomicU32| {
        let taken = place.compare_exchange(0, change, Ordering::AcqRel, Ordering::Relaxed);
        taken.is_ok()
    };
    let taken = PIN_CHANGES.iter().find(is_free).is_some();
    write(PIN);
    taken
}

/// Save those changes.
fn save_pins(client: Client) {
    for place in &PIN_CHANGES {
        let change = place.swap(0, Ordering::AcqRel);
        let Some(app) = (change >> 1).checked_sub(1) else {
            continue;
        };
        let id = crate::apps::APPS.get(app as usize).map_or("", |app| app.id);
        let Ok(now) = clock_get() else { return };
        let deadline = Deadline::At(now.saturating_add(WRITE_NS));
        // What it is now, and not what the desktop has seen: two can follow on each other.
        let pins = match client.get(Key::DockPins, deadline) {
            Ok((Value::DockPins(pins), _)) => pins.with(id, change & 1 != 0),
            _ => None,
        };
        let saved = pins.map(|pins| client.set(Value::DockPins(pins), deadline));
        let _ = libtoren::debug_write(match saved {
            Some(Ok(_)) => "gui-desktop: dock saved\n",
            _ => "gui-desktop: the dock could not be saved\n",
        });
    }
}

fn write(action: u64) {
    if let Ok(wake) = Handle::from_raw(WRITER.load(Ordering::Acquire)) {
        let _ = Notification(wake).signal(action);
    }
}

extern "C" fn writer_main(arg: u64) -> ! {
    if let (Ok(handle), Ok(wake)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw(WRITER.load(Ordering::Acquire)),
    ) {
        while let Ok(actions) = Notification(wake).wait(Deadline::Never) {
            let Ok(now) = clock_get() else { break };
            let client = Client(Endpoint(handle));
            if actions & PIN != 0 {
                save_pins(client);
            }
            if actions & !PIN == 0 {
                continue;
            }
            let deadline = Deadline::At(now.saturating_add(WRITE_NS));
            // A reset wins over an answer that is still waiting.
            let (result, line) = if actions & RESET_LOOK != 0 {
                (
                    client.reset_theme(deadline),
                    "gui-theme: reset to the built-in look\n",
                )
            } else if actions & GO_BACK != 0 {
                (client.end_trial(false, deadline), "gui-theme: went back\n")
            } else {
                (client.end_trial(true, deadline), "gui-theme: kept\n")
            };
            let _ = libtoren::debug_write(match result {
                Ok(_) => line,
                Err(_) => "gui-theme: could not change the look\n",
            });
        }
    }
    libtoren::thread_exit()
}

/// Read `display.scale` and `display.resolution`. Without an answer the last one stays.
fn load_screen(client: Client, deadline: Deadline) {
    if let Ok((Value::Scale(scale), _)) = client.get(Key::DisplayScale, deadline) {
        SCALE.store(scale.fixed().unwrap_or(0), Ordering::Release);
    }
    if let Ok((Value::Resolution(part), _)) = client.get(Key::DisplayResolution, deadline) {
        RESOLUTION.store(part.of(100) as u16, Ordering::Release);
    }
}

/// Read the scale and the resolution for the first time, before the watcher runs.
pub fn load_initial_screen(settings: Option<Handle>) {
    if let (Some(handle), Ok(now)) = (settings, clock_get()) {
        let deadline = Deadline::At(now.saturating_add(CALL_NS));
        load_screen(Client(Endpoint(handle)), deadline);
    }
}

/// `display.resolution`: how much of the screen's own resolution to draw in.
pub fn resolution() -> Resolution {
    Resolution::percent(RESOLUTION.load(Ordering::Acquire)).unwrap_or(Resolution::FULL)
}

/// The scale to lay the desktop out at (`display.scale`, ADR-0033 section
/// 8): the percent in the settings, or `auto` resolved from the panel's EDID
/// size and resolution. Less if the desktop would have no room.
pub fn scale(display: &crate::display::Display) -> u16 {
    let output = display.physical_output();
    let wanted = Scale::percent(SCALE.load(Ordering::Acquire)).unwrap_or(Scale::AUTO);
    let wanted = wanted.resolve(output.width, output.height, display.size_cm());
    let percent = crate::scale::usable(wanted, output.width, output.height);
    if percent != wanted && percent != crate::scale::percent() {
        let _ =
            libtoren::debug_write("gui-control-server: the screen is too small for that scale\n");
    }
    percent
}

/// Say on the serial port which scale is used and why, and the resolution unless it is the screen's.
pub fn report_scale(percent: u16, display: &crate::display::Display) {
    let output = display.physical_output();
    let size_cm = display.size_cm();
    let mut text = Line([0; 96], 0);
    let _ = core::fmt::write(
        &mut text,
        format_args!(
            "gui-control-server: scale {percent}% ({}, {}x{} px, {}x{} cm)\n",
            if SCALE.load(Ordering::Acquire) != 0 {
                "set"
            } else {
                "auto"
            },
            output.width,
            output.height,
            size_cm.0,
            size_cm.1,
        ),
    );
    if let Ok(line) = core::str::from_utf8(&text.0[..text.1]) {
        let _ = libtoren::debug_write(line);
    }
    let (width, height) = display.screen();
    let mut text = Line([0; 96], 0);
    if (width, height) != (output.width, output.height) {
        let _ = core::fmt::write(
            &mut text,
            format_args!(
                "gui-control-server: {}x{} px enlarged to {width}x{height}\n",
                output.width, output.height,
            ),
        );
    }
    if let Ok(line) = core::str::from_utf8(&text.0[..text.1]) {
        let _ = libtoren::debug_write(line);
    }
}

/// A one-line formatting buffer; text past its end is dropped.
struct Line([u8; 96], usize);

impl core::fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = (self.1 + text.len()).min(self.0.len());
        let take = end - self.1;
        // Only whole ASCII lines are formatted here, so a cut is safe.
        self.0[self.1..end].copy_from_slice(&text.as_bytes()[..take]);
        self.1 = end;
        Ok(())
    }
}

/// Store the selected theme and language; returns the service revision.
/// Sets `LANGUAGE_CHANGED` when the language changed, so the watcher
/// repaints for it too.
fn load(client: Client) -> Option<u64> {
    let now = clock_get().ok()?;
    let deadline = Deadline::At(now.saturating_add(CALL_NS));
    let (snapshot, revision) = client.appearance(deadline).ok()?;
    // Read on the watcher thread, never on a pointer event.
    if let Ok((Value::MenuHoverDelay(ms), _)) = client.get(Key::MenuHoverDelay, deadline) {
        MENU_DELAY_MS.store(u32::from(ms), Ordering::Relaxed);
    }
    if let Ok((Value::DockPins(pins), _)) = client.get(Key::DockPins, deadline) {
        PINS.publish(pins);
    }
    // The clock is painted each second and reads both then.
    client.load_zone(deadline);
    if let Ok((Value::HardwareClock(clock), _)) = client.get(Key::HardwareClock, deadline) {
        LOCAL_RTC.store(clock == HardwareClock::Local, Ordering::Relaxed);
    }
    if let Ok((Value::Keymap(keymap), _)) = client.get(Key::Keymap, deadline) {
        let raw = match keymap {
            Keymap::Auto => 0,
            Keymap::Swedish => SWEDISH,
            Keymap::Us => US,
        };
        KEYMAP.store(raw, Ordering::Relaxed);
    }
    let language = match snapshot.language() {
        Language::Swedish => i18n::Language::Swedish,
        Language::English | Language::Auto => i18n::Language::English,
    };
    if i18n::select(language) {
        LANGUAGE_CHANGED.store(true, Ordering::Release);
    }
    load_screen(client, deadline);
    let trial = client.trial(deadline).ok()?;
    let tried = trial.map_or(Tried::Look, |trial| trial.tried);
    TRIED.store(tried as u8, Ordering::Relaxed);
    TRIAL.store(trial.map_or(0, |trial| trial.until), Ordering::Release);
    SELECTED.publish(snapshot);
    Some(revision)
}

libtoren::thread_entry!("theme_watch_entry", watch_main);

libtoren::thread_entry!("theme_writer_entry", writer_main);

unsafe extern "C" {
    fn theme_watch_entry();
    fn theme_writer_entry();
}

extern "C" fn watch_main(arg: u64) -> ! {
    let mut revision = REVISION.load(Ordering::Acquire);
    if let (Ok(handle), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw(NOTIFY.load(Ordering::Acquire)),
    ) {
        let client = Client(Endpoint(handle));
        let completion = Notification(completion);
        let Ok(pause) = Notification::create() else {
            libtoren::thread_exit()
        };
        let mut failures = 0u32;
        while let Ok(now) = clock_get() {
            match client.watch(revision, now.saturating_add(MAX_WATCH_NS / 2)) {
                Ok(_) => {
                    let before = SELECTED.generation();
                    let pins = dock_pins();
                    let trial = trial();
                    let screen = || {
                        (
                            SCALE.load(Ordering::Acquire),
                            RESOLUTION.load(Ordering::Acquire),
                        )
                    };
                    let shown = screen();
                    let Some(applied) = load(client) else {
                        failures += 1;
                        if failures > 8 {
                            break;
                        }
                        let _ = Notification(pause.handle()).wait(Deadline::At(
                            clock_get().unwrap_or(now).saturating_add(1_000_000_000),
                        ));
                        continue;
                    };
                    failures = 0;
                    revision = applied;
                    let language = LANGUAGE_CHANGED.swap(false, Ordering::AcqRel);
                    if (SELECTED.generation() != before
                        || language
                        || pins != dock_pins()
                        || trial != self::trial()
                        || shown != screen())
                        && completion.signal(THEME_READY).is_err()
                    {
                        break;
                    }
                }
                Err(ClientError::Service(Status::Expired)) => failures = 0,
                Err(ClientError::Ipc(Error::TimedOut)) => {}
                Err(_) => {
                    // The service restarts at most a few times per boot;
                    // back off and give up instead of spinning.
                    failures += 1;
                    if failures > 8 {
                        break;
                    }
                    let Ok(now) = clock_get() else { break };
                    let _ = Notification(pause.handle())
                        .wait(Deadline::At(now.saturating_add(1_000_000_000)));
                }
            }
        }
    }
    let _ = libtoren::debug_write("gui-theme: watcher stopped\n");
    libtoren::thread_exit()
}

#[cfg(feature = "test-glass")]
pub static CASE: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "test-glass")]
pub static FRAME_NS: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "test-glass")]
pub fn timing(label: &str, id: u64, start: u64) {
    report(
        label,
        id,
        clock_get().unwrap_or(start).saturating_sub(start),
    )
}
#[cfg(feature = "test-glass")]
pub fn report(label: &str, id: u64, value: u64) {
    use core::fmt::Write;
    let mut line = Line([0; 96], 0);
    let _ = writeln!(line, "glass-test {label} {id} {value}");
    if let Ok(msg) = core::str::from_utf8(&line.0[..line.1]) {
        let _ = libtoren::debug_write(msg);
    }
}
