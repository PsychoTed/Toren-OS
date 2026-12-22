// SPDX-License-Identifier: MIT OR Apache-2.0

//! A [`Host`] on ordinary Linux. The program runs in a traced process whose system calls never
//! reach the Linux kernel (`PTRACE_SYSEMU`): the library answers every one of them, as it will on
//! Toren. The process starts empty, so also loading, the first stack and all mappings are the
//! library's work.
//!
//! The host itself makes system calls inside the process, to map memory there. It has one page
//! with a `syscall` instruction for that, outside the program's address space.

mod pipes;
mod tree;

use pipes::PipeTable;
use std::io::{self, Error};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use toren_linux::{
    Clock, Config, ExtendedState, Fault, Host, HostError, LoadError, Outcome, Process, Program,
    Protection, Range, Registers, Source, Stream,
};
pub use tree::Tree;

/// What the program may use. The end is lower than on Linux, to have a place for the helper page.
const SPACE: Range = 0x1_0000..0x7000_0000_0000;
const HELPER: u64 = 0x7100_0000_0000;
const BASE: u64 = 0x5555_5555_4000;
const USER_END: u64 = 0x7FFF_FFFF_F000;
const SYSCALL: [u8; 2] = [0x0F, 0x05];
/// The tile registers in the processor's feature mask.
const AMX: u64 = 3 << 17;
pub const PID: u32 = 42;

