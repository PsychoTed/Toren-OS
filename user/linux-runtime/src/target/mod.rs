// SPDX-License-Identifier: MIT OR Apache-2.0

mod enter;
mod heap;
mod host;

use crate::files::Disk;
use alloc::format;
use alloc::vec::Vec;
use core::ops::Range;
use host::{FileService, Toren};
use libtoren::{Endpoint, Notification, debug_write, exit, startup::Startup, window};
use linux_image::input::Input;
use linux_image::{PAGE, PROGRAM_SPACE};
use toren_linux::{
    Config, Files, Host, HostError, Image, Kind, Outcome, Process, Program, Protection, Registers,
};

libtoren::entry!(run);

// Offsets in the mapping window.
const HEAP: u64 = 0x1000_0000;
const STACK: u64 = 0x2000_0000;
const PROGRAM: u64 = 0x3000_0000;
const INPUT: u64 = 0x3800_0000;
/// The part of the window that the program cannot use.
const WINDOW: Range<u64> = 0..0x4000_0000;

/// For the library. The kernel gives a program 16 KiB.
const STACK_SIZE: u64 = 256 << 10;
/// The program's own stack. All of it is memory from the start.
const PROGRAM_STACK: u64 = 1 << 20;
/// The end of the program's addresses is up to this many pages lower, at random.
const RANDOM_PAGES: u64 = 1 << 28;
/// The program's number. There are no others that it could see.
const PID: u32 = 100;
const USER: u32 = 1000;
/// As a shell reports a program that could not be started.
const NOT_STARTED: u32 = 126;
/// Added to the signal that ended a program, as a shell does.
const SIGNALLED: u32 = 128;

struct Runtime {
    host: Toren,
    process: Process,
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
        if libtoren::mem_map(stack, STACK_SIZE, heap::MAP_WRITE).is_err() {
            fail("no memory");
        }
        enter::on_stack(stack + STACK_SIZE, begin, &raw const startup as u64)
    }
}

extern "C" fn begin(startup: u64) -> ! {
    // SAFETY: from `run`, whose frame stays.
    let startup = unsafe { &*(startup as *const Startup<'_>) };
    let mut words = startup.args().split_whitespace();
    let mut number = || u64::from_str_radix(words.next()?, 16).ok();
    let numbers = [number(), number(), number(), number()];
    let [Some(base), Some(from), Some(len), Some(root)] = numbers else {
        fail("this program is started with the command `linux`");
    };
    let args: Vec<&[u8]> = words.map(str::as_bytes).collect();
    let Some(name) = args.first() else {
        fail("no program");
    };
    let name = match name {
        [b'/', ..] => name.to_vec(),
        _ => [b"/bin/", *name].concat(),
    };
    let capabilities = ["program", "input", "wake", "files"].map(|name| startup.capability(name));
    let [Some(object), Some(input), Some(wake), Some(files)] = capabilities else {
        fail("a capability is missing");
    };
    let at = window(INPUT);
    // SAFETY: nothing else uses this part of the window, and it is never unmapped. The object is as
    // long as a page, which has room for an `Input`, whose fields can all be changed by others.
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
    if image.interpreter.is_some() {
        fail("dynamically linked programs cannot run yet");
    }
    let code = image
        .segments
        .iter()
        .filter(|s| s.prot == Protection::ReadExecute)
        .map(|s| base + s.start..base + s.end)
        .collect();
    let mut files = Disk::new(FileService(Endpoint(files)), root);
    // Programs count on it. Whether it can be made matters only to those that use it.
    if files.lookup(root, b"tmp") == Err(HostError::NotFound) {
        let _ = files.create(root, b"tmp", Kind::Folder, 0o1777);
    }
    let mut host = Toren::new(code, files, input, Notification(wake));
    let mut random = [0; 8];
    if host.random(&mut random).is_err() {
        fail("no random numbers");
    }
    let end = PROGRAM_SPACE.end - u64::from_le_bytes(random) % RANDOM_PAGES * PAGE;
    let own = [WINDOW].map(|w| window(w.start)..window(w.end));
    let config = Config {
        space: PROGRAM_SPACE.start..end,
        reserved: own.into(),
        base,
        stack_size: PROGRAM_STACK,
        pid: PID,
        user: USER,
        cpus: 1,
        hwcap: core::arch::x86_64::__cpuid(1).edx,
        release: "5.15.0-toren",
    };
    let program = Program {
        file,
        name: &name,
        args: &args,
        env: &[b"PATH=/bin", b"HOME=/"],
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
    match enter::program(
        Runtime { host, process },
        window(STACK) + STACK_SIZE,
        registers,
    ) {
        Err(e) => fail(&format!("this kernel cannot run Linux programs ({e:?})")),
    }
}

impl Runtime {
    /// Answer a system call. Returns when the program can go on.
    fn syscall(&mut self, registers: &mut Registers) {
        let key = self.process.thread();
        self.process.look(&mut self.host);
        let mut interrupted = false;
        loop {
            let mut outcome = if interrupted {
                self.process.interrupt(&mut self.host, key, registers)
            } else {
                self.process.syscall(&mut self.host, key, registers)
            };
            // There is only one process yet.
            if outcome == Outcome::Fork {
                let none = Err(HostError::NotSupported);
                outcome = self.process.forked(&mut self.host, registers, none);
            }
            match outcome {
                Outcome::Continue if self.process.must_stop(key) => interrupted = true,
                Outcome::Continue => return,
                Outcome::Wait => self.wait(key),
                Outcome::Exit(status) => self.end(status.into(), None),
                Outcome::EndThread => self.end(0, None),
                Outcome::Killed(signal) => self.end(SIGNALLED + signal, Some(signal)),
                Outcome::Fork | Outcome::Spawn => fail("a second process"),
            }
        }
    }

    fn wait(&mut self, key: u32) {
        while !self.process.can_continue(&mut self.host, key) {
            let deadline = self.process.wakes_at(key).min(self.host.deadline);
            self.host.sleep(deadline);
            self.process.look(&mut self.host);
        }
    }

    fn end(&mut self, status: u32, signal: Option<u32>) -> ! {
        self.host.finish();
        for number in self.process.unsupported() {
            let _ = debug_write(&format!("linux: system call {number} is not supported\n"));
        }
        if let Some(signal) = signal {
            let _ = debug_write(&format!(
                "linux: the program was ended by signal {signal}\n"
            ));
        }
        exit(status)
    }
}
