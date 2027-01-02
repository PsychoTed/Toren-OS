// SPDX-License-Identifier: MIT OR Apache-2.0

mod bus;
mod direct;
mod enter;
mod graphics;
mod heap;
mod host;
mod later;
mod link;
mod lock;
mod memory;
mod network;
mod ranges;
mod room;
mod service;
mod sound;
mod threads;
mod window;
mod windows;

use crate::app;
use crate::files::Disk;
use crate::wine;
use alloc::format;
use alloc::vec::Vec;
use core::ops::Range;
use host::{Capabilities, FileService, OpenCapabilities, Toren};
use libtoren::{Endpoint, Handle, debug_write, exit, startup::Startup, window};
use link::Shared;
use linux_image::input::Input;
use linux_image::{PAGE, PROGRAM_REGION, PROGRAM_SPACE, RUNTIME_REGION};
use linux_image::{places, x_server};
use network::Net;
use threads::Threads;
use toren_linux::{
    Config, CounterClock, FastClock, Files, Host, HostError, Image, Kind, Process,
    ProcessorCounter, Program, Protection, Registers, SOUND_SERVER, Status, WINDOW_SERVER,
};

libtoren::entry!(run);

// Offsets in the mapping window.
/// As much of it as the runtime needs (`heap.rs`). `linux/tests/programs/locked_in.rs` knows how far from [`STACK`] it begins. With a million mappings in the program that is about 200 MiB.
const HEAP: Range<u64> = 0x1000_0000..0x3000_0000;
const PROGRAM: u64 = 0x3000_0000;
const INPUT: u64 = 0x3800_0000;
/// In the service: the two rings with the sound (`sound.rs`).
const SOUND: [u64; 2] = [0x3880_0000, 0x3890_0000];
/// In the service: a page for each open graphics card (`graphics.rs`).
const CARDS: u64 = 0x38a0_0000;
/// What the file service shares for a large read (`host.rs`).
const SHARED: u64 = 0x3900_0000;
/// A page for each place that the program has files in.
const COUNTS_PAGES: u64 = 0x3980_0000;
/// The states of the program's network sockets (`network.rs`).
const SOCKET_STATES: u64 = 0x39c0_0000;
/// The system's font, while an app is prepared.
const FONT: u64 = 0x3a00_0000;
/// The programs of the app's own X server, while it is prepared.
const X_SERVER: u64 = 0x3b00_0000;
/// The runtime's stacks, one for each thread (`threads.rs`).
const STACK: u64 = 0x4000_0000;
/// In the service: the memory of windows (`ranges.rs`).
const RANGES: u64 = 0x10_0000_0000;
/// The part of the window that the program cannot use.
const WINDOW: Range<u64> = 0..0x6000_0000;

/// The kernel puts the first stack and the startup page in parts of this size, with nothing else.
const FIRST_PAGES: u64 = 2 << 20;

/// For the library. The kernel gives a program 16 KiB.
const STACK_SIZE: u64 = 256 << 10;
/// The program's own stack. All of it is memory from the start.
const PROGRAM_STACK: u64 = 1 << 20;
/// The end of the program's addresses is up to this many pages lower, at random.
const RANDOM_PAGES: u64 = 1 << 28;
/// How many processors a program that shows web pages is told of, on every machine (ADR-0068). It is a common number.
const PROCESSORS_FOR_PAGES: u32 = 4;
/// The first program's number.
const PID: u32 = 100;
const USER: u32 = 1000;
/// As a shell reports a program that could not be started.
const NOT_STARTED: u32 = 126;
/// Added to the signal that ended a program, as a shell does.
const SIGNALLED: u32 = 128;

struct Runtime {
    host: Toren,
    process: Process,
    /// Unknown system calls that the program made before this process was copied from its parent's.
    reported: Vec<u32>,
}

core::arch::global_asm!(include_str!("../../../../linux/src/vdso.s"));