/// How a program ended and what it wrote.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Finished {
    pub status: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub struct Tracee {
    child: Child,
    started: Instant,
    input: io::Cursor<Vec<u8>>,
    finished: Finished,
    tree: Tree,
    pipes: PipeTable,
    /// When to interrupt the program (`started` is 0).
    interrupt_at: u64,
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
    fn new(input: &[u8], tree: Tree) -> io::Result<Tracee> {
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
        let input = io::Cursor::new(input.to_vec());
        let t = Tracee {
            child,
            started: Instant::now(),
            input,
            finished: Finished::default(),
            tree,
            pipes: PipeTable::default(),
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
        t.trace_at(
            libc::PTRACE_POKETEXT,
            HELPER,
            u64::from(u16::from_le_bytes(SYSCALL)),
        )?;
        t.call(libc::SYS_munmap, [0, HELPER, 0, 0, 0, 0])?;
        t.call(
            libc::SYS_munmap,
            [HELPER + 4096, USER_END - HELPER - 4096, 0, 0, 0, 0],
        )?;
        Ok(t)
    }

    fn time(&self) -> u64 {
        self.started.elapsed().as_nanos() as u64
    }

    fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    fn trace(&self, request: libc::c_uint, data: u64) -> io::Result<()> {
        self.trace_at(request, 0, data)
    }

    fn trace_at(&self, request: libc::c_uint, addr: u64, data: u64) -> io::Result<()> {
        // SAFETY: the requests used here take plain numbers, not pointers into this process.
        check(unsafe { libc::ptrace(request, self.pid(), addr, data) }).map(drop)
    }

    fn registers(&self) -> io::Result<libc::user_regs_struct> {
        // SAFETY: all zeroes is a valid value, and the kernel fills in the whole structure.
        unsafe {
            let mut regs: libc::user_regs_struct = std::mem::zeroed();
            check(libc::ptrace(libc::PTRACE_GETREGS, self.pid(), 0, &mut regs))?;
            Ok(regs)
        }
    }

    fn set_registers(&self, regs: &libc::user_regs_struct) -> io::Result<()> {
        // SAFETY: the kernel only reads the structure.
        check(unsafe { libc::ptrace(libc::PTRACE_SETREGS, self.pid(), 0, regs) }).map(drop)
    }

    /// Wait until the process stops; the signal that stopped it.
    fn wait_stop(&self) -> io::Result<i32> {
        self.wait_stop_until(u64::MAX)
    }

    /// The same, but at `deadline` it is stopped with `SIGSTOP`.
    fn wait_stop_until(&self, deadline: u64) -> io::Result<i32> {
        let mut status = 0;
        let mut flags = if deadline == u64::MAX {
            0
        } else {
            libc::WNOHANG
        };
        // SAFETY: `status` outlives the call.
        while check(unsafe { libc::waitpid(self.pid(), &mut status, flags) }.into())? == 0 {
            if self.time() >= deadline {
                // SAFETY: takes plain numbers.
                check(unsafe { libc::kill(self.pid(), libc::SIGSTOP) }.into())?;
                flags = 0;
            } else {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        if libc::WIFSTOPPED(status) {
            Ok(libc::WSTOPSIG(status))
        } else {
            Err(Error::other(format!(
                "the traced process ended: {status:#x}"
            )))
        }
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
        // Not inside a system call: nothing to restart.
        regs.orig_rax = u64::MAX;
        self.set_registers(&regs)?;
        // Leaving the emulated call can count as a step of its own.
        loop {
            self.trace(libc::PTRACE_SINGLESTEP, 0)?;
            let signal = self.wait_stop()?;
            // The program may have been stopped just when it made its system call.
            assert!(
                [libc::SIGTRAP, libc::SIGSTOP].contains(&signal),
                "signal {signal} in a system call of the test host"
            );
            if self.registers()?.rip != at {
                break;
            }
        }
        let result = self.registers()?.rax as i64;
        self.set_registers(&saved)?;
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
        let n = unsafe { call(self.pid(), &local, 1, &remote, 1, 0) };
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
        check(unsafe { libc::ptrace(request, self.pid(), NT_X86_XSTATE, &mut area) })?;
        Ok(area.iov_len)
    }

    /// What the exception that stopped the program was.
    fn fault(&self, signal: i32) -> io::Result<Fault> {
        // SAFETY: the kernel fills in the structure; `si_addr` is there for these signals.
        let (code, address) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            check(libc::ptrace(
                libc::PTRACE_GETSIGINFO,
                self.pid(),
                0,
                &mut info,
            ))?;
            (info.si_code, info.si_addr() as u64)
        };
        // Linux does not tell a tracer the number and the error code. These are a page fault, or
        // general protection when there is no address.
        let trap = if code == libc::SI_KERNEL { 13 } else { 14 };
        Ok(Fault {
            signal: signal as u32,
            code,
            address,
            trap,
            error: 4,
        })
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
        let _ = self.child.wait();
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
    type Files = Tree;
    type Pipes = PipeTable;

    fn pipes(&mut self) -> &mut PipeTable {
        &mut self.pipes
    }

    fn files(&mut self) -> &mut Tree {
        &mut self.tree
    }

    fn read_memory(&mut self, addr: u64, buf: &mut [u8]) -> Result<(), HostError> {
        self.copy(false, addr, buf.as_mut_ptr(), buf.len())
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

    fn unmap(&mut self, addr: u64, len: u64) -> Result<(), HostError> {
        self.change_memory(libc::SYS_munmap, [addr, len, 0, 0, 0, 0])
    }

    fn protect(&mut self, addr: u64, len: u64, prot: Protection) -> Result<(), HostError> {
        self.change_memory(
            libc::SYS_mprotect,
            [addr, len, linux_protection(prot), 0, 0, 0],
        )
    }

    fn set_fs_base(&mut self, value: u64) -> Result<(), HostError> {
        let mut regs = self.registers().map_err(|_| HostError::Io)?;
        regs.fs_base = value;
        self.set_registers(&regs).map_err(|_| HostError::Io)
    }

    fn write_console(&mut self, stream: Stream, data: &[u8]) -> Result<usize, HostError> {
        match stream {
            Stream::Output => self.finished.stdout.extend_from_slice(data),
            Stream::Error => self.finished.stderr.extend_from_slice(data),
        }
        Ok(data.len())
    }

    fn read_console(&mut self, buf: &mut [u8]) -> Result<usize, HostError> {
        io::Read::read(&mut self.input, buf).map_err(|_| HostError::Io)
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

    fn now(&mut self, clock: Clock) -> u64 {
        let time = match clock {
            Clock::Real => std::time::UNIX_EPOCH.elapsed().unwrap_or_default(),
            Clock::Monotonic => Duration::from_nanos(self.time()),
        };
        time.as_nanos() as u64
    }

    fn wait(&mut self, sources: &[Source], deadline: u64) -> bool {
        let ready = sources.iter().any(|source| match source {
            // The end of the input is also something to read.
            Source::ConsoleInput => true,
            source => self.pipes.is_ready(*source),
        });
        if !ready {
            assert_ne!(deadline, u64::MAX, "the program would wait forever");
            std::thread::sleep(Duration::from_nanos(deadline.saturating_sub(self.time())));
        }
        ready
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
            Registers { $($name: linux.$name,)* rflags: linux.eflags }
        }

        fn to_linux(regs: &Registers, linux: &mut libc::user_regs_struct) {
            $(linux.$name = regs.$name;)*
            linux.eflags = regs.rflags;
            // Not inside a system call: nothing for Linux to restart.
            linux.orig_rax = u64::MAX;
        }
    };
}
same_registers!(rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 rip);

/// Run a program through the library until it ends. Unsupported system calls are printed, which
/// shows with a failed test what is missing. Returns also the files as the program left them.
pub fn run(
    program: Program,
    user: u32,
    input: &[u8],
    tree: Tree,
) -> Result<(Finished, Tree), LoadError> {
    let mut host = Tracee::new(input, tree).expect("start a traced process");
    let config = Config {
        space: SPACE,
        reserved: Vec::new(),
        base: BASE,
        stack_size: 1 << 20,
        pid: PID,
        user,
        cpus: 1,
        hwcap: std::arch::x86_64::__cpuid(1).edx,
        release: "5.15.0-toren",
    };
    let (mut process, start) = Process::load(&mut host, config, program)?;

    let mut regs = host.registers().expect("registers");
    regs = libc::user_regs_struct {
        rip: start.entry,
        rsp: start.stack,
        orig_rax: u64::MAX,
        cs: regs.cs,
        ss: regs.ss,
        eflags: 0x202,
        // SAFETY: all zeroes is a valid value.
        ..unsafe { std::mem::zeroed() }
    };
    host.set_registers(&regs).expect("start registers");
    loop {
        host.trace(libc::PTRACE_SYSEMU, 0)
            .expect("continue the program");
        let signal = host
            .wait_stop_until(host.interrupt_at)
            .expect("a stopped program");
        let mut linux = host.registers().expect("registers");
        let is_call = signal == libc::SIGTRAP | 0x80;
        let mut regs = from_linux(&linux);
        let outcome = if is_call {
            regs.rax = linux.orig_rax;
            process.syscall(&mut host, &mut regs)
        } else if signal == libc::SIGSTOP {
            process.interrupt(&mut host, &mut regs)
        } else {
            let fault = host.fault(signal).expect("information about the exception");
            process.fault(&mut host, &mut regs, fault)
        };
        match outcome {
            Outcome::Continue => {
                // The call may have changed the others (FS base).
                linux = host.registers().expect("registers");
                to_linux(&regs, &mut linux);
                host.set_registers(&linux).expect("registers");
            }
            Outcome::Exit(status) => {
                host.finished.status = Some(status.into());
                break;
            }
            Outcome::Killed(signal) => {
                host.finished.signal = Some(signal as i32);
                break;
            }
        }
    }
    for number in process.unsupported() {
        eprintln!("{}: system call {number} is not supported", program.name);
    }
    let finished = std::mem::take(&mut host.finished);
    Ok((finished, std::mem::take(&mut host.tree)))
}
