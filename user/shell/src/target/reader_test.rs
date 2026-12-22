// SPDX-License-Identifier: MIT OR Apache-2.0
//! Feature-only probe. No file picker or import command.
use libtoren::{
    Deadline, Endpoint, Handle, Message, clock_get, launch, rights,
    startup::Startup,
    wire::{HEADER_SIZE, MAX_MESSAGE, Packet, header, u64_at},
};
use theme_reader::{ImportFailed, Rejection};
use toren_settings::import::Outcome;
use toren_settings::{Client, Key, Theme, ThemeId, ThemeOp, ThemeResult, Value};

pub fn run(start: &Startup<'_>) {
    let launcher = start.capability("launcher").unwrap();
    let spawner = start.capability("spawner").unwrap();
    let settings = Client(Endpoint(start.capability("settings").unwrap()));
    let current = || {
        settings
            .get(
                Key::Theme,
                Deadline::At(clock_get().unwrap() + 1_000_000_000),
            )
            .unwrap()
    };
    let before = current();
    let (image, len) = launch::image(launcher, "theme-reader").unwrap();
    let read = |bytes: &[u8]| {
        // SAFETY: single-threaded startup, the shell maps nothing at this window offset.
        unsafe { theme_reader::read(image.handle(), len, spawner, bytes) }
    };
    assert_eq!(
        read(b"[theme]\nid=\"fault\"\nbase=\"day\""),
        Err(ImportFailed::Child(libtoren::ExitStatus::Exited(
            libtoren::PANIC_EXIT_CODE
        )))
    );
    assert_eq!(current(), before);
    assert_eq!(
        read(b"[theme]\nid=\"stall\"\nbase=\"day\""),
        Err(ImportFailed::Timeout)
    );
    assert_eq!(current(), before);
    for (input, reason) in [
        ("[theme", Rejection::Syntax),
        (
            "[theme]\nid=\"bad\"\nbase=\"day\"\n[colors]\ntext=\"#FFFFFF\"",
            Rejection::Contrast,
        ),
        (
            "[theme]\nid=\"bad\"\nbase=\"night\"\n[colors]\naccent=\"#56C8E8\"",
            Rejection::ReservedColour,
        ),
        (
            "[theme]\nid=\"bad\"\nbase=\"day\"\n[shape]\npanel_height=9223372036854775808",
            Rejection::IntegerOverflow,
        ),
        (
            concat!(
                "[theme]\nname=\"",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdefX\""
            ),
            Rejection::StringTooLong,
        ),
    ] {
        assert_eq!(read(input.as_bytes()), Err(ImportFailed::Rejected(reason)));
    }
    assert_eq!(
        read(b"[theme]\nid=\"forged\"\nbase=\"night\""),
        Err(ImportFailed::Invalid)
    );
    static MAX: [u8; theme_reader::MAX_BYTES + 1] = {
        let mut bytes = [b' '; theme_reader::MAX_BYTES + 1];
        let head = b"[theme]\nid=\"max\"\nbase=\"night\"\n";
        let mut i = 0;
        while i < head.len() {
            bytes[i] = head[i];
            i += 1;
        }
        bytes
    };
    assert_eq!(
        read(&MAX),
        Err(ImportFailed::Rejected(Rejection::FileTooLarge))
    );
    assert!(read(&MAX[..theme_reader::MAX_BYTES]).is_ok());
    let id = ThemeId::new("ok").unwrap();
    let (found, v) = read(b"[theme]\nid=\"ok\"\nbase=\"day\"\n[shape]\npanel_height=123").unwrap();
    assert_eq!(found, id);
    assert_eq!(v.panel_height, Some(64));
    assert!(v.settings().any(|value| value == Value::Theme(Theme::Day)));
    assert_eq!(current(), before);
    let deadline = || Deadline::At(clock_get().unwrap() + 9_000_000_000);
    assert_eq!(
        settings.import_theme(id, &v, deadline()).unwrap().result,
        ThemeResult::Ok
    );
    assert_eq!(current(), before);
    let (_, other) = read(b"[theme]\nid=\"ok\"\nbase=\"night\"").unwrap();
    assert_eq!(
        settings
            .import_theme(id, &other, deadline())
            .unwrap()
            .result,
        ThemeResult::Exists
    );
    let report = settings.theme_file(ThemeOp::Check, id, deadline()).unwrap();
    assert_eq!(report.result, ThemeResult::Ok);
    // Only the first candidate has a reserved panel height.
    assert_eq!(report.unused, 1);
    assert_eq!(current(), before);
    imports(theme_importer::Rights {
        image: image.handle(),
        image_len: len,
        spawner,
        settings,
    });
    assert_eq!(current(), before);
    let _ = libtoren::debug_write("theme-reader: isolation checks passed\n");
}

