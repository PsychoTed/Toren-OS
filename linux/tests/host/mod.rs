// SPDX-License-Identifier: MIT OR Apache-2.0

//! A [`Host`] on ordinary Linux. The program runs in a traced process whose system calls never
//! reach the Linux kernel (`PTRACE_SYSEMU`): the library answers every one of them, as it will on
//! Toren. The process starts empty, so also loading, the first stack and all mappings are the
//! library's work.
//!
//! The host itself makes system calls inside the process, to map memory there. It has one page
//! with a `syscall` instruction for that, outside the program's address space.

mod card;
mod world;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Error};
use std::mem::take;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::ptr::null_mut;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;
pub use toren_linux::ram::Tree;
use toren_linux::shared::{FileAccess, Member};
use toren_linux::{
    AddressSpace, Bases, Cards, Clock, Config, Exception, ExtendedState, Fault, Host, HostError,
    LoadError, Mapping, Outcome, Process, Program, Protection, Range, Registers, SharedFile,
    Source, Spawn, Status, Stream, Terminal, Watching,
};
use world::{PID, Shared};

/// What the program may use. The end is lower than on Linux, to have a place for the helper page.
const SPACE: Range = 0x1_0000..0x7000_0000_0000;
/// Of `SIGSEGV`: something is mapped there, but not for that access.
const SEGV_ACCERR: i32 = 2;
const HELPER: u64 = 0x7100_0000_0000;
const BASE: u64 = 0x5555_5555_4000;
const USER_END: u64 = 0x7FFF_FFFF_F000;
const SYSCALL: [u8; 2] = [0x0F, 0x05];
const INT_80: [u8; 2] = [0xCD, 0x80];
/// `lock cmpxchg [rdi], esi`, which is behind it in the helper page.
const EXCHANGE: [u8; 4] = [0xF0, 0x0F, 0xB1, 0x37];
/// The tile registers in the processor's feature mask.
const AMX: u64 = 3 << 17;

/// How a program ended and what it wrote.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Finished {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// No instruction is longer (bytes).
const MAX_INSTRUCTION: u64 = 15;

/// Why the library has to be asked.
#[derive(Clone, Copy, Debug)]
enum Event {
    Syscall,
    Interrupt,
    Fault(Fault),
    /// `int 0x80`: a system call of 32-bit Linux.
    Call32,
}

#[derive(Clone, Copy, Debug)]
enum State {
    Runs,
    /// Stopped, and can continue.
    Ready,
    /// The library has to be asked, again if the thread had to wait.
    Asks(Event),
}

/// One thread of the program.
struct Thread {
    /// Its number on this Linux.
    id: i32,
    regs: Registers,
    state: State,
    /// A `SIGSTOP` is on its way.
    stopping: bool,
}

pub struct Tracee {
    child: Child,
    /// What this program shares with others.
    member: Member<Shared>,
    /// By the numbers that the library knows.
    threads: BTreeMap<u32, Thread>,
    /// The thread that is stopped and that everything is about, by its number on this Linux.
    current: i32,
    /// When to interrupt the program.
    interrupt_at: u64,
}

/// No program of these tests needs this long, also on a busy computer.
const LIMIT: Duration = Duration::from_secs(180);

/// Ends a process that takes too long, and says which one it was: a test that only waits tells
/// nobody why.
pub struct TimeLimit {
    ended: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl TimeLimit {
    /// The process must not be waited for before this is dropped or the limit is over, so that its
    /// number stays its own.
    pub fn new(process: u32, what: String) -> TimeLimit {
        let (ended, wait) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            if wait.recv_timeout(LIMIT) == Err(mpsc::RecvTimeoutError::Timeout) {
                eprintln!("{what} still runs after {LIMIT:?} and is ended");
                // SAFETY: takes plain numbers.
                unsafe { libc::kill(process as i32, libc::SIGKILL) };
            }
        });
        TimeLimit {
            ended: Some(ended),
            thread: Some(thread),
        }
    }
}

impl Drop for TimeLimit {
    fn drop(&mut self) {
        drop(self.ended.take());
        let _ = self.thread.take().map(JoinHandle::join);
    }
}

fn check(result: libc::c_long) -> io::Result<libc::c_long> {
    if result == -1 {
        Err(Error::last_os_error())
    } else {
        Ok(result)
    }
}

