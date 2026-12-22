// SPDX-License-Identifier: MIT OR Apache-2.0
//! Caller side. No file handles, settings writes or input format detection.
#![no_std]

use libtoren::{
    CAPTURE_OUTPUT, Deadline, Error, ExitStatus, Handle, KILL_ON_CLOSE, Notification, SpawnGrant,
    clock_get, mem_create, mem_map_object, mem_unmap, process_bind, process_kill, process_spawn,
    process_status, rights,
};
use toren_settings::{
    ThemeId,
    reader::{self, Candidate},
};

pub use toren_settings::reader::Rejection;

const LIMIT_NS: u64 = 2_000_000_000;
pub const MAX_BYTES: usize = 65536;
const WINDOW: u64 = 0x5000_0000;

#[derive(Debug, PartialEq, Eq)]
pub enum ImportFailed {
    Rejected(Rejection),
    Invalid,
    Timeout,
    Child(ExitStatus),
    System(Error),
}
impl From<Error> for ImportFailed {
    fn from(error: Error) -> Self {
        Self::System(error)
    }
}

/// Run only the installed theme reader. Return an independently validated
/// candidate and the ID the file gives itself. The caller decides whether to
/// persist it. `image` is the reader's boot module, `image_len` its exact length.
///
/// This blocks for up to two seconds. Run on a dedicated import worker,
/// never on the compositor main loop. Return only the typed outcome to the UI.
///
/// # Safety
/// Reserve 64 KiB at `libtoren::window(0x5000_0000)` for this call, with no concurrent
/// mappings or accesses. `image` must be the system's `theme-reader`.
pub unsafe fn read(
    image: Handle,
    image_len: u64,
    spawner: Handle,
    bytes: &[u8],
) -> Result<(ThemeId, Candidate), ImportFailed> {
    if bytes.is_empty() {
        return Err(ImportFailed::Rejected(Rejection::Syntax));
    }
    if bytes.len() > MAX_BYTES {
        return Err(ImportFailed::Rejected(Rejection::FileTooLarge));
    }
    let end = clock_get()?
        .checked_add(LIMIT_NS)
        .ok_or(ImportFailed::Timeout)?;
    let pages = bytes.len().div_ceil(4096) as u64;
    let input = mem_create(pages)?;
    let result = mem_create(1)?;
    // SAFETY: fresh input object, private reserved window, no other mappings.
    unsafe {
        mem_map_object(input.handle(), libtoren::window(WINDOW), true)?;
        for (i, b) in bytes.iter().enumerate() {
            (libtoren::window(WINDOW) as *mut u8)
                .add(i)
                .write_volatile(*b);
        }
        mem_unmap(libtoren::window(WINDOW), pages * 4096)?;
    }
    let grants = [
        SpawnGrant {
            name: "input",
            handle: input.handle(),
            rights: rights::MAP | rights::READ,
            flags: 0,
        },
        SpawnGrant {
            name: "result",
            handle: result.handle(),
            rights: rights::MAP | rights::READ | rights::WRITE,
            flags: 0,
        },
    ];
    // The decimal byte count. No input text in args.
    let mut args = [0u8; 5];
    for (digit, div) in args.iter_mut().zip([10000, 1000, 100, 10, 1]) {
        *digit = b'0' + ((bytes.len() / div) % 10) as u8;
    }
    let args = core::str::from_utf8(&args).map_err(|_| ImportFailed::Invalid)?;
    let wake = Notification::create()?;
    let notify = Notification(wake.handle());
    let child = process_spawn(
        spawner,
        image,
        image_len,
        KILL_ON_CLOSE | CAPTURE_OUTPUT,
        &grants,
        args,
    )?;
    let h = child.handle();
    process_bind(h, Some((notify, 1)))?;
    loop {
        if clock_get()? >= end {
            let _ = process_kill(h);
            return Err(ImportFailed::Timeout);
        }
        match process_status(h)? {
            Some(ExitStatus::Exited(0)) => break,
            Some(status) => {
                if let ExitStatus::Exited(code) = status
                    && let Some(reason) = Rejection::from_exit(code)
                {
                    return Err(ImportFailed::Rejected(reason));
                }
                return Err(ImportFailed::Child(status));
            }
            None => match notify.wait(Deadline::At(end)) {
                Err(Error::TimedOut) => {
                    let _ = process_kill(h);
                    return Err(ImportFailed::Timeout);
                }
                other => {
                    other?;
                }
            },
        }
    }
    if clock_get()? >= end {
        return Err(ImportFailed::Timeout);
    }
    let mut record = [0; reader::RESULT_SIZE];
    // SAFETY: one private result page, no surviving child writer. Copy
    // volatile bytes before decoding any fields and release the mapping.
    unsafe {
        mem_map_object(result.handle(), libtoren::window(WINDOW), false)?;
        for (i, b) in record.iter_mut().enumerate() {
            *b = (libtoren::window(WINDOW) as *const u8)
                .add(i)
                .read_volatile();
        }
        mem_unmap(libtoren::window(WINDOW), 4096)?;
    }
    reader::validate_result(&record).ok_or(ImportFailed::Invalid)
}
