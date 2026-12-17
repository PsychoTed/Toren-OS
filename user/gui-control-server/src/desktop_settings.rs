// SPDX-License-Identifier: MIT OR Apache-2.0

use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::{Deadline, Endpoint, Error, Handle, Notification, OwnedHandle, clock_get};
use toren_settings::{Client, Key, Value};

const STACK: u64 = 0x2301_1000;
const STACK_BYTES: u64 = 16 * 1024;
static POSITION: AtomicU32 = AtomicU32::new(0);

pub struct Writer(OwnedHandle);

impl Writer {
    pub fn load(handle: Handle) -> (Option<Self>, Option<(u16, u16)>) {
        let client = Client(Endpoint(handle));
        let Ok(now) = clock_get() else {
            return (None, None);
        };
        let deadline = Deadline::At(now.saturating_add(500_000_000));
        let Ok((Value::ClockPosition(position), _)) = client.get(Key::ClockPosition, deadline)
        else {
            return (None, None);
        };
        let writer = matches!(
            client.get(Key::LayoutLocked, deadline),
            Ok((Value::LayoutLocked(false), _))
        )
        .then(|| Self::start(handle).ok())
        .flatten();
        (writer, position)
    }

    fn start(handle: Handle) -> Result<Self, Error> {
        let wake = Notification::create()?;
        let arg = u64::from(handle.raw()) | (u64::from(wake.handle().raw()) << 32);
        // SAFETY: Reserved disjoint stack with a guard page, used only by the
        // settings writer. The trampoline follows the native entry convention.
        unsafe {
            libtoren::mem_map(STACK, STACK_BYTES, 1)?;
            if let Err(error) = libtoren::thread_create(
                settings_writer_entry as *const () as u64,
                STACK + STACK_BYTES,
                arg,
            ) {
                let _ = libtoren::mem_unmap(STACK, STACK_BYTES);
                return Err(error);
            }
        }
        Ok(Self(wake))
    }

    pub fn save(&self, position: Option<(u16, u16)>) {
        let packed = position.map_or(0, |(x, y)| (u32::from(y + 1) << 16) | u32::from(x));
        POSITION.store(packed, Ordering::Release);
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
            let packed = POSITION.load(Ordering::Acquire);
            let position = (packed != 0).then(|| (packed as u16, ((packed >> 16) - 1) as u16));
            let Ok(now) = clock_get() else { break };
            if Client(Endpoint(endpoint))
                .set(
                    Value::ClockPosition(position),
                    Deadline::At(now.saturating_add(9_000_000_000)),
                )
                .is_err()
            {
                let _ = libtoren::debug_write("gui-desktop: clock position save failed\n");
            } else {
                #[cfg(feature = "test-clock-layout")]
                let _ = libtoren::debug_write("gui-desktop: clock position saved\n");
            }
        }
    }
    libtoren::thread_exit()
}