/// What programs read the clock with, where the processor's counter serves for that.
fn fast_clock() -> Option<FastClock> {
    unsafe extern "C" {
        static linux_vdso_start: u8;
        static linux_vdso_end: u8;
    }
    let [at_zero, rate] = libtoren::processor_counter().ok()?;
    let (start, end) = (&raw const linux_vdso_start, &raw const linux_vdso_end);
    // SAFETY: the assembler put both there, one after the other, and nothing writes to it.
    let code = unsafe { core::slice::from_raw_parts(start, end as usize - start as usize) };
    let counter = ProcessorCounter { at_zero, rate };
    Some(FastClock { code, counter })
}

fn fail(what: &str) -> ! {
    let _ = debug_write(&format!("linux: {what}\n"));
    exit(NOT_STARTED)
}

fn run(startup: Startup<'_>) -> u32 {
    if heap::init().is_err() {
        return NOT_STARTED;
    }
    // SAFETY: nothing else uses this part of the window. `begin` starts on an empty stack, and
    // `startup` stays where it is as long as the process lives.
    unsafe {
        let stack = window(STACK);
        if libtoren::mem_map(stack, STACK_SIZE, heap::MAP_WRITE | heap::MAP_ON_DEMAND).is_err() {
            fail("no memory");
        }
        enter::on_stack(threads::stack_end(0), begin, &raw const startup as u64)
    }
}

