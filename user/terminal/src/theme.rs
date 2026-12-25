// SPDX-License-Identifier: MIT OR Apache-2.0

//! The selected theme (ADR-0028 section 5), as the compositor follows it
//! (`gui-control-server/src/theme.rs`): one resolved snapshot from the
//! settings service, Toren Night without the
//! service. A watcher thread holds one `watch` call open and signals
//! [`THEME_READY`] on the window's notification when the theme changes,
//! so `theme set` applies at once. The keyboard layout the user has chosen comes the same way.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, clock_get};
use toren_keymap::Layout;
use toren_settings::{
    Client, ClientError, Key, Keymap, MAX_WATCH_NS, Palette, Status, ThemeCache, Value,
};

/// The window's notification bit for a theme change.
pub const THEME_READY: u64 = 1 << 1;

const STACK: u64 = 0x2302_1000;
const STACK_BYTES: u64 = 16 * 1024;
const CALL_NS: u64 = 500_000_000;

static SELECTED: ThemeCache = ThemeCache::empty();
static NOTIFY: AtomicU32 = AtomicU32::new(0);
static REVISION: AtomicU64 = AtomicU64::new(0);
/// The chosen keyboard layout, a `Keymap`.
static KEYMAP: AtomicU32 = AtomicU32::new(Keymap::Auto as u32);

/// The keyboard layout the user has chosen, if any.
pub fn chosen_layout() -> Option<Layout> {
    let chosen = KEYMAP.load(Ordering::Acquire);
    let keymap = [Keymap::Us, Keymap::Swedish]
        .into_iter()
        .find(|keymap| *keymap as u32 == chosen)?;
    Layout::from_name(keymap.code()?)
}

/// The published generation, to notice a change.
pub fn selected() -> u32 {
    SELECTED.generation()
}

/// The terminal's colours in the selected theme.
pub fn palette() -> Palette {
    SELECTED.read().terminal()
}

/// Read the selected theme once, then follow changes from a thread. An
/// unreachable service leaves Toren Night and no watcher.
pub fn start(settings: Option<Handle>, completion: Notification) {
    let Some(handle) = settings else { return };
    REVISION.store(
        load(Client(Endpoint(handle))).unwrap_or(0),
        Ordering::Release,
    );
    NOTIFY.store(completion.0.raw(), Ordering::Release);
    let arg = u64::from(handle.raw());
    // SAFETY: Reserved disjoint stack with unmapped guard pages around it,
    // used only by the theme watcher. The trampoline follows the native
    // entry convention.
    unsafe {
        if libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1).is_err() {
            return;
        }
        if libtoren::thread_create(
            theme_watch_entry as *const () as u64,
            libtoren::window(STACK) + STACK_BYTES,
            arg,
        )
        .is_err()
        {
            let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
            let _ = libtoren::debug_write("gui-terminal: live theme changes disabled\n");
        }
    }
}

/// Store the selected theme and keyboard layout; returns the service revision.
fn load(client: Client) -> Option<u64> {
    let now = clock_get().ok()?;
    let deadline = Deadline::At(now.saturating_add(CALL_NS));
    let (snapshot, revision) = client.appearance(deadline).ok()?;
    if let Ok((Value::Keymap(keymap), _)) = client.get(Key::Keymap, deadline) {
        KEYMAP.store(keymap as u32, Ordering::Release);
    }
    SELECTED.publish(snapshot);
    Some(revision)
}

libtoren::thread_entry!("theme_watch_entry", watch_main);

unsafe extern "C" {
    fn theme_watch_entry();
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
                    let before = (SELECTED.generation(), KEYMAP.load(Ordering::Acquire));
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
                    let now = (SELECTED.generation(), KEYMAP.load(Ordering::Acquire));
                    if now != before && completion.signal(THEME_READY).is_err() {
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
    let _ = libtoren::debug_write("gui-terminal: theme watcher stopped\n");
    libtoren::thread_exit()
}