impl Tracee {
    /// A stopped process with nothing in its address space but the helper page.
    fn new(member: Member<Shared>) -> io::Result<Tracee> {
        let mut command = Command::new("/proc/self/exe");
        // SAFETY: the closure only makes two async-signal-safe system calls.
        unsafe {
            command.pre_exec(|| {
                check(libc::ptrace(
                    libc::PTRACE_TRACEME,
                    0,
                    null_mut::<u8>(),
                    null_mut::<u8>(),
                ))?;
                check(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL).into()).map(drop)
            });
        }
        let child = command.spawn()?;
        let t = Tracee {
            current: child.id() as i32,
            child,
            member,
            threads: BTreeMap::new(),
            interrupt_at: u64::MAX,
        };
        // Stopped by the exec, at the first instruction of a program that will never run.
        t.wait_stop()?;
        let options = libc::PTRACE_O_EXITKILL | libc::PTRACE_O_TRACESYSGOOD;
        t.trace(libc::PTRACE_SETOPTIONS, options as u64)?;
        let entry = t.registers()?.rip;
        t.trace_at(
            libc::PTRACE_POKETEXT,
            entry,
            u64::from(u16::from_le_bytes(SYSCALL)),
        )?;
        let anywhere = (libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED) as u64;
        let rwx = (libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) as u64;
        t.inject(
            entry,
            libc::SYS_mmap,
            [HELPER, 4096, rwx, anywhere, u64::MAX, 0],
        )?;
        let [a, b] = SYSCALL;
        let [c, d, e, f] = EXCHANGE;
        t.trace_at(
            libc::PTRACE_POKETEXT,
            HELPER,
            u64::from_le_bytes([a, b, c, d, e, f, 0, 0]),
        )?;
        t.call(libc::SYS_munmap, [0, HELPER, 0, 0, 0, 0])?;
        t.call(
            libc::SYS_munmap,
            [HELPER + 4096, USER_END - HELPER - 4096, 0, 0, 0, 0],
        )?;
        Ok(t)
    }

    fn shared(&self) -> &Shared {
        self.member.channel()
    }

    fn time(&self) -> u64 {
        self.shared().time()
    }

    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    fn trace(&self, request: libc::c_uint, data: u64) -> io::Result<()> {
        self.trace_at(request, 0, data)
    }

    fn trace_at(&self, request: libc::c_uint, addr: u64, data: u64) -> io::Result<()> {
        // SAFETY: the requests used here take plain numbers, or only read what `data` points to.
        check(unsafe { libc::ptrace(request, self.current, addr, data) }).map(drop)
    }

    fn registers(&self) -> io::Result<libc::user_regs_struct> {
        // SAFETY: all zeroes is a valid value, and the kernel fills in the whole structure.
        unsafe {
            let mut regs: libc::user_regs_struct = std::mem::zeroed();
            check(libc::ptrace(
                libc::PTRACE_GETREGS,
                self.current,
                0,
                &mut regs,
            ))?;
            Ok(regs)
        }
    }

    fn set_registers(&self, regs: &libc::user_regs_struct) -> io::Result<()> {
        // SAFETY: the kernel only reads the structure.
        check(unsafe { libc::ptrace(libc::PTRACE_SETREGS, self.current, 0, regs) }).map(drop)
    }

    /// Wait until the process stops; the signal that stopped it.
    fn wait_stop(&self) -> io::Result<i32> {
        self.wait_for(self.current)
    }

    fn wait_for(&self, thread: i32) -> io::Result<i32> {
        let (_, signal) = Self::wait_any(thread, 0)?;
        Ok(signal)
    }

    /// Wait for this thread, or for any with -1. Returns which one stopped (0 for none, with
    /// `WNOHANG`) and the signal.
    fn wait_any(thread: i32, flags: i32) -> io::Result<(i32, i32)> {
        let mut status = 0;
        // Also threads, but no children of other threads of this program.
        let flags = flags | libc::__WALL | libc::__WNOTHREAD;
        // SAFETY: `status` outlives the call.
        let found = check(unsafe { libc::waitpid(thread, &mut status, flags) }.into())? as i32;
        if found == 0 || libc::WIFSTOPPED(status) {
            Ok((found, libc::WSTOPSIG(status)))
        } else {
            Err(Error::other(format!(
                "the traced process ended: {status:#x}"
            )))
        }
    }

    /// Stop a thread that runs. It may stop for another reason first.
    fn stop(&self, thread: i32) {
        // SAFETY: takes plain numbers.
        let sent = unsafe { libc::syscall(libc::SYS_tgkill, self.pid(), thread, libc::SIGSTOP) };
        assert_eq!(sent, 0, "stop a thread");
    }

    /// Make a real system call in the process, at the helper page.
    fn call(&self, number: libc::c_long, args: [u64; 6]) -> io::Result<u64> {
        self.inject(HELPER, number, args)
    }

    fn inject(&self, at: u64, number: libc::c_long, args: [u64; 6]) -> io::Result<u64> {
        let saved = self.registers()?;
        let mut regs = saved;
        [regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8, regs.r9] = args;
        regs.rax = number as u64;
        regs.rip = at;
        // Also when the program was in 32-bit code.
        (regs.cs, regs.ss) = (0x33, 0x2b);
        // Not inside a system call: nothing to restart.
        regs.orig_rax = u64::MAX;
        self.set_registers(&regs)?;
        let mut stopped = false;
        // Leaving the emulated call can count as a step of its own.
        loop {
            self.trace(libc::PTRACE_SINGLESTEP, 0)?;
            let signal = self.wait_stop()?;
            // The program may have been stopped just when it made its system call.
            assert!(
                [libc::SIGTRAP, libc::SIGSTOP].contains(&signal),
                "signal {signal} in a system call of the test host"
            );
            stopped |= signal == libc::SIGSTOP;
            if self.registers()?.rip != at {
                break;
            }
        }
        let result = self.registers()?.rax as i64;
        self.set_registers(&saved)?;
        if stopped {
            // That was for the program, and whoever sent it counts on it.
            self.stop(self.current);
        }
        if result < 0 {
            Err(Error::from_raw_os_error(-result as i32))
        } else {
            Ok(result as u64)
        }
    }

    /// Copy between this process and the traced one.
    fn copy(&self, write: bool, addr: u64, data: *mut u8, len: usize) -> Result<(), HostError> {
        let local = libc::iovec {
            iov_base: data.cast(),
            iov_len: len,
        };
        let remote = libc::iovec {
            iov_base: addr as *mut _,
            iov_len: len,
        };
        let call = if write {
            libc::process_vm_writev
        } else {
            libc::process_vm_readv
        };
        // SAFETY: the callers pass a live buffer of `len` bytes; the remote side is checked by Linux.
        let n = unsafe { call(self.current, &local, 1, &remote, 1, 0) };
        if usize::try_from(n) == Ok(len) {
            Ok(())
        } else {
            Err(HostError::Fault)
        }
    }

    /// Copy all processor state that XSAVE knows, one way or the other. Returns its size.
    fn extended(&self, request: libc::c_uint, bytes: &mut [u8]) -> io::Result<usize> {
        const NT_X86_XSTATE: u64 = 0x202;
        let mut area = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        // SAFETY: the kernel uses the buffer only up to its length, and updates `area`.
        check(unsafe { libc::ptrace(request, self.current, NT_X86_XSTATE, &mut area) })?;
        Ok(area.iov_len)
    }

    /// What the exception that stopped the program was.
    fn fault(&self, signal: i32) -> io::Result<Fault> {
        // SAFETY: the kernel fills in the structure; `si_addr` is there for these signals.
        let (code, address) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            check(libc::ptrace(
                libc::PTRACE_GETSIGINFO,
                self.current,
                0,
                &mut info,
            ))?;
            (info.si_code, info.si_addr() as u64)
        };
        // Linux does not tell a tracer the number and the error code. These are a page fault, or
        // general protection when there is no address.
        let fetch = address.wrapping_sub(self.registers()?.rip) < MAX_INSTRUCTION;
        let trap = if code == libc::SI_KERNEL { 13 } else { 14 };
        if signal == libc::SIGILL {
            return Ok(Fault {
                signal: signal as u32,
                code,
                address,
                trap: 6,
                error: 0,
            });
        }
        Ok(Fault {
            signal: signal as u32,
            code,
            address,
            trap,
            error: if fetch { 0x14 } else { 4 } | u32::from(code == SEGV_ACCERR),
        })
    }

    /// Copy the memory of `parent`, which has these mappings, into this empty process.
    fn copy_memory(&mut self, parent: i32, memory: &AddressSpace) -> io::Result<()> {
        const PAGE: u64 = 4096;
        const CHUNK: u64 = 64 << 20;
        // Reaches also what the programs themselves may not read or write.
        let file = |pid| {
            File::options()
                .read(true)
                .write(true)
                .open(format!("/proc/{pid}/mem"))
        };
        let (from, to) = (file(parent)?, file(self.current)?);
        let touched = File::open(format!("/proc/{parent}/pagemap"))?;
        for mapping in memory.mappings().filter(|mapping| mapping.loaded) {
            let Mapping {
                range, prot, file, ..
            } = mapping;
            let len = range.end - range.start;
            match file {
                None => self.map(range.start, len, prot),
                Some(file) => self.map_file(range.start, len, prot, file),
            }
            .map_err(|e| Error::other(format!("{e:?}")))?;
            if file.is_some() {
                continue;
            }
            // Most of what programs reserve is untouched, and that can be more than this machine has.
            for start in range.clone().step_by(CHUNK as usize) {
                let pages = ((range.end - start).min(CHUNK) / PAGE) as usize;
                let mut state = vec![0; pages * 8];
                touched.read_exact_at(&mut state, start / PAGE * 8)?;
                for (state, at) in state.chunks(8).zip((start..).step_by(PAGE as usize)) {
                    // The page is in memory, or swapped out.
                    if state[7] & 0xC0 != 0 {
                        let mut page = [0; PAGE as usize];
                        from.read_exact_at(&mut page, at)?;
                        to.write_all_at(&page, at)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Map a part of a file of this system.
    fn map_part(
        &self,
        addr: u64,
        len: u64,
        prot: Protection,
        file: &File,
        offset: u64,
    ) -> Result<(), HostError> {
        // The path is behind the system call instruction in the helper page.
        let path = format!("/proc/{}/fd/{}\0", std::process::id(), file.as_raw_fd());
        let name = HELPER + 8;
        for (at, word) in (name..).step_by(8).zip(path.as_bytes().chunks(8)) {
            let mut bytes = [0; 8];
            bytes[..word.len()].copy_from_slice(word);
            self.trace_at(libc::PTRACE_POKETEXT, at, u64::from_le_bytes(bytes))
                .map_err(|_| HostError::Io)?;
        }
        let fd = self
            .call(libc::SYS_open, [name, libc::O_RDWR as u64, 0, 0, 0, 0])
            .map_err(|_| HostError::Io)?;
        let flags = (libc::MAP_SHARED | libc::MAP_FIXED_NOREPLACE) as u64;
        let result = self.change_memory(
            libc::SYS_mmap,
            [addr, len, linux_protection(prot), flags, fd, offset],
        );
        self.change_memory(libc::SYS_close, [fd, 0, 0, 0, 0, 0])?;
        result
    }

    fn change_memory(&self, number: libc::c_long, args: [u64; 6]) -> Result<(), HostError> {
        self.call(number, args)
            .map(drop)
            .map_err(|e| match e.raw_os_error() {
                Some(libc::ENOMEM) => HostError::NoMemory,
                _ => HostError::Io,
            })
    }
}

impl Drop for Tracee {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // The first thread ends last. This thread of the host has no other children.
        let mut status = 0;
        // SAFETY: `status` outlives the call.
        while unsafe { libc::waitpid(-1, &mut status, libc::__WALL | libc::__WNOTHREAD) } > 0 {}
    }
}

fn linux_protection(prot: Protection) -> u64 {
    let bits = match prot {
        Protection::None => libc::PROT_NONE,
        Protection::Read => libc::PROT_READ,
        Protection::ReadWrite => libc::PROT_READ | libc::PROT_WRITE,
        Protection::ReadExecute => libc::PROT_READ | libc::PROT_EXEC,
    };
    bits as u64
}

impl Host for Tracee {
    type Files = Member<Shared>;
    type Pipes = Member<Shared>;
    type Processes = Member<Shared>;

    fn files(&mut self) -> &mut Member<Shared> {
        &mut self.member
    }

    fn pipes(&mut self) -> &mut Member<Shared> {
        &mut self.member
    }

    fn processes(&mut self) -> &mut Member<Shared> {
        &mut self.member
    }

    fn watching(&mut self) -> &mut dyn Watching {
        &mut self.member
    }

    fn cards(&mut self) -> Option<&mut dyn Cards> {
        Some(&mut self.member)
    }

    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
        self.copy(false, addr, buf.as_mut_ptr(), buf.len())
    }

    fn exchange(&mut self, addr: u64, old: u32, new: u32) -> Result<u32, HostError> {
        let at = HELPER + SYSCALL.len() as u64;
        let there = self.inject(at, old.into(), [addr, new.into(), 0, 0, 0, 0]);
        there.map(|there| there as u32).map_err(|_| HostError::Io)
    }

    fn write_memory(&mut self, addr: u64, data: &[u8]) -> Result<(), HostError> {
        // Only read from: this is the sending side.
        self.copy(true, addr, data.as_ptr().cast_mut(), data.len())
    }

    fn map(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        let flags = (libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED_NOREPLACE) as u64;
        self.change_memory(
            libc::SYS_mmap,
            [addr, len, linux_protection(prot), flags, u64::MAX, 0],
        )
    }

    fn map_file(
        &mut self,
        addr: u64,
        len: u64,
        prot: Protection,
        file: SharedFile,
    ) -> Result<(), HostError> {
        let writable = prot == Protection::ReadWrite;
        let parts = self.shared().pages(file.node, file.offset, len, writable)?;
        let mut at = addr;
        for (pages, offset, len) in parts {
            if let Err(e) = self.map_part(at, len, prot, &pages, offset) {
                self.unmap(addr, at - addr)?;
                return Err(e);
            }
            at += len;
        }
        Ok(())
    }

    fn map_changing(
        &mut self,
        addr: u64,
        len: u64,
        file: toren_linux::Node,
        offset: u64,
    ) -> Result<(), HostError> {
        if !self.shared().may_change(file) {
            return Err(HostError::NotSupported);
        }
        let file = SharedFile {
            node: file,
            offset,
            writable: false,
        };
        self.map_file(addr, len, Protection::Read, file)
    }

    fn can_map_filled(&self) -> bool {
        true
    }

    fn map_filled(&mut self, addr: u64, data: &[u8], prot: Protection) -> Result<(), HostError> {
        // The other threads run. So the pages are made where no program is, and moved when they are done.
        const MAKING: u64 = HELPER + (1 << 20);
        let len = data.len() as u64;
        self.map(MAKING, len, Protection::ReadWrite)?;
        self.write_memory(MAKING, data)?;
        self.protect(MAKING, len, prot)?;
        let place = (libc::MREMAP_MAYMOVE | libc::MREMAP_FIXED) as u64;
        self.change_memory(libc::SYS_mremap, [MAKING, len, len, place, addr, 0])
    }

    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
        self.change_memory(libc::SYS_munmap, [addr, len, 0, 0, 0, 0])
    }

    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        self.change_memory(
            libc::SYS_mprotect,
            [addr, len, linux_protection(prot), 0, 0, 0],
        )
    }

    fn set_bases(&mut self, bases: Bases) -> Result<(), HostError> {
        let mut regs = self.registers().map_err(|_| HostError::Io)?;
        (regs.fs_base, regs.gs_base) = (bases.fs, bases.gs);
        self.set_registers(&regs).map_err(|_| HostError::Io)
    }

    fn set_data32(&mut self, base: u32) -> Result<(), HostError> {
        const SET_THREAD_AREA: libc::c_uint = 26;
        const ENTRY: u32 = 12;
        // `struct user_desc`: 32-bit data, up to 4 GiB.
        let wanted = [ENTRY, base, 0xF_FFFF, 1 | 1 << 4];
        self.trace_at(SET_THREAD_AREA, ENTRY.into(), wanted.as_ptr() as u64)
            .map_err(|_| HostError::Io)
    }

    fn confine(&mut self, files: Vec<FileAccess>) -> Result<(), HostError> {
        self.member.confine(files);
        Ok(())
    }

    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
        self.shared().write_console(stream, data);
        Ok(data.len())
    }

    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
        Ok(self.shared().read_console(buf))
    }

    fn extended_state(&mut self) -> Result<ExtendedState, HostError> {
        let mut bytes = vec![0; 16384];
        let size = self
            .extended(libc::PTRACE_GETREGSET, &mut bytes)
            .map_err(|_| HostError::Io)?;
        bytes.truncate(size);
        // Linux puts the enabled features there.
        let mut features = u64::from_le_bytes(*bytes[464..].first_chunk().unwrap());
        // AMX, the last and largest part, is only for programs that ask for it.
        if features & AMX != 0 {
            features &= !AMX;
            bytes.truncate(std::arch::x86_64::__cpuid_count(0xD, 17).ebx as usize);
        }
        Ok(ExtendedState { features, bytes })
    }

    fn set_extended_state(&mut self, bytes: &[u8]) -> Result<(), HostError> {
        let mut bytes = bytes.to_vec();
        if bytes.is_empty() {
            // No part has another value than after a reset, except two control words.
            bytes = vec![0; 512];
            bytes[..2].copy_from_slice(&0x37Fu16.to_le_bytes());
            bytes[24..28].copy_from_slice(&0x1F80u32.to_le_bytes());
        }
        let size = self
            .extended(libc::PTRACE_GETREGSET, &mut [0; 16384])
            .map_err(|_| HostError::Io)?;
        bytes.resize(size, 0);
        self.extended(libc::PTRACE_SETREGSET, &mut bytes)
            .map(drop)
            .map_err(|_| HostError::Fault)
    }

    fn console_size(&mut self) -> Option<(u16, u16)> {
        None
    }

    fn terminal(&mut self) -> Terminal {
        Terminal::default()
    }

    fn set_terminal(&mut self, _: &Terminal) {}

    fn drop_console_input(&mut self) {}

    fn memory(&mut self) -> [u64; 2] {
        [1 << 30, 1 << 29]
    }

    fn now(&mut self, clock: Clock) -> u64 {
        let time = match clock {
            Clock::Real => std::time::UNIX_EPOCH.elapsed().unwrap_or_default(),
            Clock::Monotonic => Duration::from_nanos(self.time()),
        };
        time.as_nanos() as u64
    }

    fn is_ready(&mut self, source: Source) -> bool {
        // The end of the input is also something to read.
        source == Source::ConsoleInput || self.member.is_ready(source)
    }

    fn new_thread(&mut self, registers: &Registers, bases: Bases) -> Result<u32, HostError> {
        let flags = libc::CLONE_VM
            | libc::CLONE_FS
            | libc::CLONE_FILES
            | libc::CLONE_SIGHAND
            | libc::CLONE_THREAD
            | libc::CLONE_SYSVSEM
            | libc::CLONE_PTRACE;
        let id = self
            .call(libc::SYS_clone, [flags as u64, 0, 0, 0, 0, 0])
            .map_err(|_| HostError::NoMemory)? as i32;
        // It starts with that, and has not done anything yet.
        let signal = self.wait_for(id).map_err(|_| HostError::Io)?;
        assert_eq!(signal, libc::SIGSTOP);
        let before = std::mem::replace(&mut self.current, id);
        let set = self.set_bases(bases);
        self.current = before;
        set?;
        let key = self.member.new_number();
        self.threads.insert(key, Thread::new(id, *registers));
        Ok(key)
    }

    fn end_other_threads(&mut self) {
        // They stay stopped until the process ends.
        for thread in self.threads.values() {
            if thread.id != self.current && matches!(thread.state, State::Runs) {
                self.stop(thread.id);
                self.wait_for(thread.id).expect("a stopped thread");
            }
        }
        self.threads.retain(|_, thread| thread.id == self.current);
    }

    fn interrupt_at(&mut self, deadline: u64) {
        self.interrupt_at = deadline;
    }

    fn yield_now(&mut self) {}

    fn random(&mut self, buf: &mut [u8]) -> Result<(), HostError> {
        io::Read::read_exact(
            &mut std::fs::File::open("/dev/urandom").map_err(|_| HostError::Io)?,
            buf,
        )
        .map_err(|_| HostError::Io)
    }
}