extern "C" fn begin(startup: u64) -> ! {
    // SAFETY: from `run`, whose frame stays.
    let startup = unsafe { &*(startup as *const Startup<'_>) };
    if let Some(requests) = startup.capability("requests") {
        service::run(startup, requests);
    }
    let mut words = startup.args().split_whitespace();
    let number = |word: Option<&str>| u64::from_str_radix(word?, 16).ok();
    let numbers = [words.next(), words.next(), words.next()].map(number);
    let folders = words.next().unwrap_or_default();
    let servers = number(words.next());
    let language = words.next().unwrap_or_default();
    let zone = words.next().unwrap_or_default();
    let colours = words.next().unwrap_or_default();
    let ([Some(base), Some(from), Some(len)], Some(servers)) = (numbers, servers) else {
        fail("this program is started with the command `linux`");
    };
    let mut args: Vec<&[u8]> = words.map(str::as_bytes).collect();
    let Some(name) = args.first() else {
        fail("no program");
    };
    let name = match name {
        [b'/', ..] => name.to_vec(),
        _ => [b"/bin/", *name].concat(),
    };
    let names = ["program", "service", "wake", "input", "new-code", "copier"];
    let [
        Some(object),
        Some(service),
        Some(wake),
        Some(input),
        Some(new_code),
        Some(copier),
    ] = names.map(|name| startup.capability(name))
    else {
        fail("a capability is missing");
    };
    let folder_handles = places::GRANTS.map(|name| startup.capability(name));
    let capabilities = Capabilities {
        open: Some(OpenCapabilities {
            files: folder_handles,
            input,
            console: startup.capability("console"),
        }),
        new_code,
        copier,
    };
    let at = window(INPUT);
    // SAFETY: nothing else uses this part of the window, and it is only unmapped when nobody has the reference any
    // more (`Toren::confine`). The object is as long as a page, which has room for an `Input`, whose fields can all be
    // changed by others.
    let input: &'static Input = unsafe {
        if libtoren::mem_map_object(input, at, true).is_err() {
            fail("cannot map the input");
        }
        &*(at as *const Input)
    };
    let at = window(PROGRAM);
    // SAFETY: nothing else uses this part of the window.
    let mapped = match unsafe { libtoren::mem_map_object(object, at, false) } {
        Ok(pages) => pages * PAGE,
        Err(e) => fail(&format!("cannot map the program file ({e:?})")),
    };
    if from.checked_add(len).is_none_or(|end| end > mapped) {
        fail("the program file is too short");
    }
    // SAFETY: just mapped, and never unmapped. The launcher does not write to it any more.
    let file = unsafe { core::slice::from_raw_parts((at + from) as *const u8, len as usize) };
    let image = match Image::parse(file) {
        Ok(image) => image,
        Err(e) => fail(&format!("not a program for Linux on x86-64 ({e:?})")),
    };
    let code = image
        .segments
        .iter()
        .filter(|s| s.prot == Protection::ReadExecute)
        .map(|s| base + s.start..base + s.end)
        .collect();
    let mut files = open_folders(folders, folder_handles);
    let is_app = !files.has_one_place();
    let has_users = files.has_place(places::USER.as_bytes());
    let is_wine = is_app && wine::is_wine(&name);
    let has_driver = is_app && files.has_place(places::GRAPHICS.as_bytes());
    let mut drawing = has_driver.then_some(match is_wine {
        true => app::Drawing::Processor,
        false => app::Drawing::Card,
    });
    let mut locale = None;
    let wine_args;
    let document;
    if is_app {
        locale = app::locale(&mut files, language);
        let mut machine = [0; 16];
        let made = libtoren::random_fill(&mut machine).map_err(|_| HostError::Io);
        if let Err(e) = made.and_then(|_| app::prepare(&mut files, machine, has_users, zone)) {
            fail(&format!("cannot prepare the app's folder ({e:?})"));
        }
        if let Some(kind) = drawing
            && let Err(e) = app::prepare_driver(&mut files, kind)
        {
            let _ = debug_write(&format!("linux: nothing draws for the app ({e:?})\n"));
            drawing = None;
        }
        if capabilities.open.is_some_and(|open| open.console.is_none()) {
            let _ = app::begin_log(&mut files);
        }
        if is_wine {
            if let Err(e) = wine::put_dialogs(&mut files, &WINE_DIALOGS) {
                let _ = debug_write(&format!(
                    "linux: no file dialog for Windows programs ({e:?})\n"
                ));
            }
            if !wine::makes_windows(&args) {
                prepare_wine(&mut files, colours, startup.capability("font-regular"));
            }
            let x11 = prepare_x_server(&mut files, startup.capability("x-server"));
            wine_args = wine::arguments(&args, wine::colours(colours).is_some(), x11);
            args = wine_args.iter().map(Vec::as_slice).collect();
        } else {
            // The file that the app is to open. One for an app that runs is not for the programs that it starts.
            let own = linux_image::input::FILE.as_bytes();
            if let Some(arg) = args.iter_mut().find(|arg| **arg == own) {
                document = input.take_document();
                if let Some(document) = &document {
                    *arg = document.path();
                }
            }
        }
    } else {
        // Programs count on it. Whether it can be made matters only to those that use it.
        let root = files.root();
        if matches!(files.lookup(root, b"tmp"), Err(HostError::NotFound)) {
            let _ = files.create(root, b"tmp", Kind::Folder, 0o1777);
        }
    }
    let mut id = [0; linux_image::input::NAME];
    let id = input.app(&mut id).filter(|_| is_app);
    // Windows programs are games and the like, and what they are is not written anywhere.
    let shows_pages = is_app && !is_wine && app::shows_pages(&mut files, id);
    let threads = match Threads::new(PID) {
        Ok(threads) => threads,
        Err(e) => fail(&format!("no notification ({e:?})")),
    };
    let shared = Shared::new(service, wake, PID, files);
    let net = Net::new(startup.capability("net"), shared.wake());
    let clock = fast_clock();
    let own_clock = clock.and_then(|clock| CounterClock::new(clock.counter));
    let mut host = Toren::new(code, shared, capabilities, input, threads, net, own_clock);
    let mut random = [0; 8];
    if host.random(&mut random).is_err() {
        fail("no random numbers");
    }
    let end = PROGRAM_SPACE.end - u64::from_le_bytes(random) % RANDOM_PAGES * PAGE;
    let [stack, page] = [&raw const *startup as u64, startup.args().as_ptr() as u64].map(|at| {
        let start = at - at % FIRST_PAGES;
        start..start + FIRST_PAGES
    });
    let config = Config {
        space: PROGRAM_SPACE.start..end,
        reserved: Vec::from([
            window(WINDOW.start)..window(WINDOW.end),
            RUNTIME_REGION,
            stack,
            page,
        ]),
        base,
        bases: PROGRAM_REGION,
        stack_size: PROGRAM_STACK,
        pid: PID,
        user: USER,
        // ADR-0068: for a web page every machine has the same number of processors. The threads run on all that there are in either
        // case. This is how many of them a program starts.
        cpus: match shows_pages {
            true => PROCESSORS_FOR_PAGES,
            false => input.processors(),
        },
        faults: true,
        hwcap: core::arch::x86_64::__cpuid(1).edx,
        clock,
        release: "5.15.0-toren",
        // ADR-0068: an app that shows web pages is told a memory cap of 8 GiB, so every machine with at
        // least that much looks alike to a page (same deviceMemory, /proc/meminfo, JS heap limit). Others
        // are told the real size, by which games choose their settings. The cap only lowers the reported
        // total, never raises it, so it can starve no program; free and available stay real.
        memory_cap: shows_pages.then_some(8 << 30),
    };
    // Where the name of the window server is.
    const RUNTIME_FOLDER: &[u8] = b"XDG_RUNTIME_DIR=/run";
    let id = id.map(|id| [app::ID, id].concat());
    let window_server = [b"WAYLAND_DISPLAY=", WINDOW_SERVER].concat();
    let mut env: Vec<&[u8]> = match is_app {
        true => {
            let mut env = app::environment(drawing);
            env.push(locale.unwrap_or(app::NO_LANGUAGE));
            env.extend(id.as_deref());
            if is_wine {
                env.extend(wine::ENVIRONMENT);
            }
            env
        }
        false => Vec::from([&b"PATH=/bin"[..], b"HOME=/", b"TERM=ansi"]),
    };
    // PulseAudio's library would look for the server in more places, and start one.
    let sound_server = [b"PULSE_SERVER=unix:", SOUND_SERVER].concat();
    if servers & places::HAS_SOUND != 0 {
        env.push(&sound_server);
    }
    if servers & places::HAS_WINDOWS != 0 {
        // GTK 3 looks for no window server without the folder, although it does not need it, and Qt none
        // without the type.
        env.extend([
            &window_server[..],
            RUNTIME_FOLDER,
            b"XDG_SESSION_TYPE=wayland",
        ]);
    }
    let program = Program {
        file,
        name: &name,
        args: &args,
        env: &env,
        folder: b"/",
    };
    let (process, start) = match Process::load(&mut host, config, program) {
        Ok(loaded) => loaded,
        Err(e) => fail(&format!("cannot load the program ({e:?})")),
    };
    let registers = Registers {
        rip: start.entry,
        rsp: start.stack,
        // Interrupts are on, and bit 1 is always set.
        rflags: 0x202,
        ..Registers::default()
    };
    let e = threads::run(
        Runtime {
            host,
            process,
            reported: Vec::new(),
        },
        registers,
    );
    fail(&format!("this kernel cannot run Linux programs ({e:?})"))
}

/// What `make wine-dialogs` built. Empty if this program was built without.
const WINE_DIALOGS: [(&[u8], &[u8]); 3] = [
    (b"ask", include_bytes!(concat!(env!("OUT_DIR"), "/ask"))),
    (
        b"comdlg32-x86_64.dll",
        include_bytes!(concat!(env!("OUT_DIR"), "/comdlg32-x86_64.dll")),
    ),
    (
        b"comdlg32-i386.dll",
        include_bytes!(concat!(env!("OUT_DIR"), "/comdlg32-i386.dll")),
    ),
];

/// Put the X server in the app's folder, if the shell gave one (ADR-0077). Without it the Windows programs start too.
fn prepare_x_server(files: &mut Disk<FileService>, object: Option<Handle>) -> bool {
    let Some(object) = object else {
        return false;
    };
    let at = window(X_SERVER);
    // SAFETY: nothing else uses this part of the window. The shell's object is a few MiB, and 80 are left.
    let Ok(pages) = (unsafe { libtoren::mem_map_object(object, at, false) }) else {
        return false;
    };
    let len = pages * PAGE;
    // SAFETY: just mapped, and the shell does not write to it any more.
    let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, len as usize) };
    let put = x_server::programs(bytes)
        .ok_or(HostError::Io)
        .and_then(|programs| wine::put_x_server(files, programs));
    if let Err(e) = put {
        let _ = debug_write(&format!("linux: no X server ({e:?})\n"));
    }
    // SAFETY: `bytes` is not used any more.
    let _ = unsafe { libtoren::mem_unmap(at, len) };
    let _ = object.close();
    put.is_ok()
}

