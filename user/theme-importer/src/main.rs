// SPDX-License-Identifier: MIT OR Apache-2.0
//! The import worker (ADR-0043): serves `theme-import`, one request at a time.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
libtoren::entry!(run);

#[cfg(target_os = "none")]
fn run(start: libtoren::startup::Startup<'_>) -> u32 {
    let Some((endpoint, rights)) = setup(&start) else {
        let _ = libtoren::debug_write("theme-importer: FAIL wrong startup capabilities\n");
        return 1;
    };
    // The desktop's end closes the last sender.
    u32::from(serve(endpoint, rights) != libtoren::Error::PeerDead)
}

/// Exactly the four capabilities of docs/THEME_IMPORT.md, or nothing.
#[cfg(target_os = "none")]
fn setup(
    start: &libtoren::startup::Startup<'_>,
) -> Option<(libtoren::Endpoint, theme_importer::Rights)> {
    use libtoren::{Endpoint, rights};
    if start.capability_count() != 4 {
        return None;
    }
    let take = |name, expected| {
        let handle = start.capability(name)?;
        (handle.info().ok()?.rights == expected).then_some(handle)
    };
    Some((
        Endpoint(take("theme-import", rights::RECEIVE)?),
        theme_importer::Rights {
            settings: toren_settings::Client(Endpoint(take("settings-import", rights::SEND)?)),
            spawner: take("spawner", rights::SEND)?,
            image: take("image-theme-reader", rights::READ | rights::MAP)?,
            image_len: start.args().strip_prefix("theme-reader=")?.parse().ok()?,
        },
    ))
}

/// Answer requests until receiving fails, and return why.
#[cfg(target_os = "none")]
fn serve(endpoint: libtoren::Endpoint, rights: theme_importer::Rights) -> libtoren::Error {
    use libtoren::{Deadline, Message, OwnedHandle};
    use toren_settings::import::{Outcome, REPLY_BYTES, is_request};
    static mut FILE: [u8; theme_reader::MAX_BYTES] = [0; theme_reader::MAX_BYTES];
    let file = &raw mut FILE;
    // SAFETY: this process has one thread and runs `serve` once.
    let file = unsafe { &mut *file };
    loop {
        let mut buf = [0; REPLY_BYTES];
        let (mut token, picked) = {
            let mut message = match Message::new(&mut buf) {
                Ok(message) => message,
                Err(error) => return error,
            };
            let token = match endpoint.recv(&mut message, Deadline::Never) {
                Ok(token) => token,
                Err(error) => return error,
            };
            let valid = is_request(message.bytes());
            // Owned at once: every capability not used below is closed.
            let mut caps = message.caps().map(OwnedHandle::from_received);
            let first = caps.next();
            let more = caps.fold(false, |_, _| true);
            (token, first.filter(|_| valid && !more))
        };
        if token.capacity() < REPLY_BYTES {
            // No room for an answer, so do not import silently either.
            if let Ok(empty) = Message::new(&mut [0]) {
                let _ = token.reply(empty);
            }
            continue;
        }
        let outcome = match picked {
            // SAFETY: nothing else in this process maps memory, and `setup`
            // took the image the kernel named `image-theme-reader`.
            Some(picked) => unsafe {
                theme_importer::import(toren_fs::FileHandle::from_owned(picked), rights, file)
            },
            None => Outcome::Failed,
        };
        let mut buf = [0; REPLY_BYTES];
        if let Ok(reply) = outcome.message(&mut buf) {
            // A caller that gave up does not stop the worker.
            let _ = token.reply(reply);
        }
    }
}
