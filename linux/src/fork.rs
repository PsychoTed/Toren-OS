// SPDX-License-Identifier: MIT OR Apache-2.0

//! More than one program: `fork`, `execve`, `wait4`, process groups and signals to others.

use crate::bubblewrap;
use crate::calls::{Reply, int, short_name};
use crate::files::Hold;
use crate::memory::{AddressSpace, Mapping, PAGE};
use crate::namespaces::{ChildNumbers, Namespaces, wanted};
use crate::paths::{Found, Location, allowed, resolve};
use crate::process::{ARGUMENT_SHARE, Contents, Loadable, Texts, joined};
use crate::signals::{Detail, Info};
use crate::starters::{self, Starter};
use crate::{
    Bases, Children, Clock, Errno, ExtendedState, Files, Host, HostError, Image, Kind, LoadError,
    NetSocket, News, Node, Outcome, Process, Processes, Registers, Source, Status, Target,
};
use alloc::boxed::Box;
use alloc::vec::Vec;
use linux_raw_sys::general as raw;

/// The longest single argument (Linux: 32 pages).
const MAX_STRING: u64 = 131_072;
/// Room for the auxiliary vector and the names in the first stack.
const STACK_EXTRA: u64 = 16_384;
/// Programs that wait for each other's borrowed memory. No real program needs more than one.
const MAX_BORROWED: u32 = 16;
/// Scripts whose interpreter is a script again.
const MAX_INTERPRETERS: u32 = 5;
/// The part of a script that is searched for the interpreter's name.
const INTERPRETER_LINE: usize = 256;
pub(crate) const RUSAGE: usize = 144;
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
    /// Where a zero goes when the child ends.
    clear: u64,
    /// The namespaces that the child gets.
    new: Namespaces,
    /// The child has the same root and current folder and `umask`, also when one of the two changes them (`CLONE_FS`).
    shares_folder: bool,
    /// Its FS base, if it does not have the parent's.
    fs: Option<u64>,
}

/// A program that lent its memory to its child, as it was at that moment.
#[derive(Clone, Debug)]
pub struct Parent {
    process: Process,
    registers: Registers,
    extended: ExtendedState,
    child: u32,
    /// How many wait, with this one.
    depth: u32,
}

/// A program to run, with everything that can fail before the old one is gone already done.
#[derive(Clone, Debug)]
pub struct Exec {
    program: Loadable,
    loader: Option<Loadable>,
    path: Vec<u8>,
    args: Vec<Vec<u8>>,
    env: Vec<Vec<u8>>,
    locks_at_start: bool,
}

/// A program for a new process, see [`Outcome::Spawn`].
#[derive(Debug)]
pub struct Spawn {
    process: Process,
    exec: Box<Exec>,
}

impl Exec {
    fn files(&self) -> impl Iterator<Item = Node> {
        let loader = self.loader.as_ref();
        core::iter::once(self.program.file).chain(loader.map(|loader| loader.file))
    }

    fn release(&self, host: &mut impl Host) {
        self.files().for_each(|file| host.files().release(file));
    }
}

impl Spawn {
    /// What it holds of the host's.
    pub fn holds(&self) -> Vec<Hold> {
        let mut holds = self.process.holds();
        holds.extend(self.exec.files().map(Hold::Node));
        holds
    }

    /// Its sockets for the network, each as often as it holds them.
    pub fn sockets(&self) -> Vec<NetSocket> {
        self.process.sockets()
    }

    /// Those that the program will still have. The others are closed before it starts.
    pub fn kept_sockets(&self) -> Vec<NetSocket> {
        self.process.files.kept_inet_sockets().collect()
    }

    /// There is no process for it. What it holds goes back.
    pub fn give_up(mut self, host: &mut impl Host) {
        self.process.files.close_all(host);
        host.files().release(self.process.folder.node());
        self.exec.release(host);
    }

    /// Load it. `host` is the new process's, with an empty address space. Go on with the outcome as
    /// after a system call.
    pub fn start(self, host: &mut impl Host) -> (Process, Registers, Outcome) {
        let Spawn { mut process, exec } = self;
        let mut registers = Registers::default();
        host.interrupt_at(process.alarm.deadline);
        let outcome = process.run(host, &mut registers, &exec);
        let outcome = process.settle(host, &mut registers, outcome);
        (process, registers, outcome)
    }
}

