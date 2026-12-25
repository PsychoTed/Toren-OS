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
    use toren_settings::import::{Answer, MESSAGE_BYTES, Request};
    static mut FILE: [u8; theme_reader::MAX_BYTES] = [0; theme_reader::MAX_BYTES];
    let file = &raw mut FILE;
    // SAFETY: this process has one thread and runs `serve` once.
    let file = unsafe { &mut *file };
    loop {
        let mut buf = [0; MESSAGE_BYTES];
        let (mut token, request, picked) = {
            let mut message = match Message::new(&mut buf) {
                Ok(message) => message,
                Err(error) => return error,
            };
            let token = match endpoint.recv(&mut message, Deadline::Never) {
                Ok(token) => token,
                Err(error) => return error,
            };
            let request = Request::decode(message.bytes());
            // Owned at once: every capability not used below is closed.
            let mut caps = message.caps().map(OwnedHandle::from_received);
            let first = caps.next();
            let more = caps.fold(false, |_, _| true);
            (token, request.filter(|_| !more), first)
        };
        let (Some(request), true) = (request, token.capacity() >= MESSAGE_BYTES) else {
            // Not a request, or no room for its answer: do nothing silently.
            if let Ok(empty) = Message::new(&mut [0]) {
                let _ = token.reply(empty);
            }
            continue;
        };
        let answer = match (request, picked) {
            // SAFETY: nothing else in this process maps memory, and `setup`
            // took the image the kernel named `image-theme-reader`.
            (Request::Import, Some(picked)) => Answer::Import(unsafe {
                theme_importer::import(toren_fs::FileHandle::from_owned(picked), rights, file)
            }),
            (Request::List, None) => Answer::List(theme_importer::installed(rights.settings)),
            (Request::Try(look), None) => {
                Answer::Try(theme_importer::try_look(look, rights.settings))
            }
            (Request::Display(value), None) => {
                Answer::Display(theme_importer::try_display(value, rights.settings))
            }
            // The file is missing, or none belongs with the request.
            _ => Answer::failed(request),
        };
        let mut buf = [0; MESSAGE_BYTES];
        if let Ok(reply) = answer.message(&mut buf) {
            // A caller that gave up does not stop the worker.
            let _ = token.reply(reply);
        }
    }
}
