// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fetch`: shows a page over HTTP or HTTPS as it is sent. The shell starts it with the page's address as its only
//! argument and `net`, a network capability (ADR-0053), as its only capability. The exit code is 0, or why it failed
//! (`toren_net::why` and the codes of the network protocol), which the shell puts into words.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod heap;

#[cfg(target_os = "none")]
mod target {
    extern crate alloc;

    use alloc::string::String;
    use core::cell::UnsafeCell;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use libtoren::startup::Startup;
    use libtoren::{Endpoint, Handle, debug_write};
    use toren_net::web::{Answer, Page, page};
    use toren_net::{BROKEN, protocol as np};
    use toren_web::Stream;

    libtoren::entry!(run);

    /// The worker thread's stack: checking signatures needs more than the 16 KiB of the first one.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 256 * 1024;
    const ADDRESS_MAX: usize = 512;
    /// A longer page is cut here: nobody reads more on a console.
    const PAGE_MAX: usize = 256 * 1024;

    static ADDRESS: Buffer = Buffer(UnsafeCell::new([0; ADDRESS_MAX]));
    static LENGTH: AtomicUsize = AtomicUsize::new(0);
    static NET: AtomicU32 = AtomicU32::new(0);

    struct Buffer(UnsafeCell<[u8; ADDRESS_MAX]>);
    // SAFETY: written once by `run` before the worker starts, then only read.
    unsafe impl Sync for Buffer {}

    fn run(start: Startup<'_>) -> u32 {
        let address = start.args().as_bytes();
        let Some(net) = start.capability("net") else {
            return BROKEN;
        };
        if address.len() > ADDRESS_MAX || crate::heap::init().is_err() {
            return BROKEN;
        }
        NET.store(net.raw(), Ordering::Release);
        // SAFETY: the worker does not exist yet; nothing else touches `ADDRESS`.
        unsafe { (&mut *ADDRESS.0.get())[..address.len()].copy_from_slice(address) };
        LENGTH.store(address.len(), Ordering::Release);
        let base = libtoren::window(STACK_BASE);
        // SAFETY: STACK_BASE.. is reserved for the worker's stack.
        let started = unsafe {
            libtoren::mem_map(base, STACK_SIZE, crate::heap::MAP_WRITE).and_then(|_| {
                let entry = worker_start as *const () as u64;
                libtoren::thread_create(entry, base + STACK_SIZE, 0)
            })
        };
        if started.is_err() {
            return BROKEN;
        }
        // The worker ends the process with its exit code.
        libtoren::thread_exit()
    }

    libtoren::thread_entry!("fetch_worker_start", worker_main);
    unsafe extern "C" {
        #[link_name = "fetch_worker_start"]
        fn worker_start();
    }

    extern "C" fn worker_main(_: u64) -> ! {
        let length = LENGTH.load(Ordering::Acquire);
        // SAFETY: written before the worker started, read-only since.
        let address = unsafe { &(&*ADDRESS.0.get())[..length] };
        let page = core::str::from_utf8(address).ok().and_then(page);
        let net = Handle::from_raw(NET.load(Ordering::Acquire));
        let result = match (page, net) {
            (Some(page), Ok(net)) => show(Endpoint(net), &page),
            _ => Err(np::ERR_ADDRESS),
        };
        libtoren::exit(result.err().unwrap_or(0))
    }

    fn show(service: Endpoint, page: &Page<'_>) -> Result<(), u32> {
        let mut stream = Stream::open(service, page)?;
        let path = if page.path.is_empty() { "/" } else { page.path };
        // Version 1.0: the server sends the page in one piece and hangs up.
        let question = ["GET ", path, " HTTP/1.0\r\nHost: ", page.place, "\r\n\r\n"].concat();
        stream.send(question.as_bytes())?;

        let mut answer = Answer::default();
        let (mut total, mut last) = (0, '\n');
        let mut result = Ok(());
        while total < PAGE_MAX {
            let piece = match stream.receive() {
                Ok(piece) if piece.is_empty() => break,
                Ok(piece) => piece,
                Err(code) => {
                    result = Err(code);
                    break;
                }
            };
            total += piece.len();
            let mut text = String::new();
            answer.take(&piece, &mut |c| text.push(c));
            last = text.chars().last().unwrap_or(last);
            write(&text);
        }
        if last != '\n' {
            write("\n");
        }
        result
    }

    /// `debug_write` in pieces it takes whole.
    fn write(mut text: &str) {
        const PIECE: usize = 512;
        while !text.is_empty() {
            let mut n = text.len().min(PIECE);
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            let _ = debug_write(&text[..n]);
            text = &text[n..];
        }
    }
}
