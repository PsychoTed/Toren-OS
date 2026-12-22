// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, OwnedHandle, clock_get};
use toren_settings::{AutoHide, Client, Component, Key, Look, Placement, Value};

const STACK: u64 = 0x2301_1000;
const STACK_BYTES: u64 = 16 * 1024;
const DOCKED: u32 = u32::MAX;
/// The latest unsaved placement per component, and which ones are pending.
static PLACEMENTS: [AtomicU32; COMPONENTS.len()] =
    [const { AtomicU32::new(DOCKED) }; COMPONENTS.len()];
static PENDING: AtomicU32 = AtomicU32::new(0);
static CLOCK_LOOK: AtomicU32 = AtomicU32::new(0);
static AUTOHIDE: AtomicU32 = AtomicU32::new(0);
const LOOK_PENDING: u32 = 1 << COMPONENTS.len();
const AUTOHIDE_PENDING: u32 = LOOK_PENDING << 1;
const COMPONENTS: [Component; 5] = Component::ALL;

/// The saved desktop layout for the primary output.
pub struct Layout {
    /// Indexed by `Component as usize`.
    pub placements: [Placement; COMPONENTS.len()],
    pub clock_look: Look,
    pub autohide: AutoHide,
}

impl Layout {
    /// Read the layout. An unreachable service leaves the default layout.
    pub fn load(handle: Handle) -> Self {
        let client = Client(Endpoint(handle));
        let mut layout = Self {
            placements: [Placement::Docked; COMPONENTS.len()],
            clock_look: Look::Panel,
            autohide: AutoHide::Off,
        };
        let Ok(now) = clock_get() else {
            return layout;
        };
        let deadline = Deadline::At(now.saturating_add(500_000_000));
        let keys = COMPONENTS.map(Component::key);
        for key in keys.into_iter().chain([Key::ClockLook, Key::AutoHide]) {
            match client.get(key, deadline) {
                Ok((Value::Position(component, placement), _)) if component.key() == key => {
                    layout.placements[component as usize] = placement
                }
                Ok((Value::ClockLook(look), _)) => layout.clock_look = look,
                Ok((Value::AutoHide(mode), _)) => layout.autohide = mode,
                _ => {}
            }
        }
        layout
    }

    /// Moves are allowed only when the service confirms an unlocked layout.
    pub fn writable(handle: Handle) -> bool {
        let Ok(now) = clock_get() else {
            return false;
        };
        matches!(
            Client(Endpoint(handle)).get(
                Key::LayoutLocked,
                Deadline::At(now.saturating_add(500_000_000))
            ),
            Ok((Value::LayoutLocked(false), _))
        )
    }
}

pub struct Writer(OwnedHandle);

impl Writer {
    pub fn start(handle: Handle) -> Result<Self, Error> {
        let wake = Notification::create()?;
        let arg = u64::from(handle.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: Reserved disjoint stack with a guard page, used only by the
        // settings writer. The trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                settings_writer_entry as *const () as u64,
                libtoren::window(STACK) + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(libtoren::window(STACK), STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self(wake))
    }

    pub fn save(&self, component: Component, placement: Placement) {
        let index = component as usize;
        let packed = match placement {
            Placement::Docked => DOCKED,
            Placement::Free { x, y } => (u32::from(y) << 16) | u32::from(x),
        };
        PLACEMENTS[index].store(packed, Ordering::Release);
        PENDING.fetch_or(1 << index, Ordering::AcqRel);
        let _ = Notification(self.0.handle()).signal(1);
    }

    pub fn save_autohide(&self, mode: AutoHide) {
        AUTOHIDE.store(mode as u32, Ordering::Release);
        PENDING.fetch_or(AUTOHIDE_PENDING, Ordering::AcqRel);
        let _ = Notification(self.0.handle()).signal(1);
    }

    #[cfg_attr(not(feature = "test-layout-seed"), allow(dead_code))]
    pub fn save_look(&self, look: Look) {
        CLOCK_LOOK.store(look as u32, Ordering::Release);
        PENDING.fetch_or(LOOK_PENDING, Ordering::AcqRel);
        let _ = Notification(self.0.handle()).signal(1);
    }
}

core::arch::global_asm!(
    ".global settings_writer_entry",
    "settings_writer_entry:",
    "call {main}",
    "ud2",
    main = sym writer_main,
);

unsafe extern "C" {
    fn settings_writer_entry();
}

extern "C" fn writer_main(arg: u64) -> ! {
    if let (Ok(endpoint), Ok(wake)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
    ) {
        let wake = Notification(wake);
        while wake.wait(Deadline::Never).is_ok() {
            let pending = PENDING.swap(0, Ordering::AcqRel);
            if pending & LOOK_PENDING != 0 {
                let look = match CLOCK_LOOK.load(Ordering::Acquire) {
                    0 => Look::Panel,
                    _ => Look::Transparent,
                };
                let Ok(now) = clock_get() else { break };
                let saved = Client(Endpoint(endpoint))
                    .set(
                        Value::ClockLook(look),
                        Deadline::At(now.saturating_add(9_000_000_000)),
                    )
                    .is_ok();
                let _ = libtoren::debug_write(if saved {
                    "gui-desktop: clock look saved\n"
                } else {
                    "gui-desktop: layout save failed\n"
                });
            }
            if pending & AUTOHIDE_PENDING != 0 {
                let mode = match AUTOHIDE.load(Ordering::Acquire) {
                    0 => AutoHide::Off,
                    _ => AutoHide::Maximized,
                };
                let Ok(now) = clock_get() else { break };
                let saved = Client(Endpoint(endpoint))
                    .set(
                        Value::AutoHide(mode),
                        Deadline::At(now.saturating_add(9_000_000_000)),
                    )
                    .is_ok();
                let _ = libtoren::debug_write(if saved {
                    "gui-desktop: autohide saved\n"
                } else {
                    "gui-desktop: layout save failed\n"
                });
            }
            for component in COMPONENTS {
                if pending & (1 << component as usize) == 0 {
                    continue;
                }
                let packed = PLACEMENTS[component as usize].load(Ordering::Acquire);
                let placement = if packed == DOCKED {
                    Placement::Docked
                } else {
                    Placement::Free {
                        x: packed as u16,
                        y: (packed >> 16) as u16,
                    }
                };
                let Ok(now) = clock_get() else { break };
                let saved = Client(Endpoint(endpoint))
                    .set(
                        Value::Position(component, placement),
                        Deadline::At(now.saturating_add(9_000_000_000)),
                    )
                    .is_ok();
                if !saved {
                    let _ = libtoren::debug_write("gui-desktop: layout save failed\n");
                } else {
                    #[cfg(feature = "test-clock-layout")]
                    let _ = libtoren::debug_write(match component {
                        Component::Clock => "gui-desktop: clock position saved\n",
                        Component::AppsButton => "gui-desktop: apps button position saved\n",
                        Component::Tray => "gui-desktop: tray position saved\n",
                        Component::Usage => "gui-desktop: usage position saved\n",
                        Component::Dock => "gui-desktop: dock position saved\n",
                    });
                }
            }
        }
    }
    libtoren::thread_exit()
}