macro_rules! same_registers {
    ($($name:ident)*) => {
        fn from_linux(linux: &libc::user_regs_struct) -> Registers {
            // The rest of the library only knows the segments of 32-bit code.
            let segments = if linux.cs == 0x33 { 0 } else { linux.cs | linux.ss << 16 };
            Registers { $($name: linux.$name,)* rflags: linux.eflags, segments }
        }

        fn to_linux(regs: &Registers, linux: &mut libc::user_regs_struct) {
            $(linux.$name = regs.$name;)*
            linux.eflags = regs.rflags;
            (linux.cs, linux.ss) = match regs.segments {
                0 => (0x33, 0x2b),
                segments => (segments & 0xffff, segments >> 16),
            };
            // Not inside a system call: nothing for Linux to restart.
            linux.orig_rax = u64::MAX;
        }
    };
}
same_registers!(rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 rip);

/// Run a program through the library until it and all its children have ended. Unsupported system
/// calls are printed, which shows with a failed test what is missing. Returns also the files as the
/// programs left them. With `card` there is a graphics card.
pub fn run(
    program: Program,
    user: u32,
    input: &[u8],
    tree: Tree,
    card: bool,
) -> Result<(Finished, Tree), LoadError> {
    let shared = Shared::new(input, tree, user);
    if card {
        shared.add_card();
    }
    let mut host = Tracee::new(shared.process(0, PID)).expect("start a traced process");
    let config = Config {
        faults: true,
        space: SPACE,
        reserved: Vec::new(),
        base: BASE,
        bases: BASE..BASE + (1 << 30),
        stack_size: 1 << 20,
        pid: PID,
        user,
        cpus: 1,
        hwcap: std::arch::x86_64::__cpuid(1).edx,
        clock: world::fast_clock(),
        release: "5.15.0-toren",
        memory_cap: None,
    };
    let (process, start) = Process::load(&mut host, config, program)?;
    let regs = Registers {
        rip: start.entry,
        rsp: start.stack,
        rflags: 0x202,
        ..Registers::default()
    };
    shared.runs_as(host.pid());
    let status = host.execute(process, regs);
    // Children can have children.
    loop {
        let thread = shared.state().threads.pop();
        let Some(thread) = thread else { break };
        thread.join().expect("the thread of a child");
    }
    let (status, signal) = match status {
        Status::Exit(status) => (Some(status.into()), None),
        Status::Killed(signal) => (None, Some(signal as i32)),
    };
    let mut state = shared.state();
    // Everybody gave everything back.
    let tree = &state.group.files().tree;
    assert_eq!(tree.held(), 0);
    assert!(tree.opens.is_empty());
    let finished = Finished {
        status,
        signal,
        stdout: take(&mut state.output),
        stderr: take(&mut state.errors),
    };
    let tree = std::mem::replace(&mut state.group.files().tree, no_files());
    Ok((finished, tree))
}

