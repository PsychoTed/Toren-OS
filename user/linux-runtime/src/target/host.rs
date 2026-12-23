// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the library needs from the system, with Toren's system calls.

use super::heap::{MAP_ON_DEMAND, MAP_WRITE};
use super::threads::Threads;
use crate::files::{Disk, Service};
use crate::pages::{Pages, State};
use crate::protocol;
use crate::text::{Output, for_console};
use alloc::vec::Vec;
use core::ops::Range;
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::wire::{HEADER_SIZE, MAX_MESSAGE};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, clock_get, console_size, console_write,
    debug_write, file_time_ns,
};
use linux_image::input::{Input, Mode};
use toren_linux::ram::PipeTable;
use toren_linux::{
    Bases, Children, Clock, ExtendedState, Host, HostError, Info, Processes, Protection, Registers,
    Source, Status, Stream, Target, Terminal,
};

/// The most that the kernel maps in one call.
const MAX_MAP: u64 = 16 << 20;
/// What a process can have (docs/MEMORY.md).
const MEMORY: u64 = 64 << 20;

pub struct Toren {
    pages: Pages,
    /// The program's code, which the kernel mapped when it created the process.
    code: Vec<Range<u64>>,
    /// The right to turn pages into code (`new-code`, ADR-0047).
    new_code: Handle,
    files: Disk<FileService>,
    pipes: PipeTable,
    alone: Alone,
    output: [Output; 2],
    /// What the user types.
    input: &'static Input,
    /// The program's terminal. Without one it writes as other programs do.
    console: Option<Handle>,
    terminal: Terminal,
    pub threads: Threads,
    /// The library has asked whether there is input.
    pub asked_for_input: bool,
    /// When the library wants to look again ([`Host::interrupt_at`]), and whether that has changed
    /// since the threads that sleep were told.
    pub deadline: u64,
    pub deadline_is_new: bool,
    /// The thread lets others run when it has given the lock back.
    pub yields: bool,
}

/// The endpoint for the program's folder. A disk can be slow, so there is no limit to the time; the user can
/// end the program.
pub struct FileService(pub Endpoint);

impl Service for FileService {
    fn call(
        &mut self,
        op: u32,
        message: &mut [u8; MAX_MESSAGE - HEADER_SIZE],
        len: usize,
    ) -> Result<(u32, usize), HostError> {
        let mut buf = [0; MAX_MESSAGE];
        let size = protocol::encode(&mut buf, op, len).map_err(|_| HostError::Io)?;
        buf[HEADER_SIZE..size].copy_from_slice(&message[..len]);
        let mut request = Message::new(&mut buf).map_err(host_error)?;
        request.set_len(size).map_err(host_error)?;
        self.0
            .call(&mut request, Deadline::Never)
            .map_err(host_error)?;
        let reply = protocol::decode(request.bytes()).map_err(|_| HostError::Io)?;
        message[..reply.payload.len()].copy_from_slice(reply.payload);
        Ok((reply.op, reply.payload.len()))
    }
}

fn host_error(e: Error) -> HostError {
    match e {
        Error::NoMemory => HostError::NoMemory,
        Error::CapDenied | Error::CapRevoked => HostError::Denied,
        Error::NotSupported | Error::WxViolation => HostError::NotSupported,
        Error::InvalidArgument => HostError::Fault,
        _ => HostError::Io,
    }
}

fn pieces(range: Range<u64>) -> impl Iterator<Item = (u64, u64)> {
    let end = range.end;
    range
        .step_by(MAX_MAP as usize)
        .map(move |at| (at, (end - at).min(MAX_MAP)))
}

/// Give pages back to the kernel. It skips those that are not mapped.
fn drop_pages(range: Range<u64>) {
    for (at, len) in pieces(range) {
        // SAFETY: the callers pass only pages of the program, which the runtime has no references
        // to. If the program still uses them that is its own fault.
        let _ = unsafe { libtoren::mem_unmap(at, len) };
    }
}

/// New zeroed pages, all or nothing. They are there when the program touches them.
fn new_pages(range: Range<u64>, flags: u64) -> Result<(), HostError> {
    for (at, len) in pieces(range.clone()) {
        // SAFETY: the library gives the program only addresses outside the runtime, and the kernel
        // refuses pages that are mapped.
        if let Err(e) = unsafe { libtoren::mem_map(at, len, flags | MAP_ON_DEMAND) } {
            if at > range.start {
                drop_pages(range.start..at);
            }
            return Err(host_error(e));
        }
    }
    Ok(())
}

