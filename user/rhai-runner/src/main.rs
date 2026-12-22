// SPDX-License-Identifier: MIT OR Apache-2.0
//! `rhai-runner`: run one Rhai script, then exit (ADR-0011, ADR-0040). The user shell starts
//! it for `rhai <file> [arguments]`, with the arguments `lang=<code> <file> [arguments]`.
//!
//! Capabilities: only `tfs`, the file service's path endpoint, to read the script. The runner
//! closes it before the script's first operation, so a script holds no capability at all: it
//! can compute and print, nothing else (`script.rs` lists what it sees). Ctrl+C in the shell
//! ends this process; the engine's own limits end a script that runs too long or grows too
//! large. Output goes to the console (`debug_write`), with control characters replaced. The
//! exit code is 0 when the script ends, the value it passed to `exit`, or 1 on any error.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod script;

#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;

#[cfg(target_os = "none")]
mod heap;

#[cfg(target_os = "none")]
mod target {
    extern crate alloc;

    use crate::script::{self, Failure, LIMITS};
    use crate::text::{self, Msg};
    use alloc::string::String;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use libtoren::startup::Startup;
    use libtoren::{Endpoint, Handle, OwnedHandle, clock_get, debug_write};
    use toren_fs::FileError;
    use toren_i18n::Value;

    libtoren::entry!(run);

    /// The worker thread's stack: the engine recurses once per nested call and expression,
    /// far past the 16 KiB start stack. 48 calls of the deepest kind measured on the host
    /// stay below a quarter of this.
    const STACK_BASE: u64 = 0x3000_1000;
    const STACK_SIZE: u64 = 4 * 1024 * 1024;
    /// The longest argument line kept for the worker.
    const ARGS_MAX: usize = 512;

    static ARGS: ArgsBuf = ArgsBuf(core::cell::UnsafeCell::new([0; ARGS_MAX]));
    static ARGS_LEN: AtomicUsize = AtomicUsize::new(0);
    static TFS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

    struct ArgsBuf(core::cell::UnsafeCell<[u8; ARGS_MAX]>);
    // SAFETY: written once by `run` before the worker starts, then only read.
    unsafe impl Sync for ArgsBuf {}

    fn run(start: Startup<'_>) -> u32 {
        if let Some(tfs) = start.capability("tfs") {
            TFS.store(tfs.raw(), Ordering::Release);
        }
        let args = start.args().as_bytes();
        let len = args.len().min(ARGS_MAX);
        // SAFETY: the worker does not exist yet; nothing else touches `ARGS`.
        unsafe { (&mut *ARGS.0.get())[..len].copy_from_slice(&args[..len]) };
        ARGS_LEN.store(len, Ordering::Release);
        if crate::heap::init().is_err() {
            let _ = debug_write("rhai: no memory for the heap\n");
            return 1;
        }
        // SAFETY: STACK_BASE.. is reserved for the worker's stack.
        let started = unsafe {
            libtoren::mem_map(
                libtoren::window(STACK_BASE),
                STACK_SIZE,
                crate::heap::MAP_WRITE,
            )
            .and_then(|_| {
                libtoren::thread_create(
                    worker_start as *const () as u64,
                    libtoren::window(STACK_BASE) + STACK_SIZE,
                    0,
                )
            })
        };
        if started.is_err() {
            let _ = debug_write("rhai: no worker thread\n");
            return 1;
        }
        // The worker ends the process with its exit code.
        libtoren::thread_exit()
    }

    // Entered on a 16-aligned stack with no return address: align for the System V call.
    core::arch::global_asm!(
        ".global rhai_worker_start",
        "rhai_worker_start:",
        "and rsp, -16",
        "call {main}",
        "ud2",
        main = sym worker_main,
    );
    unsafe extern "C" {
        #[link_name = "rhai_worker_start"]
        fn worker_start();
    }

    extern "C" fn worker_main(_: u64) -> ! {
        let len = ARGS_LEN.load(Ordering::Acquire);
        // SAFETY: written before the worker started, read-only since.
        let bytes = unsafe { &(&*ARGS.0.get())[..len] };
        let line = core::str::from_utf8(bytes).unwrap_or("");
        let (lang, rest) = match line.strip_prefix("lang=") {
            Some(r) => r.split_once(' ').unwrap_or((r, "")),
            None => ("en", line),
        };
        let Some(texts) = text::Texts::new(lang) else {
            let _ = debug_write("rhai: translations do not parse\n");
            libtoren::exit(1)
        };
        let code = main(&texts, rest.trim());
        libtoren::exit(code)
    }