impl Thread {
    fn new(id: i32, regs: Registers) -> Thread {
        Thread {
            id,
            regs,
            state: State::Ready,
            stopping: false,
        }
    }
}

impl Tracee {
    /// Run the loaded program until it ends.
    fn execute(mut self, mut process: Process, regs: Registers) -> Status {
        let mut first = Thread::new(self.current, regs);
        // Somebody can already have sent a signal.
        first.state = State::Asks(Event::Interrupt);
        self.threads.insert(process.thread(), first);
        let what = format!("program {} in the library", self.member.pid());
        let limit = TimeLimit::new(self.child.id(), what);
        let status = loop {
            self.shared().looks_for_signals();
            process.look(&mut self);
            self.look(&process);
            match self.advance(&mut process) {
                (_, Some(status)) => break status,
                (true, None) => {}
                (false, None) => self.wait_for_something(&process),
            }
        };
        drop(limit);
        for number in process.unsupported() {
            eprintln!(
                "program {}: system call {number} is not supported",
                self.member.pid()
            );
        }
        self.member.end(status);
        self.shared().ended();
        status
    }

    /// Ask the group about everything that the threads wait for.
    fn look(&mut self, process: &Process) {
        if !self.shared().sleeps() {
            self.member.woken();
        }
        let waits_for = |key: &u32| process.waits_for(*key).iter().copied();
        let sources = self.threads.keys().flat_map(waits_for);
        let sources = sources.filter(|s| !matches!(s, Source::ConsoleInput | Source::Time(_)));
        // Something in any case, so that this process asks to be woken.
        let sources = sources.chain([Source::Child(toren_linux::Children::Any, 4)]);
        self.member.look(&sources.collect::<Vec<_>>());
    }