const PICKED: &[u8] = b"[theme]\nid=\"picked\"\nbase=\"day\"\n";
const STACK: u64 = 0x5100_0000;
const STACK_SIZE: u64 = 64 * 1024;

/// How the picked file's server behaves: the badge of the capability.
#[derive(Clone, Copy)]
#[repr(u64)]
enum File {
    /// Seven bytes at a time.
    Slow = 1,
    Writable,
    Folder,
    Huge,
    Grows,
    Silent,
    Broken,
}

/// The whole import with picked files that misbehave. The worker's own process
/// needs the kernel part of #670; everything it does with a file runs here.
fn imports(rights: theme_importer::Rights) {
    static mut BUF: [u8; theme_reader::MAX_BYTES] = [0; theme_reader::MAX_BYTES];
    let files = Endpoint::create().unwrap();
    let server = Endpoint(files.handle());
    // SAFETY: a stack in a window nothing else in the shell's startup uses.
    unsafe {
        libtoren::mem_map(libtoren::window(STACK), STACK_SIZE, 1).unwrap();
        libtoren::thread_create(
            toren_reader_test_files as *const () as u64,
            libtoren::window(STACK) + STACK_SIZE,
            files.handle().raw().into(),
        )
        .unwrap();
    }
    let import = |file: File| {
        let picked = server.mint(rights::SEND, 0, file as u64).unwrap();
        let start = clock_get().unwrap();
        // SAFETY: only this thread uses BUF and the reader's window.
        let outcome = unsafe {
            let buf = &raw mut BUF;
            theme_importer::import(toren_fs::FileHandle::from_owned(picked), rights, &mut *buf)
        };
        assert!(clock_get().unwrap() - start < toren_settings::import::LIMIT_NS);
        outcome
    };
    let id = ThemeId::new("picked").unwrap();
    for file in [File::Writable, File::Folder, File::Grows, File::Silent] {
        assert_eq!(import(file), Outcome::Unreadable);
    }
    assert_eq!(
        import(File::Huge),
        Outcome::Rejected(Rejection::FileTooLarge)
    );
    assert_eq!(import(File::Broken), Outcome::Rejected(Rejection::Syntax));
    assert_eq!(import(File::Slow), Outcome::Saved(id));
    assert_eq!(import(File::Slow), Outcome::Exists(id));
}

core::arch::global_asm!(
    ".global toren_reader_test_files",
    "toren_reader_test_files:",
    "and rsp, -16",
    "call {main}",
    "ud2",
    main = sym serve_files,
);

unsafe extern "C" {
    fn toren_reader_test_files();
}

/// Answers `STAT` (20) and `READ_AT` (21) of user/tfs-protocol.rs.
extern "C" fn serve_files(raw: u64) -> ! {
    let endpoint = Endpoint(Handle::from_raw(raw as u32).unwrap());
    loop {
        let mut buf = [0; MAX_MESSAGE];
        let mut message = Message::new(&mut buf).unwrap();
        let Ok(mut token) = endpoint.recv(&mut message, Deadline::Never) else {
            libtoren::thread_exit();
        };
        let badge = token.badge().unwrap();
        let is = |file: File| badge == file as u64;
        if is(File::Silent) {
            // Never answered: the caller must give up by itself.
            continue;
        }
        let (op, offset) = {
            let request = Packet::decode(message.bytes()).unwrap();
            (request.op, u64_at(request.payload, 0).unwrap_or(0) as usize)
        };
        let text = if is(File::Broken) { b"[theme" } else { PICKED };
        let size = match () {
            () if is(File::Huge) => theme_reader::MAX_BYTES as u64 + 1,
            () if is(File::Grows) && op == 21 => text.len() as u64 + 1,
            () => text.len() as u64,
        };
        let out = &mut buf[HEADER_SIZE..];
        let len = if op == 20 {
            out[..18].fill(0);
            out[0] = if is(File::Folder) { 2 } else { 1 };
            out[1] = if is(File::Writable) { 3 } else { 1 };
            out[2..10].copy_from_slice(&size.to_le_bytes());
            18
        } else {
            let data = &text[offset..];
            let data = &data[..data.len().min(7)];
            out[..8].copy_from_slice(&size.to_le_bytes());
            out[8..8 + data.len()].copy_from_slice(data);
            8 + data.len()
        };
        let len = header(&mut buf, 3, 3, op, 0, len).unwrap();
        let mut reply = Message::new(&mut buf).unwrap();
        reply.set_len(len).unwrap();
        let _ = token.reply(reply);
    }
}
