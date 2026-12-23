// SPDX-License-Identifier: MIT OR Apache-2.0
//! The user's theme and language (ADR-0028), as the terminal follows its
//! theme (`user/terminal/src/theme.rs`): read once at start, then a
//! watcher thread holds one `watch` call open and signals [`CHANGED`] on
//! the window's notification when either changes, so `theme set` and
//! `lang sv` apply to an open app at once. Without the service the app
//! shows Toren Night in English.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get};
use toren_settings::{
    Client, ClientError, Language, MAX_WATCH_NS, Palette, Status, ThemeCache, Zone, local_zone,
};

/// The window's notification bit for a theme or language change.
pub const CHANGED: u64 = 1 << 1;

const STACK: u64 = 0x2302_1000;
const STACK_BYTES: u64 = 16 * 1024;
const CALL_NS: u64 = 500_000_000;

static THEME: ThemeCache = ThemeCache::empty();
static NOTIFY: AtomicU32 = AtomicU32::new(0);
static REVISION: AtomicU64 = AtomicU64::new(0);

/// The selected theme and language, and the time zone, compared to notice a change.
pub fn selected() -> (u32, Zone) {
    (THEME.generation(), local_zone())
}

/// The toolkit palette of the selected theme: the same roles by name.
pub fn palette() -> toren_gui::app::Palette {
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
    } = THEME.read().palette();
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

/// Read the selected theme and language once, then follow changes from a
/// thread. An unreachable service leaves the defaults and no watcher.
pub fn start(settings: Option<Handle>, completion: Notification, program: &str) {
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