impl Toren {
    pub fn new(
        code: Vec<Range<u64>>,
        new_code: Handle,
        files: Disk<FileService>,
        input: &'static Input,
        console: Option<Handle>,
        threads: Threads,
    ) -> Toren {
        Toren {
            pages: Pages::default(),
            code,
            new_code,
            files,
            pipes: PipeTable::default(),
            alone: Alone::default(),
            output: Default::default(),
            input,
            console,
            terminal: Terminal::default(),
            threads,
            asked_for_input: false,
            deadline: u64::MAX,
            deadline_is_new: false,
            yields: false,
        }
    }

    /// Pages from `new_pages` become code, which cannot be written.
    fn make_code(&self, range: &Range<u64>) -> Result<(), HostError> {
        // SAFETY: the program's own pages, which the runtime has no references to. What the code
        // does is as much the program's own doing as what the rest of its code does.
        unsafe {
            libtoren::mem_make_code(range.start, range.end - range.start, self.new_code)
                .map(drop)
                .map_err(host_error)
        }
    }

    /// Write what is left of the output.
    pub fn finish(&mut self) {
        for output in &mut self.output {
            let _ = show(self.console, &output.finish());
        }
    }
}

fn show(console: Option<Handle>, text: &str) -> Result<(), Error> {
    match console {
        Some(console) => console_write(console, &for_console(text)).map(drop),
        None => debug_write(text).map(drop),
    }
}

impl Host for Toren {
    type Files = Disk<FileService>;
    type Pipes = PipeTable;
    type Processes = Alone;

    fn files(&mut self) -> &mut Disk<FileService> {
        &mut self.files
    }

    fn pipes(&mut self) -> &mut PipeTable {
        &mut self.pipes
    }