/// Toren's look for Windows programs, if the desktop started them. Without it they look as Wine has them.
fn prepare_wine(files: &mut Disk<FileService>, colours: &str, font: Option<Handle>) {
    let (Some(palette), Some(font)) = (wine::colours(colours), font) else {
        return;
    };
    let at = window(FONT);
    // SAFETY: nothing else uses this part of the window.
    let Ok(pages) = (unsafe { libtoren::mem_map_object(font, at, false) }) else {
        return;
    };
    let len = pages * PAGE;
    // It has zeros after its end, up to that of the page, which no reader of fonts minds.
    // SAFETY: just mapped, and nobody writes to the system's font.
    let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, len as usize) };
    let result = wine::prepare(files, &palette, bytes);
    if let Err(e) = result {
        let _ = debug_write(&format!("linux: no look for Windows programs ({e:?})\n"));
    }
    // SAFETY: `bytes` is not used any more.
    let _ = unsafe { libtoren::mem_unmap(at, len) };
}

/// The folders that all programs of the command see as one, from the word that the shell wrote about them.
fn open_folders(word: &str, handles: [Option<Handle>; places::MOST]) -> Disk<FileService> {
    let mut services = handles
        .into_iter()
        .map_while(|handle| handle.map(|handle| FileService(Endpoint(handle))));
    let (Some((root, others)), Some(first)) = (places::read(word), services.next()) else {
        fail("there is no folder for the program");
    };
    let mut files = Disk::new(first, root);
    for place in others {
        let (Some(place), Some(service)) = (place, services.next()) else {
            fail("a folder for the program is missing");
        };
        files.add_place(place.name.as_bytes(), service, place.root, place.to_read);
    }
    for installed in places::INSTALLED {
        files.hide_times(installed.as_bytes());
    }
    files
}