/// A file that `user` may run, and its size.
fn runnable(found: &Found, user: u32) -> Result<(Node, u64), Errno> {
    let (node, metadata) = found.existing()?;
    if metadata.kind != Kind::File {
        return Err(Errno::EACCES);
    }
    allowed(&metadata, user, raw::X_OK)?;
    Ok((node, metadata.size))
}

/// A part of a file, or less if it ends before that.
fn read_part(
    host: &mut impl Host,
    file: Node,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>, HostError> {
    let mut part = alloc::vec![0; len];
    let mut done = 0usize;
    while let Some(rest) = part.get_mut(done..).filter(|rest| !rest.is_empty()) {
        let at = offset.saturating_add(done as u64);
        match host.files().read_file(file, at, rest)? {
            0 => break,
            n => done = done.saturating_add(n),
        }
    }
    part.truncate(done);
    Ok(part)
}

/// Read what a program file says about itself.
fn check(
    host: &mut impl Host,
    (file, size): (Node, u64),
    invalid: Errno,
) -> Result<Loadable, Errno> {
    let mut error = None;
    let image = Image::read(size, |range| {
        let part = read_part(host, file, range.start as u64, range.len());
        let part = part.map_err(|e| error = Some(e)).ok()?;
        (part.len() == range.len()).then_some(part)
    });
    match (image, error) {
        (_, Some(e)) => Err(e.into()),
        (Err(_), None) => Err(invalid),
        (Ok(image), None) => Ok(Loadable { file, image }),
    }
}

/// The program that has to start `image`, if it names one.
pub(crate) fn loader(
    host: &mut impl Host,
    root: Node,
    folder: &Location,
    image: &Image,
    user: u32,
) -> Result<Option<Loadable>, Errno> {
    let Some(path) = &image.interpreter else {
        return Ok(None);
    };
    let found = resolve(host, root, folder, path, true, user)?;
    let file = runnable(&found, user)?;
    check(host, file, Errno::ELIBBAD).map(Some)
}

impl Process {
    /// Check the arguments, and hold for the child what it will share. A child that shares the memory
    /// until it calls `execve` starts at once, the host makes others ([`Outcome::Fork`]).
    pub(crate) fn fork(
        &mut self,
        host: &mut impl Host,
        number: u32,
        r: &mut Registers,
    ) -> Result<Outcome, Errno> {
        self.fork = Fork::default();
        let mut borrows = number == raw::__NR_vfork;
        if number == raw::__NR_clone {
            let flags = int(r.rdi);
            if flags & (raw::CLONE_THREAD | raw::CLONE_NEWPID) != 0
                && self.child_numbers != ChildNumbers::Same
            {
                return Err(Errno::EINVAL);
            }
            if flags & raw::CLONE_THREAD != 0 {
                let result = self.new_thread(host, r);
                return Ok(self.finish(host, r, number, result));
            }
            // What `posix_spawn` uses. Only threads share the memory for longer.
            let spawn = raw::CLONE_VM | raw::CLONE_VFORK;
            let shares = flags & spawn;
            borrows = shares == spawn;
            let new = wanted(flags)?;
            if new.users && flags & raw::CLONE_FS != 0 {
                return Err(Errno::EINVAL);
            }
            { self.rights }.enter(new)?;
            if flags & raw::CLONE_SETTLS != 0 && r.r8 >= self.config.space.end {
                return Err(Errno::EPERM);
            }
            // The network is the process's, which such a child does not have for itself.
            if new.network && borrows {
                return Err(Errno::EINVAL);
            }
            let tids =
                raw::CLONE_PARENT_SETTID | raw::CLONE_CHILD_SETTID | raw::CLONE_CHILD_CLEARTID;
            // As the C library starts a function in a child. More than that only threads can share.
            let with_borrowed = if borrows { raw::CLONE_SETTLS } else { 0 };
            let known = spawn | tids | with_borrowed | raw::CLONE_FS | raw::CSIGNAL;
            if shares == raw::CLONE_VM || flags & !(known | Namespaces::FLAGS) != 0 {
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
                clear: when(raw::CLONE_CHILD_CLEARTID, r.r10),
                new,
                shares_folder: flags & raw::CLONE_FS != 0,
                fs: (flags & raw::CLONE_SETTLS != 0).then_some(r.r8),
            };
        }
        match self.child_numbers {
            ChildNumbers::Same => {}
            ChildNumbers::New => self.fork.new.numbers = true,
            ChildNumbers::Gone => return Err(Errno::ENOMEM),
        }
        if borrows {
            return self.borrow(host, r);
        }
        // Also the child, which is a copy.
        self.shares_folder |= self.fork.shares_folder;
        self.files.hold(host);
        host.files().hold(self.folder.node());
        self.memory.each_file(|node| host.files().hold(node));
        Ok(Outcome::Fork)
    }

    /// Go on as a new child, in the same memory. The program itself waits in `parent`.
    fn borrow(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
    ) -> Result<Outcome, Errno> {
        let depth = self.parent.as_ref().map_or(0, |parent| parent.depth);
        if depth >= MAX_BORROWED {
            return Err(Errno::EAGAIN);
        }
        let extended = host.extended_state()?;
        let pid = host
            .processes()
            .borrow(self.fork.new.numbers)
            .map_err(cannot_fork)?;
        self.files.hold(host);
        host.files().hold(self.folder.node());
        self.tell_parent(host, pid);
        let before = *registers;
        let mut child = self.child(host, pid, registers);
        if let Some(fs) = self.fork.fs {
            child.thread.bases.fs = fs;
            host.set_bases(child.thread.bases)?;
        }
        // For the host the same thread goes on.
        child.thread.key = self.thread.key;
        // The memory is the child's now, and comes back with all changes.
        let process = core::mem::replace(self, child);
        let parent = Parent {
            process,
            registers: before,
            extended,
            child: pid,
            depth: depth.saturating_add(1),
        };
        self.parent = Some(Box::new(parent));
        host.interrupt_at(self.alarm.deadline);
        Ok(Outcome::Continue)
    }

    /// The child that borrowed the memory does not need it any more.
    pub(crate) fn go_back(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        ended: Option<Status>,
    ) -> Outcome {
        let Some(mut parent) = self.parent.take() else {
            return Outcome::Continue;
        };
        self.share_folder(host, &mut parent.process);
        host.processes().give_back(ended);
        let Parent {
            process,
            registers: before,
            extended,
            child,
            ..
        } = *parent;
        let last = core::mem::replace(self, process);
        if ended.is_some() {
            host.files().release(last.folder.node());
        }
        self.memory = last.memory;
        self.unsupported.extend(last.unsupported);
        *registers = before;
        host.interrupt_at(self.alarm.deadline);
        let restored = host
            .set_extended_state(&extended.bytes)
            .and_then(|()| host.set_bases(self.thread.bases))
            .and_then(|()| {
                self.thread
                    .data32
                    .map_or(Ok(()), |base| host.set_data32(base))
            });
        let outcome = match restored {
            Ok(()) => self.finish(host, registers, raw::__NR_vfork, Ok(child.into())),
            Err(_) => Outcome::Killed(raw::SIGSEGV),
        };
        self.settle(host, registers, outcome)
    }

    /// What this child, which still has its folder, did for its `parent` too.
    fn share_folder(&self, host: &mut impl Host, parent: &mut Process) {
        if parent.fork.shares_folder {
            (parent.root, parent.umask) = (self.root, self.umask);
            host.files().hold(self.folder.node());
            host.files().release(parent.folder.node());
            parent.folder = self.folder.clone();
        }
    }

    /// This program, and those that wait until it gives them their memory back.
    pub(crate) fn with_lenders(&self) -> impl Iterator<Item = &Process> {
        core::iter::successors(Some(self), |process| {
            process.parent.as_ref().map(|parent| &parent.process)
        })
    }

    /// Whether all that run in this process have the same root folder.
    pub(crate) fn all_share_folder(&self) -> bool {
        self.with_lenders()
            .skip(1)
            .all(|lender| lender.fork.shares_folder)
    }

    /// The program to start after [`Outcome::Spawn`].
    pub fn take_spawn(&mut self) -> Option<Spawn> {
        let exec = self.next.take()?;
        let parent = self.parent.take();
        let mut process = self.clone();
        process.thread.key = process.config.pid;
        self.parent = parent;
        process.memory = AddressSpace::new(self.config.space.clone(), &self.config.reserved);
        Some(Spawn { process, exec })
    }

    /// Continue the program itself after [`Outcome::Spawn`].
    pub fn resume(&mut self, host: &mut impl Host, registers: &mut Registers) -> Outcome {
        self.go_back(host, registers, None)
    }

    fn tell_parent(&mut self, host: &mut impl Host, pid: u32) {
        if self.child_numbers == ChildNumbers::New {
            self.child_numbers = ChildNumbers::Gone;
        }
        if self.fork.parent_tid != 0 {
            // As on Linux, a bad address is the program's problem.
            let _ = self
                .memory
                .write(host, self.fork.parent_tid, &pid.to_le_bytes());
        }
    }

    /// What it holds of the host's, and also its child after [`Outcome::Fork`]: the library has asked the
    /// host to hold all of this once more.
    pub fn holds(&self) -> Vec<Hold> {
        let mut holds: Vec<Hold> = self.files.holds().collect();
        holds.push(Hold::Node(self.folder.node()));
        self.memory.each_file(|node| holds.push(Hold::Node(node)));
        holds
    }

    /// Its sockets for the network, and also its child's after [`Outcome::Fork`], each as often as it holds
    /// them. They are not in [`Process::holds`]: they belong to the process and not to the shared state.
    pub fn sockets(&self) -> Vec<NetSocket> {
        self.files.inet_sockets().collect()
    }

    /// The new program after [`Outcome::Fork`], to be called in the copy (`host` is the copy's) with
    /// the registers that this program had. `pid` is its number.
    pub fn child(&self, host: &mut impl Host, pid: u32, registers: &mut Registers) -> Process {
        let mut child = self.clone();
        child.config.pid = pid;
        child.signals = self.signals.clone().child();
        child.alone(pid);
        child.parent = None;
        child.is_copy = true;
        child.child_numbers = ChildNumbers::Same;
        child.started = host.now(Clock::Monotonic);
        child.introduce(host);
        // What the program's other threads wait with.
        child.files.end_other_waits(host, pid);
        let Fork {
            stack,
            child_tid,
            clear,
            new,
            ..
        } = self.fork;
        // Checked before the copy was made.
        let _ = child.rights.enter(new);
        if new.numbers {
            child.first = pid;
            child.signals.first = true;
        }
        child.thread.clear = clear;
        if let Some(base) = child.thread.data32
            && host.set_data32(base).is_err()
        {
            child.thread.data32 = None;
        }
        if stack != 0 {
            registers.rsp = stack;
        }
        registers.rax = 0;
        if child_tid != 0 {
            let _ = child
                .memory
                .write(host, child_tid, &child.shown(pid).to_le_bytes());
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
                self.files.release_inet(host);
                self.tell_parent(host, pid);
                Ok(pid.into())
            }
            Err(e) => {
                self.files.clone().close_all(host);
                host.files().release(self.folder.node());
                self.memory.each_file(|node| host.files().release(node));
                Err(cannot_fork(e))
            }
        };
        let outcome = self.finish(host, registers, raw::__NR_fork, result);
        self.settle(host, registers, outcome)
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

    /// A file that is to be run, its size and its absolute path.
    fn program_file(
        &self,
        host: &mut impl Host,
        at: u64,
        path: &[u8],
    ) -> Result<((Node, u64), Vec<u8>), Errno> {
        // Some programs start themselves again this way.
        let path = if path == b"/proc/self/exe" {
            &self.name
        } else {
            path
        };
        let found = self.find(host, at, path, true)?;
        Ok((runnable(&found, self.config.user)?, found.path()))
    }

    /// The program that `starter` starts and its arguments. `None` if there is none: the starter itself says it then.
    fn started_by(
        &self,
        host: &mut impl Host,
        starter: Starter,
        args: &[Vec<u8>],
    ) -> Option<Vec<Vec<u8>>> {
        let mut program = match starter {
            Starter::Program(program) => return Some(program),
            Starter::Browser => {
                let here = raw::AT_FDCWD as u64;
                let settings = self.find(host, here, starters::SETTINGS, true).ok()?;
                let file = settings.existing().ok()?.0;
                let text = read_part(host, file, 0, starters::MAX_SETTINGS).ok()?;
                let mut browsers = starters::browsers(&text).into_iter();
                let there = browsers.find(|path| self.program_file(host, here, path).is_ok())?;
                alloc::vec![there]
            }
        };
        program.extend(args.iter().skip(1).cloned());
        Some(program)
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
        let mut path = self.path(host, path)?;
        let mut left = (self.config.stack_size / ARGUMENT_SHARE).saturating_sub(STACK_EXTRA);
        let mut args = self.strings(host, args, &mut left)?;
        let mut env = self.strings(host, env, &mut left)?;
        if let Some(starter) = starters::starter(&path, &args) {
            // The same file that `args` begins with from now on.
            if let Some(program) = self.started_by(host, starter, &args) {
                args = program;
                path = args.first().cloned().ok_or(Errno::EINVAL)?;
            }
        }
        let mut ends_with_parent = false;
        let helper = (path == bubblewrap::PATH).then_some(&args);
        let helper = helper.and_then(|args| bubblewrap::helper(args, env.clone()));
        let locks_at_start = helper.is_some();
        if let Some(helper) = helper {
            (args, env, ends_with_parent) = (helper.args, helper.env, helper.ends_with_parent);
            path = args.first().cloned().ok_or(Errno::EINVAL)?;
        }

        let (mut file, mut name) = self.program_file(host, at, &path)?;
        let mut interpreters = 0u32;
        let mut script = path.clone();
        loop {
            let start = read_part(host, file.0, 0, INTERPRETER_LINE)?;
            let Some(line) = start.strip_prefix(b"#!") else {
                break;
            };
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
        let program = check(host, file, Errno::ENOEXEC)?;
        let loader = loader(
            host,
            self.root,
            &self.folder,
            &program.image,
            self.config.user,
        )?;

        let exec = Exec {
            program,
            loader,
            path,
            args,
            env,
            locks_at_start,
        };
        if self.parent.is_some() {
            host.processes().prepare()?;
        }

        // No way back from here. The files are needed until the program is in memory.
        if ends_with_parent {
            host.processes().end_with_parent(raw::SIGKILL);
        }
        exec.files().for_each(|file| host.files().hold(file));
        self.name = name;
        self.args = joined(&exec.args);
        self.is_copy = false;
        self.no_filters = starters::has_no_filters(&exec.args);
        self.thread.name = short_name(&exec.path);
        if self.parent.is_some() {
            // The memory belongs to another program that goes on with it.
            self.next = Some(Box::new(exec));
            return Ok(Outcome::Spawn);
        }
        self.end_other_threads(host);
        let empty = AddressSpace::new(self.config.space.clone(), &self.config.reserved);
        let old = core::mem::replace(&mut self.memory, empty);
        for Mapping { range, .. } in old.mappings().filter(|mapping| mapping.loaded) {
            host.unmap(range.start, range.end.saturating_sub(range.start))?;
        }
        old.each_file(|node| host.files().release(node));
        Ok(self.run(host, registers, &exec))
    }

    /// Start a new program in this process, whose address space is empty.
    fn run(&mut self, host: &mut impl Host, registers: &mut Registers, exec: &Exec) -> Outcome {
        let replaced = self.replace(host, exec);
        exec.release(host);
        match replaced {
            Ok(new) => {
                self.introduce(host);
                *registers = new;
                Outcome::Continue
            }
            Err(_) => Outcome::Killed(raw::SIGSEGV),
        }
    }

    fn replace(&mut self, host: &mut impl Host, exec: &Exec) -> Result<Registers, LoadError> {
        self.files.close_marked(host);
        self.signals.forget_handlers();
        self.rights.after_exec();
        self.thread.bases = Bases::default();
        self.thread.data32 = None;
        host.set_bases(self.thread.bases)?;
        // They were addresses in the old memory.
        self.thread.clear = 0;
        self.thread.robust = 0;
        host.set_extended_state(&[])?;
        let mut random = [0; 8];
        host.random(&mut random)?;
        let bases = &self.config.bases;
        let page = bases.end.saturating_sub(bases.start) / PAGE;
        let page = u64::from_le_bytes(random).checked_rem(page).unwrap_or(0);
        self.config.base = bases.start.saturating_add(page.saturating_mul(PAGE));
        let args: Vec<&[u8]> = exec.args.iter().map(Vec::as_slice).collect();
        let env: Vec<&[u8]> = exec.env.iter().map(Vec::as_slice).collect();
        let texts = Texts {
            name: &exec.path,
            args: &args,
            env: &env,
        };
        let loader = exec.loader.as_ref();
        let file = Contents::File(exec.program.file);
        let (memory, start) = Process::load_memory(
            host,
            &self.config,
            &exec.program.image,
            loader,
            file,
            texts,
            exec.locks_at_start,
        )?;
        self.locks_at_start = exec.locks_at_start;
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
        if options & !(raw::WNOHANG | raw::WUNTRACED | raw::WCONTINUED | raw::__WALL) != 0 {
            return Err(Errno::EINVAL);
        }
        let which = match int(pid) as i32 {
            -1 => Children::Any,
            0 => Children::Group(self.own_group(host)?),
            pid if pid > 0 => Children::Process(self.meant(pid as u32)),
            group => Children::Group(self.meant(group.unsigned_abs())),
        };
        let Some((pid, news)) = self.child_news(host, which, options | raw::WEXITED)? else {
            return Ok(0);
        };
        let code = match news {
            News::Ended(Status::Exit(code)) => u32::from(code) << 8,
            News::Ended(Status::Killed(signal)) => signal,
            News::Stopped(signal) => signal << 8 | 0x7f,
            News::Continued => 0xffff,
        };
        self.put_optional(host, status, &code.to_le_bytes())?;
        // Not measured.
        self.put_optional(host, usage, &[0; RUSAGE])?;
        Ok(pid.into())
    }

    /// Wait until one of these children has news of the kind that `options` has (`WEXITED`, `WSTOPPED`,
    /// `WCONTINUED`). `None` if none has and `options` has `WNOHANG`.
    fn child_news(
        &mut self,
        host: &mut impl Host,
        which: Children,
        options: u32,
    ) -> Result<Option<(u32, News)>, Errno> {
        let events = options & (raw::WEXITED | raw::WSTOPPED | raw::WCONTINUED | raw::WNOWAIT);
        loop {
            let news = host.processes().reap(which, events);
            let news = news.map_err(|_| Errno::ECHILD)?;
            if news.is_some() || options & raw::WNOHANG != 0 {
                return Ok(news);
            }
            self.wait(host, &[Source::Child(which, events)], u64::MAX)?;
        }
    }

    pub(crate) fn waitid(
        &mut self,
        host: &mut impl Host,
        [kind, id]: [u64; 2],
        info: u64,
        options: u64,
        usage: u64,
    ) -> Reply {
        let options = int(options);
        let events = raw::WEXITED | raw::WSTOPPED | raw::WCONTINUED;
        let known = events | raw::WNOHANG | raw::WNOWAIT | raw::__WALL;
        if options & !known != 0 || options & events == 0 {
            return Err(Errno::EINVAL);
        }
        let which = match (int(kind), int(id)) {
            (raw::P_ALL, _) => Children::Any,
            (raw::P_PID, pid) if pid as i32 > 0 => Children::Process(self.meant(pid)),
            (raw::P_PGID, 0) => Children::Group(self.own_group(host)?),
            (raw::P_PGID, group) if group as i32 > 0 => Children::Group(self.meant(group)),
            _ => return Err(Errno::EINVAL),
        };
        let answer = match self.child_news(host, which, options)? {
            None => [0; 7],
            Some((pid, news)) => {
                let (code, status) = match news {
                    News::Ended(Status::Exit(code)) => (raw::CLD_EXITED, code.into()),
                    News::Ended(Status::Killed(signal)) => (raw::CLD_KILLED, signal),
                    News::Stopped(signal) => (raw::CLD_STOPPED, signal),
                    News::Continued => (raw::CLD_CONTINUED, raw::SIGCONT),
                };
                self.put_optional(host, usage, &[0; RUSAGE])?;
                [raw::SIGCHLD, 0, code, 0, pid, self.config.user, status]
            }
        };
        self.put_optional(host, info, answer.map(u32::to_le_bytes).as_flattened())?;
        Ok(0)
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
            pid if pid > 0 => {
                return self.kill_one(host, self.meant(pid as u32), int(signal), code);
            }
            0 => Target::Group(self.own_group(host)?),
            -1 => Target::Others,
            group => Target::Group(self.meant(group.unsigned_abs())),
        };
        self.send_to(host, target, int(signal), code)
    }

    pub(crate) fn tkill(&mut self, host: &mut impl Host, target: u64, signal: u64) -> Reply {
        let target = u32::try_from(int(target) as i32)
            .ok()
            .filter(|pid| *pid != 0)
            .ok_or(Errno::EINVAL)?;
        self.send_one(host, 0, self.meant(target), signal)
    }

    /// To a thread of this program or of another one, `program`, which is 0 if that is not known.
    fn send_one(&mut self, host: &mut impl Host, program: u32, target: u32, signal: u64) -> Reply {
        let (signal, code) = (int(signal), raw::SI_TKILL);
        if !self.has_thread(target) {
            let target = Target::Thread {
                program,
                thread: target,
            };
            return self.send_to(host, target, signal, code);
        }
        if signal != 0 && self.can_send_itself(signal) {
            let info = self.info(signal, code);
            self.send_to_thread(target, info).unwrap_or(Ok(()))?;
        }
        Ok(0)
    }

    pub(crate) fn tgkill(
        &mut self,
        host: &mut impl Host,
        program: u64,
        thread: u64,
        signal: u64,
    ) -> Reply {
        if [program, thread].iter().any(|n| int(*n) as i32 <= 0) {
            return Err(Errno::EINVAL);
        }
        let [program, thread] = [program, thread].map(|n| self.meant(int(n)));
        // The first thread is there as long as the program, also when it has ended.
        let ours = program == self.config.pid;
        if thread != program && ours != self.has_thread(thread) {
            return Err(Errno::ESRCH);
        }
        self.send_one(host, program, thread, signal)
    }

    /// The first program of a namespace cannot end or stop itself with a signal, as nobody else can there.
    fn can_send_itself(&self, signal: u32) -> bool {
        !self.signals.first || ![raw::SIGKILL, raw::SIGSTOP].contains(&signal)
    }

    fn kill_one(&mut self, host: &mut impl Host, pid: u32, signal: u32, code: i32) -> Reply {
        // The number of any thread stands for the whole program.
        if pid != self.config.pid && !self.has_thread(pid) {
            return self.send_to(host, Target::Process(pid), signal, code);
        }
        if signal != 0 && self.can_send_itself(signal) {
            self.send(signal, code)?;
        }
        Ok(0)
    }

    pub(crate) fn getpgid(&mut self, host: &mut impl Host, pid: u64) -> Reply {
        let group = host
            .processes()
            .group(self.or_self(pid))
            .map_err(|_| Errno::ESRCH)?;
        Ok(self.shown(group).into())
    }

    fn own_group(&self, host: &mut impl Host) -> Result<u32, Errno> {
        let group = host.processes().group(self.config.pid);
        group.map_err(|_| Errno::ESRCH)
    }

    /// 0 names the program itself.
    fn or_self(&self, pid: u64) -> u32 {
        match int(pid) {
            0 => self.config.pid,
            pid => self.meant(pid),
        }
    }

    pub(crate) fn setpgid(&mut self, host: &mut impl Host, pid: u64, group: u64) -> Reply {
        let pid = self.or_self(pid);
        let group = match int(group) {
            0 => pid,
            group if i32::try_from(group).is_err() => return Err(Errno::EINVAL),
            group => self.meant(group),
        };
        match host.processes().set_group(pid, group) {
            Ok(()) => Ok(0),
            Err(HostError::NotFound) => Err(Errno::ESRCH),
            Err(_) => Err(Errno::EPERM),
        }
    }

    pub(crate) fn getsid(&mut self, host: &mut impl Host, pid: u64) -> Reply {
        let pid = Target::Process(self.or_self(pid));
        let session = host.processes().session(pid).map_err(|_| Errno::ESRCH)?;
        Ok(self.shown(session.number).into())
    }

    pub(crate) fn setsid(&mut self, host: &mut impl Host) -> Reply {
        let pid = self.config.pid;
        host.processes().new_session().map_err(|_| Errno::EPERM)?;
        Ok(self.shown(pid).into())
    }

    /// After [`Outcome::Fork`]: the child's new namespaces. The host makes those for numbers, as in
    /// [`Processes::borrow`](crate::Processes::borrow), and those for the network: the child gets none, not even the
    /// sockets for it that are open.
    pub fn new_namespaces(&self) -> Namespaces {
        self.fork.new
    }

    /// After [`Outcome::Fork`]: whether the child has the same root and current folder as this program, also when one of
    /// the two changes them. They are then in different processes, so nobody can do that ([`Process::chroot`]).
    pub fn shares_folder(&self) -> bool {
        self.fork.shares_folder
    }

    /// The program's memory, for a host that has to copy it.
    pub fn memory(&self) -> &AddressSpace {
        &self.memory
    }
}

/// Why there is no child.
fn cannot_fork(e: HostError) -> Errno {
    match e {
        HostError::NoMemory => Errno::ENOMEM,
        // Too many namespaces in each other.
        HostError::NoSpace => Errno::ENOSPC,
        _ => Errno::EAGAIN,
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