    /// Do what can be done for all threads that are stopped. Returns whether there was something,
    /// and how the program ended.
    fn advance(&mut self, process: &mut Process) -> (bool, Option<Status>) {
        let mut progress = false;
        for key in self.threads.keys().copied().collect::<Vec<_>>() {
            // Another one can have ended it.
            let Some(thread) = self.threads.get(&key) else {
                continue;
            };
            let (id, mut regs, state) = (thread.id, thread.regs, thread.state);
            let event = match state {
                State::Runs => {
                    if process.must_stop(key) && !thread.stopping {
                        self.stop(id);
                        self.threads.get_mut(&key).unwrap().stopping = true;
                    }
                    continue;
                }
                State::Ready if process.must_stop(key) => Event::Interrupt,
                State::Ready => {
                    self.current = id;
                    self.go(&regs);
                    self.threads.get_mut(&key).unwrap().state = State::Runs;
                    continue;
                }
                State::Asks(_) if !process.can_continue(self, key) => continue,
                State::Asks(event) => event,
            };
            progress = true;
            self.current = id;
            let mut outcome = match event {
                Event::Syscall => process.syscall(self, key, &mut regs),
                Event::Interrupt => process.interrupt(self, key, &mut regs),
                Event::Fault(fault) => process.fault(self, key, &mut regs, fault),
                Event::Call32 => {
                    let exception = Exception {
                        number: 13,
                        error: 0x80 << 3 | 2,
                        address: 0,
                    };
                    process.exception(self, key, &mut regs, exception)
                }
            };
            let state = loop {
                outcome = match outcome {
                    Outcome::Continue => break State::Ready,
                    Outcome::Wait => break State::Asks(event),
                    Outcome::Stop => break State::Asks(Event::Interrupt),
                    // It stays stopped until the process ends.
                    Outcome::EndThread => break State::Ready,
                    Outcome::Exit(status) => return (true, Some(Status::Exit(status))),
                    Outcome::Killed(signal) => return (true, Some(Status::Killed(signal))),
                    Outcome::Fork => {
                        let child = self.fork(process, regs);
                        process.forked(self, &mut regs, Ok(child))
                    }
                    Outcome::Spawn => {
                        self.spawn(process.take_spawn().expect("a program to start"));
                        process.resume(self, &mut regs)
                    }
                };
            };
            if outcome == Outcome::EndThread {
                self.threads.remove(&key);
            } else {
                let thread = self.threads.get_mut(&key).expect("the current thread");
                (thread.regs, thread.state) = (regs, state);
            }
        }
        (progress, None)
    }

