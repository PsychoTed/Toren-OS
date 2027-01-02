// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hears from `driver-service` when it is about to fetch a driver and nobody has said whether it may (`toren_gui_proto::drivers`), on
//! a thread of its own: the answer can take days. The service waits for the question, so that nothing is fetched in silence.

use crate::connections::DRIVERS_READY;
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification};
use toren_gui_proto::drivers::{MAX_ENCODED, Request, is_news};

const STACK: u64 = 0x2309_1000;
const STACK_BYTES: u64 = 16 * 1024;

/// Starts the thread, once. `service`: the `drivers` capability.
pub fn start(service: Handle, completion: Notification) -> Result<(), Error> {
    let arg = u64::from(service.raw()) | (u64::from(completion.0.raw()) << 32);
    // SAFETY: a reserved stack with unmapped pages around it, used only by this thread. The
    // trampoline follows the native entry convention.
    unsafe {
        libtoren::mem_map(libtoren::window(STACK), STACK_BYTES, 1)?;
        let entry = drivers_entry as *const () as u64;
        libtoren::thread_create(entry, libtoren::window(STACK) + STACK_BYTES, arg).map(|_| ())
    }
}

libtoren::thread_entry!("drivers_entry", worker_main);

unsafe extern "C" {
    fn drivers_entry();
}

/// Waits for news. `false`: the service has ended, or does not understand.
fn hears(service: Endpoint) -> bool {
    let mut bytes = [0; MAX_ENCODED];
    let Ok(len) = Request::News.encode(&mut bytes) else {
        return false;
    };
    let Ok(mut message) = Message::new(&mut bytes) else {
        return false;
    };
    message.set_len(len).is_ok()
        && service.call(&mut message, Deadline::Never).is_ok()
        && is_news(message.bytes())
}

extern "C" fn worker_main(arg: u64) -> ! {
    if let (Ok(service), Ok(completion)) = (
        Handle::from_raw(arg as u32),
        Handle::from_raw((arg >> 32) as u32),
    ) {
        while hears(Endpoint(service)) && Notification(completion).signal(DRIVERS_READY).is_ok() {}
    }
    libtoren::thread_exit()
}
