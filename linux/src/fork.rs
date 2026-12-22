// SPDX-License-Identifier: MIT OR Apache-2.0

//! More than one program: `fork`, `execve`, `wait4`, process groups and signals to others.

use crate::calls::{Reply, int, short_name};
use crate::memory::AddressSpace;
use crate::process::ARGUMENT_SHARE;
use crate::signal_calls::Alarm;
use crate::signals::{Detail, Info};
use crate::{
    Children, ElfError, Errno, Files, Host, HostError, Image, Kind, Outcome, Process, Processes,
    Program, Registers, Source, Status, Target,
};
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The longest single argument (Linux: 32 pages).
const MAX_STRING: u64 = 131_072;
/// Room for the auxiliary vector and the names in the first stack.
const STACK_EXTRA: u64 = 16_384;
/// Scripts whose interpreter is a script again.
const MAX_INTERPRETERS: u32 = 5;
/// The part of a script that is searched for the interpreter's name.
const INTERPRETER_LINE: usize = 256;
const MAX_FILE: u64 = 1 << 30;
const RUSAGE: usize = 144;
/// Interrupts on, as every program starts.
const START_FLAGS: u64 = 0x202;

/// The parts of `clone` that are needed after the copy was made.
#[derive(Clone, Copy, Debug, Default)]
pub struct Fork {
    /// The child's stack pointer, 0 for the same as the parent's.
    stack: u64,
    /// Where the parent gets the child's number, 0 for nowhere.
    parent_tid: u64,
    /// The same in the child's memory.
    child_tid: u64,
}

impl Process {
    /// Check the arguments, and hold for the child what it will share.
    pub(crate) fn fork(
        &mut self,
        host: &mut impl Host,
        number: u32,
        r: &Registers,
    ) -> Result<(), Errno> {
        self.fork = Fork::default();
        if number == raw::__NR_clone {
            let flags = int(r.rdi);
            // The child gets a copy of the memory also when it asks to share it until it calls
            // `execve`, as `vfork` and `posix_spawn` do. Threads are not supported.
            let spawn = raw::CLONE_VM | raw::CLONE_VFORK;
            let shares = flags & spawn;
            let tids =
                raw::CLONE_PARENT_SETTID | raw::CLONE_CHILD_SETTID | raw::CLONE_CHILD_CLEARTID;
            if shares == raw::CLONE_VM || flags & !(spawn | tids | raw::CSIGNAL) != 0 {
                return Err(Errno::ENOSYS);
            }
            // A child that tells its parent by another signal, or by none.
            if flags & raw::CSIGNAL != raw::SIGCHLD {
                return Err(Errno::ENOSYS);
            }
            let when = |flag: u32, value: u64| if flags & flag != 0 { value } else { 0 };
            self.fork = Fork {
                stack: r.rsi,
                parent_tid: when(raw::CLONE_PARENT_SETTID, r.rdx),
                child_tid: when(raw::CLONE_CHILD_SETTID, r.r10),
            };
        }
        self.files.hold(host);
        host.files().hold(self.folder.node());
        Ok(())
    }

    /// The new program after [`Outcome::Fork`], to be called in the copy (`host` is the copy's) with
    /// the registers that this program had. `pid` is its number.
    pub fn child(&self, host: &mut impl Host, pid: u32, registers: &mut Registers) -> Process {
        let mut child = self.clone();
        child.config.pid = pid;
        child.signals = self.signals.clone().child();
        child.alarm = Alarm::OFF;
        let Fork {
            stack, child_tid, ..
        } = self.fork;
        if stack != 0 {
            registers.rsp = stack;
        }
        registers.rax = 0;
        if child_tid != 0 {
            // As on Linux, a bad address is the program's problem.
            let _ = child.memory.write(host, child_tid, &pid.to_le_bytes());
        }
        child
    }

