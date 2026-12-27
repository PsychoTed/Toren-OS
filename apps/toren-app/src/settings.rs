// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's theme, language and keyboard layout (ADR-0028), as the terminal follows its
//! theme (`user/terminal/src/theme.rs`): read once at start, then a
//! watcher thread holds one `watch` call open and signals [`CHANGED`] on
//! the window's notification when either changes, so `theme set` and
//! `lang sv` apply to an open app at once. Without the service the app
//! shows Toren Night in English.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get};
use toren_gui::app::Layout;
use toren_settings::{
    Client, ClientError, Key, Language, MAX_WATCH_NS, NIGHT, Palette, SYSTEM_GOLD, Status, Theme,
    ThemeCache, Value, Zone, local_zone,
};

/// The window's notification bit for a theme or language change.
pub const CHANGED: u64 = 1 << 1;

const STACK: u64 = 0x2302_1000;
const STACK_BYTES: u64 = 16 * 1024;
const CALL_NS: u64 = 500_000_000;

static THEME: ThemeCache = ThemeCache::empty();
static NOTIFY: AtomicU32 = AtomicU32::new(0);
/// The program is a part of the system ([`system_colours`]).
static SYSTEM: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(0);
/// The layout the program was started with, and the one the user has chosen, if any: numbers of
/// [`number`].
static STARTED_WITH: AtomicU32 = AtomicU32::new(0);
static CHOSEN: AtomicU32 = AtomicU32::new(0);

/// A system dialog's fixed colours: Night, as `gui-control-server` draws its
/// frame, or High Contrast for who has chosen that (ADR-0028 section 5).
/// Both have the system's gold as the accent. A theme that copies High
/// Contrast gets this look too, never one of its own.
fn system_dialog(selected: &Palette) -> Palette {
    let contrast = Theme::HighContrast.palette();
    let chosen = [selected.background, selected.surface_raised, selected.text]
        == [contrast.background, contrast.surface_raised, contrast.text];
    Palette {
        accent: SYSTEM_GOLD,
        ..if chosen { *contrast } else { NIGHT }
    }
}

/// Zero is no layout.
fn number(layout: Option<Layout>) -> u32 {
    match layout {
        None => 0,
        Some(Layout::Swedish) => 2,
        Some(_) => 1,
    }
}

/// The selected theme and language, the time zone and the keyboard layout, compared to notice a
/// change.
pub fn selected() -> (u32, Zone, Layout) {
    (THEME.generation(), local_zone(), keyboard())
}

/// The keyboard layout in use.
pub fn keyboard() -> Layout {
    let chosen = match CHOSEN.load(Ordering::Acquire) {
        0 => STARTED_WITH.load(Ordering::Acquire),
        chosen => chosen,
    };
    match chosen {
        2 => Layout::Swedish,
        _ => Layout::Us,
    }
}

/// Show the system's own colours whatever the theme, as the compositor's
/// frame around a system dialog does (ADR-0043 point 1, ADR-0070).
pub fn system_colours() {
    SYSTEM.store(true, Ordering::Release);
}

/// The toolkit palette of the selected theme: the same roles by name.
pub fn palette() -> toren_gui::app::Palette {
    let selected = THEME.read().palette();
    let Palette {
        background,
        surface,
        surface_raised,
        text,
        text_bright,
        text_dim,
        accent,
        ok,
        warning,
        error,
    } = if SYSTEM.load(Ordering::Acquire) {
        system_dialog(&selected)
    } else {
        selected
    };
    toren_gui::app::Palette {
        background,
        surface,
        surface_raised,
        text,
        text_bright,
        text_dim,
        accent,
        ok,
        warning,
        error,
    }
}

/// The language in use, as a tag: "en" or "sv". For names that are data and not in the app's own
/// texts, which follow it by themselves.
pub fn language() -> &'static str {
    match THEME.read().language() {
        Language::Swedish => "sv",
        _ => "en",
    }
}

/// Read the selected theme, language and layout once, then follow changes from a
/// thread. An unreachable service leaves the defaults, with the layout `args`, and no watcher.
pub fn start(settings: Option<Handle>, completion: Notification, program: &str, args: &str) {
    STARTED_WITH.store(number(Layout::from_name(args)), Ordering::Release);
    let Some(handle) = settings else { return };
    REVISION.store(
        load(Client(Endpoint(handle))).unwrap_or(0),
        Ordering::Release,
    );
    NOTIFY.store(completion.0.raw(), Ordering::Release);
    let arg = u64::from(handle.raw());
    // SAFETY: Reserved disjoint stack with unmapped guard pages around it,
    // used only by the watcher. The trampoline follows the native entry
    // convention.
    unsafe {
        if libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1).is_err() {
            return;
        }
        if libtoren::thread_create(
            settings_watch_entry as *const () as u64,
            libtoren::window(STACK) + STACK_BYTES,
            arg,
        )
        .is_err()
        {
            let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
            let _ = libtoren::debug_write(program);
            let _ = libtoren::debug_write(": live theme and language changes disabled\n");
        }
    }
}

/// Store the selected theme, language and time zone; returns the service revision.
fn load(client: Client) -> Option<u64> {
    let now = clock_get().ok()?;
    let deadline = Deadline::At(now.saturating_add(CALL_NS));
    let (snapshot, revision) = client.appearance(deadline).ok()?;
    // Before the theme: `toren_time::local` in the app is right from the first frame.
    client.load_zone(deadline);
    if let Ok((Value::Keymap(keymap), _)) = client.get(Key::Keymap, deadline) {
        let layout = keymap.code().and_then(Layout::from_name);
        CHOSEN.store(number(layout), Ordering::Release);
    }
    THEME.publish(snapshot);
    Some(revision)
}

libtoren::thread_entry!("settings_watch_entry", watch_main);

unsafe extern "C" {
    fn settings_watch_entry();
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
                    let before = selected();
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
                    if selected() != before && completion.signal(CHANGED).is_err() {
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
    let _ = libtoren::debug_write("toren-app: settings watcher stopped\n");
    libtoren::thread_exit()
}