/// glibc tries this call first, and then an older one that does the same.
const CLONE3: u32 = 435;

impl Runtime {
    /// Write what is left, and give back what the program shares. Nobody gets the lock after this, so no other
    /// thread does anything more.
    fn finish(&mut self, status: Status) {
        self.host.finish();
        for number in self.process.unsupported() {
            if number != CLONE3 && !self.reported.contains(&number) {
                let text = format!("linux: system call {number} is not supported\n");
                self.host.note(&text);
            }
        }
        self.host.shared.member.end(status);
    }

    /// Say how a Windows program ended. Wine tells nobody, and one that shows no window leaves nothing else to go by.
    /// In a terminal the user sees the program's own words, and no more than those.
    fn say_ended(&mut self, how: &str) {
        if self.host.has_log()
            // Wine starts a program from a copy of the one that asks for it, and that copy ends at once.
            && let Some(args) = self.process.arguments()
            && let Some(name) = wine::program_name(args)
        {
            let text = format!("toren: {name} ended {how}\n");
            self.host.note(&text);
        }
    }

    fn exit(&mut self, status: u8) -> ! {
        self.say_ended(&format!("with {status}"));
        self.finish(Status::Exit(status));
        exit(status.into())
    }

    fn killed(&mut self, signal: u32) -> ! {
        self.say_ended(&format!("by signal {signal}"));
        self.finish(Status::Killed(signal));
        // Who started another program is told, and says so itself.
        if self.is_first() {
            let text = format!("linux: the program was ended by signal {signal}\n");
            self.host.note(&text);
        }
        exit(SIGNALLED + signal)
    }

    /// The program that the shell started.
    fn is_first(&self) -> bool {
        self.host.shared.member.pid() == PID
    }
}