    /// The program itself after [`Outcome::Fork`]: the child's number, or why there is none.
    pub fn forked(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        child: Result<u32, HostError>,
    ) -> Outcome {
        let result = match child {
            Ok(pid) => {
                if self.fork.parent_tid != 0 {
                    let _ = self
                        .memory
                        .write(host, self.fork.parent_tid, &pid.to_le_bytes());
                }
                Ok(pid.into())
            }
            Err(e) => {
                self.files.clone().close_all(host);
                host.files().release(self.folder.node());
                Err(if e == HostError::NoMemory {
                    Errno::ENOMEM
                } else {
                    Errno::EAGAIN
                })
            }
        };
        let outcome = self.finish(host, registers, raw::__NR_fork, result);
        self.settle(host, outcome)
    }

    /// An array of strings that ends with a null pointer. `left` is the space for all of them.
    fn strings(
        &self,
        host: &mut impl Host,
        mut addr: u64,
        left: &mut u64,
    ) -> Result<Vec<Vec<u8>>, Errno> {
        let mut strings = Vec::new();
        while addr != 0 {
            let text = u64::from_le_bytes(self.get(host, addr)?);
            if text == 0 {
                break;
            }
            let text = self.memory.read_text(host, text, MAX_STRING)?;
            // The bytes, the zero and the pointer.
            let size = (text.len() as u64).saturating_add(9);
            if text.len() as u64 == MAX_STRING || size > *left {
                return Err(Errno::E2BIG);
            }
            *left = left.saturating_sub(size);
            strings.push(text);
            addr = addr.saturating_add(8);
        }
        Ok(strings)
    }

    /// Read a file that is to be run. Also returns its absolute path.
    fn program_file(
        &self,
        host: &mut impl Host,
        at: u64,
        path: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), Errno> {
        // Some programs start themselves again this way.
        let path = if path == b"/proc/self/exe" {
            &self.name
        } else {
            path
        };
        let found = self.find(host, at, path, true)?;
        let (node, metadata) = found.existing()?;
        if metadata.kind != Kind::File {
            return Err(Errno::EACCES);
        }
        self.allowed(&metadata, raw::X_OK)?;
        if metadata.size > MAX_FILE {
            return Err(Errno::ENOMEM);
        }
        let mut file = alloc::vec![0; metadata.size as usize];
        let mut done = 0usize;
        while let Some(rest) = file.get_mut(done..).filter(|rest| !rest.is_empty()) {
            match host.files().read_file(node, done as u64, rest)? {
                0 => break,
                n => done = done.saturating_add(n),
            }
        }
        file.truncate(done);
        Ok((file, found.path()))
    }

    /// `execve` and `execveat`: another program in this one's place. After an error the program
    /// goes on; when the old one is gone and the new one cannot start, it ends.
    pub(crate) fn exec(
        &mut self,
        host: &mut impl Host,
        number: u32,
        registers: &mut Registers,
    ) -> Result<Outcome, Errno> {
        let Registers {
            rdi,
            rsi,
            rdx,
            r10,
            r8,
            ..
        } = *registers;
        let (at, path, args, env) = match number {
            raw::__NR_execve => (raw::AT_FDCWD as u64, rdi, rsi, rdx),
            // Descriptors of programs (`AT_EMPTY_PATH`) are not supported.
            _ if int(r8) != 0 => return Err(Errno::ENOSYS),
            _ => (rdi, rsi, rdx, r10),
        };
        let path = self.path(host, path)?;
        let mut left = (self.config.stack_size / ARGUMENT_SHARE).saturating_sub(STACK_EXTRA);
        let mut args = self.strings(host, args, &mut left)?;
        let env = self.strings(host, env, &mut left)?;

        let (mut file, mut name) = self.program_file(host, at, &path)?;
        let mut interpreters = 0u32;
        let mut script = path.clone();
        while let Some(line) = file.strip_prefix(b"#!") {
            interpreters = interpreters.saturating_add(1);
            if interpreters > MAX_INTERPRETERS {
                return Err(Errno::ELOOP);
            }
            let (interpreter, argument) = interpreter(line).ok_or(Errno::ENOEXEC)?;
            let mut all = alloc::vec![interpreter.clone()];
            all.extend(argument);
            all.push(script);
            all.extend(args.into_iter().skip(1));
            args = all;
            (file, name) = self.program_file(host, raw::AT_FDCWD as u64, &interpreter)?;
            script = interpreter;
        }
        let image = Image::parse(&file).map_err(|e| match e {
            // It is a program, so a shell must not take it for a script.
            ElfError::NeedsInterpreter => Errno::ELIBBAD,
            _ => Errno::ENOEXEC,
        })?;

        // No way back from here.
        self.name = name;
        self.comm = short_name(&path);
        let args: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
        let env: Vec<&[u8]> = env.iter().map(Vec::as_slice).collect();
        let program = Program {
            file: &file,
            name: &path,
            args: &args,
            env: &env,
            folder: b"",
        };
        Ok(match self.replace(host, &image, program) {
            Ok(new) => {
                *registers = new;
                Outcome::Continue
            }
            Err(_) => Outcome::Killed(raw::SIGSEGV),
        })
    }