    fn processes(&mut self) -> &mut Alone {
        &mut self.alone
    }

    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
        // A lock of the program, which another thread can change at this moment, is read whole.
        if let Ok(word) = <&mut [u8; 4]>::try_from(&mut *buf)
            && addr.is_multiple_of(4)
        {
            // SAFETY: as below, and aligned.
            let value = unsafe { AtomicU32::from_ptr(addr as *mut u32) }.load(Ordering::SeqCst);
            *word = value.to_le_bytes();
            return Ok(());
        }
        // SAFETY: the library checked that the program can read this, in its own map of the memory,
        // which nobody changes without the lock that this thread has. A mistake ends this process
        // only. Other threads can write there meanwhile: then the program gets some mixture, as it
        // would from Linux.
        unsafe { core::ptr::copy(addr as *const u8, buf.as_mut_ptr(), buf.len()) };
        Ok(())
    }

    fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError> {
        if let Ok(word) = <[u8; 4]>::try_from(data)
            && addr.is_multiple_of(4)
        {
            // SAFETY: as below, and aligned.
            unsafe { AtomicU32::from_ptr(addr as *mut u32) }
                .store(u32::from_le_bytes(word), Ordering::SeqCst);
            return Ok(());
        }
        // SAFETY: as above, for writing. The runtime's own memory is not in the program's map.
        unsafe { core::ptr::copy(data.as_ptr(), addr as *mut u8, data.len()) };
        Ok(())
    }

    fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        let range = addr..addr + len;
        let (state, flags) = match prot {
            Protection::None => (State::Reserved, None),
            Protection::Read => (State::ReadOnly, Some(0)),
            Protection::ReadWrite => (State::Writable, Some(MAP_WRITE)),
            Protection::ReadExecute => (State::NewCode, Some(0)),
        };
        if let Some(flags) = flags {
            new_pages(range.clone(), flags)?;
        }
        if state == State::NewCode
            && let Err(e) = self.make_code(&range)
        {
            drop_pages(range);
            return Err(e);
        }
        self.pages.insert(range, state);
        Ok(())
    }

    fn map_code(&mut self, addr: u64, len: u64, at: u64, code: &[u8]) -> Result<(), HostError> {
        let range = addr..addr + len;
        let index = self.code.iter().position(|c| *c == range);
        let Some(index) = index else {
            // Not in the file that the process started from: what `execve` loads, or a program's
            // interpreter.
            self.map(addr, len, Protection::ReadWrite)?;
            let filled = self.write_memory(at, code);
            return filled.and_then(|()| self.protect(addr, len, Protection::ReadExecute));
        };
        // SAFETY: the kernel mapped the range from the file that the launcher made, and nothing
        // changes it. `at` and the code are inside, as the library checked.
        let mapped = unsafe { core::slice::from_raw_parts(at as *const u8, code.len()) };
        if mapped != code {
            return Err(HostError::Fault);
        }
        self.code.swap_remove(index);
        self.pages.insert(range, State::Code);
        Ok(())
    }

    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
        for (range, state) in self.pages.parts(addr..addr + len) {
            self.pages.remove(range.start);
            if state != State::Reserved {
                drop_pages(range);
            }
        }
        Ok(())
    }

    /// The code that the kernel mapped stays code, readable, whatever the program asks for.
    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        use libtoren::Access;
        let parts = self.pages.parts(addr..addr + len);
        let (new, access) = match prot {
            Protection::None => (State::Closed, Access::None),
            Protection::Read => (State::ReadOnly, Access::Read),
            Protection::ReadWrite => (State::Writable, Access::ReadWrite),
            Protection::ReadExecute => (State::NewCode, Access::Read),
        };
        if new == State::Writable && parts.iter().any(|(_, state)| *state == State::Code) {
            return Err(HostError::NotSupported);
        }
        for (range, state) in parts {
            match state {
                State::Code => continue,
                State::Reserved if new == State::Closed => continue,
                State::Reserved => {
                    let flags = if new == State::Writable { MAP_WRITE } else { 0 };
                    new_pages(range.clone(), flags)?;
                    if new == State::NewCode {
                        self.pages.insert(range.clone(), State::ReadOnly);
                        self.make_code(&range)?;
                    }
                }
                _ if new == State::NewCode => self.make_code(&range)?,
                // SAFETY: the program's own pages from `new_pages`. The runtime has no references
                // to them.
                _ => unsafe { libtoren::mem_protect(range.start, range.end - range.start, access) }
                    .map(drop)
                    .map_err(host_error)?,
            }
            self.pages.insert(range, new);
        }
        Ok(())
    }

    fn set_bases(&mut self, bases: Bases) -> Result<(), HostError> {
        // The runtime finds its own data with GS.
        if bases.gs != 0 {
            return Err(HostError::NotSupported);
        }
        // SAFETY: the runtime does not use FS.
        unsafe { libtoren::thread_set_base(0, bases.fs) }.map_err(host_error)
    }

    fn extended_state(&mut self) -> Result<ExtendedState, HostError> {
        let mut area = Area([0; AREA]);
        // SAFETY: `area` has the size and the alignment that the instruction wants.
        unsafe { core::arch::asm!("fxsave64 [{}]", in(reg) &raw mut area) };
        let [parts, ..] = &mut area.0[LEGACY..] else {
            return Err(HostError::Fault);
        };
        *parts = FEATURES as u8;
        Ok(ExtendedState {
            features: FEATURES,
            bytes: area.0.into(),
        })
    }

    fn set_extended_state(&mut self, bytes: &[u8]) -> Result<(), HostError> {
        let mut area = Area([0; AREA]);
        if !bytes.is_empty() {
            if bytes.len() != AREA {
                return Err(HostError::Fault);
            }
            area.0.copy_from_slice(bytes);
        }
        let word = |at: usize| {
            let bytes = area.0[at..].first_chunk().copied();
            bytes.map_or(0, u64::from_le_bytes)
        };
        let (parts, mxcsr) = (word(LEGACY), word(MXCSR) as u32);
        // Unknown parts, or the compact form.
        if parts & !FEATURES != 0 || word(LEGACY + 8) != 0 {
            return Err(HostError::Fault);
        }
        if parts & X87 == 0 {
            area.0[..MXCSR].fill(0);
            area.0[32..160].fill(0);
            area.0[..2].copy_from_slice(&0x37f_u16.to_le_bytes());
        }
        if parts & SSE == 0 {
            area.0[160..LEGACY].fill(0);
            area.0[MXCSR..MXCSR + 4].copy_from_slice(&0x1f80_u32.to_le_bytes());
        } else if mxcsr & !0xffff != 0 {
            // The processor refuses it.
            return Err(HostError::Fault);
        }
        // SAFETY: as for saving. The runtime and the library do not use these registers.
        unsafe { core::arch::asm!("fxrstor64 [{}]", in(reg) &raw const area) };
        Ok(())
    }

    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
        let output = match stream {
            Stream::Output => &mut self.output[0],
            Stream::Error => &mut self.output[1],
        };
        // At most three times as long as text for the console, whose limit is 4096 bytes in one piece.
        let data = data.get(..1024).unwrap_or(data);
        show(self.console, &output.write(data)).map_err(host_error)?;
        Ok(data.len())
    }

    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
        Ok(self.input.read(buf))
    }

    fn console_size(&mut self) -> Option<(u16, u16)> {
        let size = console_size(self.console?);
        Some(size.ok().flatten().unwrap_or((0, 0)))
    }

    fn terminal(&mut self) -> Terminal {
        self.terminal
    }

    fn set_terminal(&mut self, terminal: &Terminal) {
        self.terminal = *terminal;
        self.input.set_mode(Mode {
            raw: !terminal.lines(),
            silent: !terminal.echo(),
            no_interrupt: !terminal.signals(),
            enter_return: !terminal.enter_is_line_feed(),
        });
    }

    fn drop_console_input(&mut self) {
        self.input.drop_waiting();
    }

    fn now(&mut self, clock: Clock) -> u64 {
        match clock {
            Clock::Real => file_time_ns(),
            Clock::Monotonic => clock_get().unwrap_or(0),
        }
    }

    fn memory(&mut self) -> [u64; 2] {
        [MEMORY, MEMORY.saturating_sub(self.pages.used())]
    }

    fn is_ready(&mut self, source: Source) -> bool {
        match source {
            Source::ConsoleInput => {
                self.asked_for_input = true;
                self.input.is_ready()
            }
            Source::Child(_) => false,
            Source::Unlocked(file, lock) => {
                toren_linux::Files::find_lock(&mut self.files, file, lock).is_none()
            }
            source => self.pipes.is_ready(source),
        }
    }

    fn new_thread(&mut self, registers: &Registers, bases: Bases) -> Result<u32, HostError> {
        self.threads.start(registers, bases)
    }

    fn end_other_threads(&mut self) {
        self.threads.end_others();
    }

    fn interrupt_at(&mut self, deadline: u64) {
        self.deadline_is_new |= deadline != self.deadline;
        self.deadline = deadline;
    }

    fn yield_now(&mut self) {
        self.yields = true;
    }

    fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError> {
        for piece in buf.chunks_mut(256) {
            libtoren::random_fill(piece).map_err(host_error)?;
        }
        Ok(())
    }
}