    /// Let the current thread run.
    fn go(&mut self, regs: &Registers) {
        self.member.flush();
        let mut linux = self.registers().expect("registers");
        to_linux(regs, &mut linux);
        self.set_registers(&linux).expect("registers");
        self.trace(libc::PTRACE_SYSEMU, 0)
            .expect("continue the program");
    }

    /// Wait until a thread stops, or until one that waits may be able to continue.
    fn wait_for_something(&mut self, process: &Process) {
        if self.member.has_news() {
            // Maybe after the library said that none can.
            return;
        }
        let is_running = |thread: &&Thread| matches!(thread.state, State::Runs);
        let running = self.threads.values().filter(is_running).count();
        let deadline = self
            .threads
            .keys()
            .map(|key| process.wakes_at(*key))
            .fold(self.interrupt_at, u64::min);
        if running == 0 {
            return self.shared().wait(deadline);
        }
        let alone = running == self.threads.len() && deadline == u64::MAX;
        let flags = if alone { 0 } else { libc::WNOHANG };
        for turn in 0.. {
            let (id, signal) = Self::wait_any(-1, flags).expect("a stopped program");
            if id != 0 {
                return self.stopped(id, signal);
            }
            if self.time() >= deadline || !self.shared().sleeps() {
                return;
            }
            if turn < 50 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
    }

    fn stopped(&mut self, id: i32, signal: i32) {
        self.current = id;
        let linux = self.registers().expect("registers");
        let mut regs = from_linux(&linux);
        let state = if signal == libc::SIGTRAP | 0x80 {
            regs.rax = linux.orig_rax;
            // Linux tells of `int 0x80` in the same way. On Toren it is an exception.
            let mut instruction = [0; 2];
            let at = regs.rip - 2;
            let found = self.read_memory(at, &mut instruction);
            if found.is_ok() && instruction == INT_80 {
                regs.rip = at;
                State::Asks(Event::Call32)
            } else {
                State::Asks(Event::Syscall)
            }
        } else if signal == libc::SIGSTOP {
            State::Asks(Event::Interrupt)
        } else {
            let fault = self.fault(signal).expect("information about the exception");
            if signal == libc::SIGTRAP && fault.code != libc::SI_KERNEL {
                // Left over from a step of this host.
                State::Ready
            } else {
                State::Asks(Event::Fault(fault))
            }
        };
        let found = self.threads.values_mut().find(|thread| thread.id == id);
        let thread = found.expect("a thread that ran");
        (thread.regs, thread.state) = (regs, state);
        thread.stopping &= signal != libc::SIGSTOP;
    }

    /// Start a new program on a thread of its own. Returns when its process is there.
    fn spawn(&mut self, spawn: Spawn) {
        let place = self.member.move_out(spawn.holds());
        let place = place.expect("one more process in the group");
        let pid = self.member.pid();
        let member = self.shared().process(place, pid);
        let (ready, started) = mpsc::channel();
        let run = move || {
            let mut host = Tracee::new(member).expect("start a traced process");
            host.shared().runs_as(host.pid());
            ready.send(()).unwrap();
            let (process, regs, outcome) = spawn.start(&mut host);
            match outcome {
                Outcome::Killed(signal) => {
                    host.member.end(Status::Killed(signal));
                    host.shared().ended();
                }
                _ => drop(host.execute(process, regs)),
            }
        };
        let thread = std::thread::spawn(run);
        self.shared().state().threads.push(thread);
        started.recv().expect("a new process");
    }

    /// Start a copy of the program on a thread of its own: only the thread that started a traced
    /// process can control it. Returns when the copy is made.
    fn fork(&mut self, process: &Process, mut regs: Registers) -> u32 {
        let (new, folder) = (process.new_namespaces(), process.shares_folder());
        let forked = self.member.fork(process.holds(), new, folder);
        let (child, place) = forked.expect("one more process in the group");
        let member = self.shared().process(place, child);
        let parent = self.current;
        let process = process.clone();
        let state = self.extended_state().expect("floating point registers");
        let registers = self.registers().expect("registers");
        let bases = Bases {
            fs: registers.fs_base,
            gs: registers.gs_base,
        };
        let (ready, copied) = mpsc::channel();
        let run = move || {
            let mut host = Tracee::new(member).expect("start a traced process");
            host.copy_memory(parent, process.memory())
                .expect("copy the memory");
            host.set_extended_state(&state.bytes)
                .expect("floating point registers");
            host.set_bases(bases).expect("registers");
            let process = process.child(&mut host, child, &mut regs);
            host.shared().runs_as(host.pid());
            ready.send(()).unwrap();
            host.execute(process, regs);
        };
        let thread = std::thread::spawn(run);
        self.shared().state().threads.push(thread);
        copied.recv().expect("a copy of the program");
        child
    }
}

/// No files but an empty root.
pub fn no_files() -> Tree {
    Tree::new(|| {
        std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_nanos() as u64
    })
}