    fn replace(
        &mut self,
        host: &mut impl Host,
        image: &Image,
        program: Program,
    ) -> Result<Registers, crate::LoadError> {
        let empty = AddressSpace::new(self.config.space.clone(), &self.config.reserved);
        let old = core::mem::replace(&mut self.memory, empty);
        for (range, _) in old.mappings() {
            host.unmap(range.start, range.end.saturating_sub(range.start))?;
        }
        self.files.close_marked(host);
        self.signals.forget_handlers();
        host.set_fs_base(0)?;
        self.fs_base = 0;
        host.set_extended_state(&[])?;
        let (memory, start) = Process::load_memory(host, &self.config, image, program)?;
        self.memory = memory;
        Ok(Registers {
            rip: start.entry,
            rsp: start.stack,
            rflags: START_FLAGS,
            ..Registers::default()
        })
    }

    pub(crate) fn wait4(
        &mut self,
        host: &mut impl Host,
        pid: u64,
        status: u64,
        options: u64,
        usage: u64,
    ) -> Reply {
        let options = int(options);
        // Children never stop, so there is nothing to tell about that.
        if options & !(raw::WNOHANG | raw::WUNTRACED | raw::WCONTINUED | raw::__WALL) != 0 {
            return Err(Errno::EINVAL);
        }
        let which = match int(pid) as i32 {
            -1 => Children::Any,
            0 => Children::Group(self.getpgid(host, 0)? as u32),
            pid if pid > 0 => Children::Process(pid as u32),
            group => Children::Group(group.unsigned_abs()),
        };
        let (pid, how) = loop {
            let ended = host.processes().reap(which).map_err(|_| Errno::ECHILD)?;
            if let Some(ended) = ended {
                break ended;
            }
            if options & raw::WNOHANG != 0 {
                return Ok(0);
            }
            self.wait(host, &[Source::Child(which)], u64::MAX)?;
        };
        let code = match how {
            Status::Exit(code) => u32::from(code) << 8,
            Status::Killed(signal) => signal,
        };
        self.put_optional(host, status, &code.to_le_bytes())?;
        // Not measured.
        self.put_optional(host, usage, &[0; RUSAGE])?;
        Ok(pid.into())
    }

    /// Send a signal to somebody else, or to a group with this program in it.
    fn send_to(&mut self, host: &mut impl Host, target: Target, signal: u32, code: i32) -> Reply {
        let sender = Detail::Sender {
            pid: self.config.pid,
            user: self.config.user,
        };
        let info = |signal| Info {
            signal,
            code,
            detail: sender,
        };
        let mut send = |signal| {
            host.processes()
                .send(target, info(signal))
                .map_err(|_| Errno::ESRCH)
        };
        // First whether somebody is there, then whether the number is good.
        send(0)?;
        match signal {
            0 => {}
            1..=64 => send(signal)?,
            _ => return Err(Errno::EINVAL),
        }
        Ok(0)
    }