/// `fxsave64` writes 512 bytes, and the 64 after them say which parts are there (the standard form
/// of `XSAVE`).
const LEGACY: usize = 512;
const AREA: usize = LEGACY + 64;
const MXCSR: usize = 24;
const X87: u64 = 1;
const SSE: u64 = 2;
const FEATURES: u64 = X87 | SSE;

#[repr(C, align(16))]
struct Area([u8; AREA]);

/// No other Linux program: this one is its group.
#[derive(Default)]
pub struct Alone {
    /// Signals that the program sent to its group. The library takes them at the end of the same call.
    sent: Vec<Info>,
}

impl Processes for Alone {
    fn parent(&mut self) -> u32 {
        0
    }

    fn group(&mut self, pid: u32) -> Result<u32, HostError> {
        if pid == super::PID {
            Ok(pid)
        } else {
            Err(HostError::NotFound)
        }
    }

    fn set_group(&mut self, _pid: u32, _group: u32) -> Result<(), HostError> {
        Err(HostError::NotFound)
    }

    fn send(&mut self, target: Target, info: Info) -> Result<(), HostError> {
        if target != Target::Group(super::PID) {
            return Err(HostError::NotFound);
        }
        // 0 is only a question.
        if info.signal != 0 {
            self.sent.push(info);
        }
        Ok(())
    }

    fn next_signal(&mut self) -> Option<Info> {
        self.sent.pop()
    }

    fn reap(&mut self, _which: Children) -> Result<Option<(u32, Status)>, HostError> {
        Err(HostError::NotFound)
    }

    fn borrow(&mut self) -> Result<u32, HostError> {
        Err(HostError::NotSupported)
    }

    fn give_back(&mut self, _ended: Option<Status>) {}

    fn prepare(&mut self) -> Result<(), HostError> {
        Err(HostError::NotSupported)
    }
}