    fn main(texts: &text::Texts, line: &str) -> u32 {
        let (file, rest) = line.split_once(' ').unwrap_or((line, ""));
        if file.is_empty() {
            say(&texts.text(Msg::Usage));
            return 1;
        }
        let source = match read(file) {
            Ok(s) => s,
            Err(why) => {
                say(&why.message(texts, file));
                return 1;
            }
        };
        let args = script::split_args(rest);
        let now = || clock_get().unwrap_or(0);
        match script::run(&source, &args, print, now, &LIMITS) {
            Ok(code) => u32::from(code),
            Err(failure) => {
                say(&failure_text(texts, file, &failure));
                1
            }
        }
    }

    enum ReadFail {
        NoService,
        File(FileError),
        NotText,
    }

    impl ReadFail {
        fn message(&self, texts: &text::Texts, file: &str) -> String {
            let f = ("file", Value::Str(file));
            match self {
                ReadFail::NoService => texts.text(Msg::NoFileService),
                ReadFail::NotText => texts.format(Msg::NotText, &[f]),
                ReadFail::File(FileError::NotFound) => texts.format(Msg::NotFound, &[f]),
                ReadFail::File(FileError::TooLarge) => texts.format(
                    Msg::TooLarge,
                    &[f, ("kib", Value::Int((LIMITS.source_bytes / 1024) as i64))],
                ),
                // The file service's own short English reason is data here (ADR-0040).
                ReadFail::File(e) => {
                    texts.format(Msg::ReadFailed, &[f, ("reason", Value::Str(e.text()))])
                }
            }
        }
    }

    /// Read the script, then close the file service capability: the script runs without it.
    fn read(file: &str) -> Result<String, ReadFail> {
        let raw = TFS.swap(0, Ordering::AcqRel);
        if raw == 0 {
            return Err(ReadFail::NoService);
        }
        let tfs =
            OwnedHandle::from_received(Handle::from_raw(raw).map_err(|_| ReadFail::NoService)?);
        let mut path = String::new();
        if !file.starts_with('/') {
            path.push('/');
        }
        path.push_str(file);
        let mut bytes = alloc::vec![0; LIMITS.source_bytes];
        let read = toren_fs::read_path(Endpoint(tfs.handle()), path.as_bytes(), &mut bytes);
        drop(tfs);
        bytes.truncate(read.map_err(ReadFail::File)?);
        String::from_utf8(bytes).map_err(|_| ReadFail::NotText)
    }

    fn failure_text(texts: &text::Texts, file: &str, failure: &Failure) -> String {
        let f = ("file", Value::Str(file));
        let int = |n: usize| Value::Int(n as i64);
        match failure {
            Failure::Syntax {
                line,
                column,
                detail,
            } => texts.format(
                Msg::Syntax,
                &[
                    f,
                    ("line", int(*line)),
                    ("column", int(*column)),
                    ("detail", Value::Str(detail)),
                ],
            ),
            Failure::Runtime {
                line,
                column,
                detail,
            } => texts.format(
                Msg::Error,
                &[
                    f,
                    ("line", int(*line)),
                    ("column", int(*column)),
                    ("detail", Value::Str(detail)),
                ],
            ),
            Failure::Operations => texts.format(
                Msg::LimitOperations,
                &[f, ("count", Value::Int(LIMITS.operations as i64))],
            ),
            Failure::Time => texts.format(
                Msg::LimitTime,
                &[
                    f,
                    (
                        "seconds",
                        Value::Int((LIMITS.time_ns / 1_000_000_000) as i64),
                    ),
                ],
            ),
            Failure::CallDepth => {
                texts.format(Msg::LimitDepth, &[f, ("levels", int(LIMITS.call_levels))])
            }
            Failure::Size { what } => {
                texts.format(Msg::LimitSize, &[f, ("what", Value::Str(what))])
            }
        }
    }

    /// One line from the script (`print`, `debug`).
    fn print(text: &str) {
        let mut line = script::clean(text);
        line.push('\n');
        write(&line);
    }

    /// One line of the runner's own.
    fn say(text: &str) {
        write(text);
        write("\n");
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