    pub(crate) fn kill(&mut self, host: &mut impl Host, target: u64, signal: u64) -> Reply {
        let code = raw::SI_USER as i32;
        let target = match int(target) as i32 {
            pid if pid > 0 => return self.kill_one(host, pid as u32, int(signal), code),
            0 => Target::Group(self.getpgid(host, 0)? as u32),
            -1 => Target::Others,
            group => Target::Group(group.unsigned_abs()),
        };
        self.send_to(host, target, int(signal), code)
    }

    pub(crate) fn tkill(&mut self, host: &mut impl Host, target: u64, signal: u64) -> Reply {
        let target = u32::try_from(int(target) as i32)
            .ok()
            .filter(|pid| *pid != 0)
            .ok_or(Errno::EINVAL)?;
        self.kill_one(host, target, int(signal), raw::SI_TKILL)
    }

    fn kill_one(&mut self, host: &mut impl Host, pid: u32, signal: u32, code: i32) -> Reply {
        if pid != self.config.pid {
            return self.send_to(host, Target::Process(pid), signal, code);
        }
        if signal != 0 {
            self.send(signal, code)?;
        }
        Ok(0)
    }

    pub(crate) fn getpgid(&mut self, host: &mut impl Host, pid: u64) -> Reply {
        let group = host
            .processes()
            .group(self.or_self(pid))
            .map_err(|_| Errno::ESRCH)?;
        Ok(group.into())
    }

    /// 0 names the program itself.
    fn or_self(&self, pid: u64) -> u32 {
        match int(pid) {
            0 => self.config.pid,
            pid => pid,
        }
    }

    pub(crate) fn setpgid(&mut self, host: &mut impl Host, pid: u64, group: u64) -> Reply {
        let pid = self.or_self(pid);
        let group = match int(group) {
            0 => pid,
            group if i32::try_from(group).is_err() => return Err(Errno::EINVAL),
            group => group,
        };
        match host.processes().set_group(pid, group) {
            Ok(()) => Ok(0),
            Err(HostError::NotFound) => Err(Errno::ESRCH),
            Err(_) => Err(Errno::EPERM),
        }
    }

    /// Sessions are only about terminals, which are not shared yet: a new group is all of it.
    pub(crate) fn setsid(&mut self, host: &mut impl Host) -> Reply {
        let pid = self.config.pid;
        if self.getpgid(host, 0)? == u64::from(pid) {
            return Err(Errno::EPERM);
        }
        host.processes()
            .set_group(pid, pid)
            .map_err(|_| Errno::EPERM)?;
        Ok(pid.into())
    }

    /// The program's memory, for a host that has to copy it.
    pub fn memory(&self) -> &AddressSpace {
        &self.memory
    }
}

/// The interpreter and its one argument from a script's first line (without `#!`).
fn interpreter(line: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let line = line.get(..INTERPRETER_LINE.min(line.len()))?;
    let end = line.iter().position(|b| *b == b'\n').unwrap_or(line.len());
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let line = line.get(..end)?.trim_ascii();
    let name_end = line.iter().position(blank).unwrap_or(line.len());
    let (name, rest) = line.split_at_checked(name_end)?;
    let argument = rest.trim_ascii();
    let argument = (!argument.is_empty()).then(|| argument.into());
    (!name.is_empty() && !name.contains(&0)).then(|| (name.into(), argument))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_names_the_interpreter() {
        let parse = |line: &str| {
            let (name, argument) = interpreter(line.as_bytes())?;
            let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
            Some((text(name), argument.map(text)))
        };
        let some =
            |name: &str, argument: Option<&str>| Some((name.into(), argument.map(String::from)));
        assert_eq!(parse("/bin/sh\necho"), some("/bin/sh", None));
        assert_eq!(
            parse(" \t/bin/sh  -e -u \nx"),
            some("/bin/sh", Some("-e -u"))
        );
        assert_eq!(parse("/bin/sh"), some("/bin/sh", None));
        for bad in ["", "\n/bin/sh", "  \n", "/bin\0/sh\n"] {
            assert_eq!(parse(bad), None);
        }
    }
}
