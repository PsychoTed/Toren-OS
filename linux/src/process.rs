// SPDX-License-Identifier: MIT OR Apache-2.0

//! A Linux program: loading it, and answering its system calls.

use crate::calls::Reply;
use crate::elf::PHDR_SIZE;
use crate::file_calls::{Attributes, HERE, fill};
use crate::files::Descriptors;
use crate::fork::{Exec, Fork, Parent};
use crate::layout::{bytes, words};
use crate::memory::{PAGE, Place, Unloaded, align_up};
use crate::namespaces::{ChildNumbers, Ids, Rights};
use crate::paths::{Found, Location, resolve};
use crate::signal_calls::{Alarm, may_be_later};
use crate::signals::Signals;
use crate::small_calls::priorities;
use crate::stack;
use crate::system_files::MAX_ARGUMENTS;
use crate::threads::Thread;
use crate::vdso::FastClock;
use crate::{
    AddressSpace, Clock, ElfError, Errno, Files, Host, HostError, Image, Node, Processes,
    Protection, Range, Segment, Status,
};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use linux_raw_sys::{auxvec as aux, general as nr};

/// Unmapped space below the stack, so that an overflow faults (Linux: 256 pages).
const STACK_GUARD: u64 = 256 * PAGE;
/// The program break starts up to this many pages after the program, at random (as on Linux).
const BRK_RANDOM_PAGES: u64 = 0x2000;
/// Arguments and environment may take at most a quarter of the stack, as on Linux.
pub(crate) const ARGUMENT_SHARE: u64 = 4;
/// Clock ticks per second as programs see them. Always 100 on x86-64 Linux.
const CLOCK_TICKS: u64 = 100;
/// `struct rlimit` value for "no limit".
const UNLIMITED: u64 = u64::MAX;
/// How many files a program can have open, and how many when it asks for more with `setrlimit`, as `wineserver` does: it has those of all
/// Windows programs, 1,400 while Steam asks who signs in. On Linux it is 1024 too, and at most 524,288 with systemd.
const OPEN_FILES: [u64; 2] = [1024, 65_536];

/// Everything about the process that the host decides.
#[derive(Clone, Debug)]
pub struct Config {
    /// Addresses the program may use. The host randomizes the end; the stack and the mappings
    /// are placed down from it.
    pub space: Range,
    /// Ranges inside `space` that belong to the library itself.
    pub reserved: Vec<Range>,
    /// Where a position-independent program goes. Random, chosen by the host.
    pub base: u64,
    /// The same for programs that take its place later (`execve`), each at a random page.
    pub bases: Range,
    pub stack_size: u64,
    pub pid: u32,
    /// Both the user and the group. It names nobody and gives no rights.
    pub user: u32,
    /// CPUs the program sees, 1 to 64.
    pub cpus: u32,
    /// CPUID leaf 1, `edx` (`AT_HWCAP`).
    pub hwcap: u32,
    /// Programs read the clock with this instead of a system call.
    pub clock: Option<FastClock>,
    /// The host tells about every exception ([`Process::fault`]). Memory that the program may write and
    /// execute needs that, and is refused without.
    pub faults: bool,
    /// The kernel release `uname` reports.
    pub release: &'static str,
    /// When set, a cap in bytes on the total memory the program is told it has (ADR-0068): a machine with
    /// less than the cap shows its true size, every machine with the cap or more shows the cap, so a web
    /// page cannot tell those apart. Free and available memory stay real but are held to no more than the
    /// reported total. `None` for ordinary Linux programs, which see the real memory. Set per launch and
    /// kept across `fork` and `execve`.
    pub memory_cap: Option<u64>,
}

/// The program to start.
#[derive(Clone, Copy, Debug)]
pub struct Program<'a> {
    pub file: &'a [u8],
    /// Its path as the program sees it.
    pub name: &'a [u8],
    pub args: &'a [&'a [u8]],
    pub env: &'a [&'a [u8]],
    /// The folder it starts in, an absolute path.
    pub folder: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadError {
    Elf(ElfError),
    /// The loader (`ld.so`) of a dynamically linked program is not there or not a program.
    Interpreter,
    /// The program does not fit in the address space.
    NoSpace,
    /// Arguments and environment are too long or contain a zero byte.
    Arguments,
    /// The folder to start in does not exist.
    Folder,
    Host(HostError),
}

impl From<ElfError> for LoadError {
    fn from(e: ElfError) -> Self {
        LoadError::Elf(e)
    }
}

impl From<HostError> for LoadError {
    fn from(e: HostError) -> Self {
        LoadError::Host(e)
    }
}

/// Registers at the program's first instruction. All others are 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Start {
    pub entry: u64,
    pub stack: u64,
}

/// The general registers of the program, in the order in which Toren's kernel hands them over
/// (`thread_upcall` in docs/ABI.md).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Registers {
    pub rax: u64,
    pub rbx: u64,
    pub rcx: u64,
    pub rdx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub rbp: u64,
    pub rsp: u64,
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rip: u64,
    pub rflags: u64,
    /// 0 in 64-bit code. In 32-bit code its segments: CS in bits 0 to 15, SS in bits 16 to 31.
    pub segments: u64,
}

/// What the host does after a system call or an exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Continue the program with the registers as they are now.
    Continue,
    /// The thread has to wait, and its registers have not changed. When
    /// [`Process::can_continue`] says so, tell the library again what the thread did (its system call,
    /// exception or interruption). Other threads go on.
    Wait,
    /// A signal has stopped the program. When [`Process::can_continue`] says so, tell the library that
    /// the thread was interrupted ([`Process::interrupt`]).
    Stop,
    /// The thread has ended, and the program goes on.
    EndThread,
    /// The program ended with this status, and all its threads.
    Exit(u8),
    /// The program was ended by this signal.
    Killed(u32),
    /// Make a copy of the program: its memory, registers and extended state. In the copy continue
    /// with [`Process::child`], and in this one call [`Process::forked`].
    Fork,
    /// Start [`Process::take_spawn`] in a new process with an empty address space, the one that
    /// [`Processes::prepare`] was for, and continue here with [`Process::resume`].
    ///
    /// [`Processes::prepare`]: crate::Processes::prepare
    Spawn,
}

#[derive(Clone, Debug)]
pub struct Process {
    pub(crate) config: Config,
    pub(crate) memory: AddressSpace,
    pub(crate) files: Descriptors,
    pub(crate) signals: Signals,
    pub(crate) alarm: Alarm,
    /// A signal has stopped all its threads.
    pub(crate) stopped: bool,
    /// Soft and hard limit per resource.
    pub(crate) limits: [[u64; 2]; nr::RLIM_NLIMITS as usize],
    pub(crate) started: u64,
    /// The current folder.
    pub(crate) folder: Location,
    /// Its `/`.
    pub(crate) root: Node,
    /// A program in another process has the same two, also when one of them changes them.
    pub(crate) shares_folder: bool,
    pub(crate) child_numbers: ChildNumbers,
    /// It and what it copies hear that there are no filters for system calls ([`crate::starters::has_no_filters`]).
    pub(crate) no_filters: bool,
    pub(crate) umask: u16,
    /// What it says about its rights, which are always the same.
    pub(crate) rights: Rights,
    /// The first program of the namespace whose numbers it uses, 0 if that is the one in which all are.
    pub(crate) first: u32,
    /// It has not begun yet, and is locked in when it does ([`bubblewrap`](crate::bubblewrap)).
    pub(crate) locks_at_start: bool,
    /// The program's path (`/proc/self/exe`).
    pub(crate) name: Vec<u8>,
    /// Its arguments, as [`About::args`](crate::About).
    pub(crate) args: Vec<u8>,
    /// It came from `fork` and has started no program of its own yet, so the arguments are those of its parent.
    pub(crate) is_copy: bool,
    /// The thread that the last call was about, and all others by their keys.
    pub(crate) thread: Box<Thread>,
    pub(crate) threads: BTreeMap<u32, Box<Thread>>,
    /// Counts waits for a `futex`, to know their order.
    pub(crate) futexes: u64,
    /// What the last `fork` asked for.
    pub(crate) fork: Fork,
    /// The program whose memory this one borrows (`vfork`).
    pub(crate) parent: Option<Box<Parent>>,
    /// What this program will run in a process of its own.
    pub(crate) next: Option<Box<Exec>>,
    pub(crate) unsupported: BTreeSet<u32>,
}

/// A program file that was checked.
#[derive(Clone, Debug)]
pub(crate) struct Loadable {
    pub file: Node,
    pub image: Image,
}

/// What a program finds on its stack.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Texts<'a> {
    pub name: &'a [u8],
    pub args: &'a [&'a [u8]],
    pub env: &'a [&'a [u8]],
}

/// Where the bytes of a program file are.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Contents<'a> {
    Memory(&'a [u8]),
    /// They go straight to where the program needs them. Large programs do not fit in the host's own memory.
    File(Node),
}

/// Map the segments of `image` at `base` and fill them.
fn place<'a>(
    host: &mut impl Host,
    memory: &mut AddressSpace,
    image: &Image,
    file: Contents<'a>,
    base: u64,
) -> Result<(), LoadError> {
    let at = |addr: u64| base.checked_add(addr).ok_or(LoadError::NoSpace);
    for s in &image.segments {
        let (start, len) = (at(s.start)?, s.end.saturating_sub(s.start));
        // The range was checked when the file was parsed.
        let part = |file: &'a [u8]| file.get(s.file.clone()).unwrap_or_default();
        if let (Protection::ReadExecute, Contents::Memory(file)) = (s.prot, file) {
            memory
                .map_code(host, start, len, at(s.data_at)?, part(file))
                .map_err(map_error)?;
            continue;
        }
        if let Contents::File(node) = file
            && let Some(end) = place_later(host, memory, s, start, node)?
        {
            let left = start.saturating_add(len).saturating_sub(end);
            if left > 0 {
                memory
                    .map(host, Place::Free(end), left, s.prot)
                    .map_err(map_error)?;
            }
            continue;
        }
        memory
            .map_to_fill(host, Place::Free(start), len)
            .map_err(map_error)?;
        match file {
            Contents::Memory(file) => host.write_memory(at(s.data_at)?, part(file))?,
            Contents::File(node) => {
                let len = s.file.len() as u64;
                fill(host, node, s.file.start as u64, at(s.data_at)?, len)?;
            }
        }
        memory
            .protect(host, start, len, s.prot)
            .map_err(map_error)?;
    }
    Ok(())
}

/// Map the pages of a segment at `start` that hold something from the file, to be loaded when the program touches
/// them. Returns where they end, or `None` if all of the segment has to be loaded now.
fn place_later(
    host: &mut impl Host,
    memory: &mut AddressSpace,
    s: &Segment,
    start: u64,
    node: Node,
) -> Result<Option<u64>, LoadError> {
    // The first page can begin before the segment does in the file.
    let before = s.data_at.saturating_sub(s.start);
    let Some(offset) = (s.file.start as u64).checked_sub(before) else {
        return Ok(None);
    };
    let zeros_from = s.file.end as u64;
    let len = align_up(zeros_from.saturating_sub(offset)).ok_or(LoadError::NoSpace)?;
    let file = Unloaded {
        node,
        offset,
        zeros_from: Some(zeros_from),
    };
    let mapped = memory
        .map_later(host, Place::Free(start), len, s.prot, file)
        .map_err(map_error)?;
    Ok(mapped.map(|start| start.saturating_add(len)))
}

/// Arguments as [`About::args`](crate::About).
pub(crate) fn joined(args: &[impl AsRef<[u8]>]) -> Vec<u8> {
    let bytes = args.iter().flat_map(|arg| arg.as_ref().iter().chain(&[0]));
    bytes.copied().take(MAX_ARGUMENTS).collect()
}

impl Process {
    /// Fill the empty address space `config.space`. `loader` is what `image` names as its
    /// interpreter.
    pub(crate) fn load_memory(
        host: &mut impl Host,
        config: &Config,
        image: &Image,
        loader: Option<&Loadable>,
        file: Contents<'_>,
        texts: Texts<'_>,
        locks_at_start: bool,
    ) -> Result<(AddressSpace, Start), LoadError> {
        let base = if image.relocatable { config.base } else { 0 };
        let at = |addr: u64| base.checked_add(addr).ok_or(LoadError::NoSpace);
        let mut memory = AddressSpace::new(config.space.clone(), &config.reserved);

        place(host, &mut memory, image, file, base)?;

        let mut random = [0; 24];
        host.random(&mut random)?;
        let [canary_low, canary_high, gap] = words(&random).unwrap_or_default();
        let brk_gap = (gap % BRK_RANDOM_PAGES).saturating_mul(PAGE);
        memory.set_brk_start(at(image.end())?.saturating_add(brk_gap));

        let stack_size = align_up(config.stack_size).ok_or(LoadError::NoSpace)?;
        let bottom = memory
            .map(host, Place::Any(0), stack_size, Protection::ReadWrite)
            .map_err(map_error)?;
        memory.reserve(bottom.saturating_sub(STACK_GUARD)..bottom);

        // The loader starts first, finds the program through the auxiliary vector, and jumps to it.
        let mut entry = at(image.entry)?;
        if locks_at_start {
            entry = crate::bubblewrap::load(host, &mut memory, entry)?;
        }
        let (first, loader_base) = match loader {
            None => (entry, 0),
            Some(Loadable { file, image }) => {
                let base = if image.relocatable {
                    // Find room for all of it, then fill that.
                    let len = image.end().saturating_sub(image.start());
                    let start = memory
                        .map(host, Place::Any(0), len, Protection::None)
                        .map_err(map_error)?;
                    memory.unmap(host, start, len).map_err(map_error)?;
                    start.checked_sub(image.start()).ok_or(LoadError::NoSpace)?
                } else {
                    0
                };
                place(host, &mut memory, image, Contents::File(*file), base)?;
                let first = base.checked_add(image.entry).ok_or(LoadError::NoSpace)?;
                (first, base)
            }
        };
        let clock = crate::vdso::load(host, &mut memory, config.clock)?;
        let phdrs = image.phdrs.map(at).transpose()?.unwrap_or(0);
        let user = u64::from(config.user);
        let signal_stack = crate::signal_frame::size(&host.extended_state()?);
        let vector = |p: stack::Pointers| {
            let mut vector = alloc::vec![
                (aux::AT_HWCAP, u64::from(config.hwcap)),
                (aux::AT_PAGESZ, PAGE),
                (aux::AT_CLKTCK, CLOCK_TICKS),
                (aux::AT_PHDR, phdrs),
                (aux::AT_PHENT, PHDR_SIZE),
                (aux::AT_PHNUM, u64::from(image.phdr_count)),
                (aux::AT_BASE, loader_base),
                (aux::AT_FLAGS, 0),
                (aux::AT_ENTRY, entry),
                (aux::AT_UID, user),
                (aux::AT_EUID, user),
                (aux::AT_GID, user),
                (aux::AT_EGID, user),
                (aux::AT_SECURE, 0),
                (aux::AT_MINSIGSTKSZ, signal_stack),
                (aux::AT_RANDOM, p.random),
                (aux::AT_EXECFN, p.exec_name),
                (aux::AT_PLATFORM, p.platform),
            ];
            if clock != 0 {
                vector.push((aux::AT_SYSINFO_EHDR, clock));
            }
            vector
        };
        let initial = stack::build(
            bottom.saturating_add(stack_size),
            stack_size / ARGUMENT_SHARE,
            texts.name,
            texts.args,
            texts.env,
            bytes([canary_low, canary_high]),
            vector,
        )
        .ok_or(LoadError::Arguments)?;
        host.write_memory(initial.pointer, &initial.bytes)?;
        memory.arguments = initial.arguments;

        Ok((
            memory,
            Start {
                entry: first,
                stack: initial.pointer,
            },
        ))
    }

    /// Load `program` into the empty address space `config.space`.
    pub fn load(
        host: &mut impl Host,
        config: Config,
        program: Program,
    ) -> Result<(Process, Start), LoadError> {
        let image = Image::parse(program.file)?;
        let root = Location::root(host.files().root());
        let loader = crate::fork::loader(host, root.node(), &root, &image, config.user)
            .map_err(|_| LoadError::Interpreter)?;
        let file = Contents::Memory(program.file);
        let texts = Texts {
            name: program.name,
            args: program.args,
            env: program.env,
        };
        let (memory, start) =
            Process::load_memory(host, &config, &image, loader.as_ref(), file, texts, false)?;

        let folder = resolve(host, root.node(), &root, program.folder, true, config.user)
            .and_then(Found::into_folder)
            .map_err(|_| LoadError::Folder)?;
        host.files().hold(folder.node());

        let mut limits = [[UNLIMITED; 2]; nr::RLIM_NLIMITS as usize];
        for (resource, limit) in [
            (nr::RLIMIT_STACK, [config.stack_size; 2]),
            (nr::RLIMIT_NOFILE, OPEN_FILES),
            (nr::RLIMIT_CORE, [0; 2]),
        ] {
            if let Some(slot) = limits.get_mut(resource as usize) {
                *slot = limit;
            }
        }
        let process = Process {
            memory,
            files: Descriptors::new(host),
            signals: Signals::new(),
            alarm: Alarm::OFF,
            stopped: false,
            limits,
            started: host.now(Clock::Monotonic),
            folder,
            root: root.node(),
            shares_folder: false,
            child_numbers: ChildNumbers::Same,
            no_filters: false,
            umask: 0o022,
            rights: Rights::default(),
            first: 0,
            locks_at_start: false,
            name: program.name.into(),
            args: joined(program.args),
            is_copy: false,
            thread: Box::new(Thread::new(
                config.pid,
                crate::calls::short_name(program.name),
            )),
            threads: BTreeMap::new(),
            futexes: 0,
            fork: Fork::default(),
            parent: None,
            next: None,
            unsupported: BTreeSet::new(),
            config,
        };
        process.introduce(host);
        Ok((process, start))
    }

    /// What it was started with, a zero after each argument. `None` for a copy of another process that has started no program.
    pub fn arguments(&self) -> Option<&[u8]> {
        (!self.is_copy).then_some(&self.args)
    }

    /// System calls the program made that the library does not have. It got `ENOSYS`.
    pub fn unsupported(&self) -> impl Iterator<Item = u32> {
        self.unsupported.iter().copied()
    }

    /// Answer the system call that a thread of the program just made: `registers` are as after the
    /// `syscall` instruction, with the number still in `rax`. `thread` is the host's name for it, see
    /// [`Process::thread`].
    pub fn syscall(
        &mut self,
        host: &mut impl Host,
        thread: u32,
        registers: &mut Registers,
    ) -> Outcome {
        if !self.make_current(thread) {
            return Outcome::Wait;
        }
        if self.is_stopped(host) {
            return Outcome::Wait;
        }
        self.files.begin(thread);
        // Linux looks at the lower half of the register only.
        let number = registers.rax as u32;
        if let Some(outcome) = self.filter(host, crate::bpf::X86_64, registers) {
            return self.settle(host, registers, outcome);
        }
        let outcome = match number {
            nr::__NR_exit_group => Outcome::Exit(registers.rdi as u8),
            nr::__NR_exit => self.exit_thread(host, registers.rdi as u8),
            nr::__NR_rt_sigreturn => self.rt_sigreturn(host, registers),
            nr::__NR_fork | nr::__NR_vfork | nr::__NR_clone => {
                match self.fork(host, number, registers) {
                    Ok(outcome) => outcome,
                    Err(e) => self.finish(host, registers, number, Err(e)),
                }
            }
            nr::__NR_execve | nr::__NR_execveat => match self.exec(host, number, registers) {
                Ok(outcome) => outcome,
                Err(e) => self.finish(host, registers, number, Err(e)),
            },
            crate::bubblewrap::LOCK if self.locks_at_start => self.lock_helper(host),
            _ => {
                if may_be_later(number) {
                    self.call().may_be_later = true;
                }
                let result = self.answer(host, number, registers);
                self.release_passed(host);
                self.finish(host, registers, number, result)
            }
        };
        self.settle(host, registers, outcome)
    }

    /// Give back everything that belongs to the host when the program has ended. The program that
    /// lent it its memory goes on.
    pub(crate) fn settle(
        &mut self,
        host: &mut impl Host,
        registers: &mut Registers,
        outcome: Outcome,
    ) -> Outcome {
        let status = match outcome {
            Outcome::Exit(status) => Status::Exit(status),
            Outcome::Killed(signal) => Status::Killed(signal),
            _ => return outcome,
        };
        self.files.close_all(host);
        if self.parent.is_none() {
            host.files().release(self.folder.node());
            self.memory.each_file(|node| host.files().release(node));
            return outcome;
        }
        self.go_back(host, registers, Some(status))
    }

    fn answer(&mut self, host: &mut impl Host, number: u32, registers: &Registers) -> Reply {
        let Registers {
            rdi: a,
            rsi: b,
            rdx: c,
            r10: d,
            r8: e,
            r9: f,
            ..
        } = *registers;
        match number {
            nr::__NR_read => self.read(host, a, b, c),
            nr::__NR_write => self.write(host, a, b, c),
            nr::__NR_readv => self.readv(host, [a, b, c]),
            nr::__NR_writev => self.writev(host, [a, b, c]),
            nr::__NR_pread64 => self.pread(host, a, b, c, d),
            nr::__NR_pwrite64 => self.pwrite(host, a, b, c, d),
            nr::__NR_preadv => self.vectored_at(host, [a, b, c, d], Self::pread),
            nr::__NR_pwritev => self.vectored_at(host, [a, b, c, d], Self::pwrite),
            nr::__NR_sendfile => self.sendfile(host, a, b, c, d),
            nr::__NR_lseek => self.lseek(host, a, b, c),
            nr::__NR_open => self.open(host, HERE, a, b, c),
            nr::__NR_openat => self.open(host, a, b, c, d),
            nr::__NR_creat => self.open(host, HERE, a, CREATE_FLAGS, b),
            nr::__NR_close => self.close(host, a),
            nr::__NR_close_range => self.close_range(host, a, b, c),
            nr::__NR_pipe => self.pipe(host, a, 0),
            nr::__NR_pipe2 => self.pipe(host, a, b),
            nr::__NR_dup => self.files.duplicate(a, 0, self.open_files(), false),
            nr::__NR_dup2 => self.dup2(host, a, b),
            nr::__NR_dup3 => self.dup3(host, a, b, c),
            nr::__NR_fcntl => self.fcntl(host, a, b, c),
            nr::__NR_flock => self.flock(host, a, b),
            nr::__NR_ioctl => self.ioctl(host, a, b, c),
            nr::__NR_fsync | nr::__NR_fdatasync => self.fsync(host, a),
            nr::__NR_sync => host.files().sync().map(|()| 0).map_err(Errno::from),

            nr::__NR_stat => self.stat(host, HERE, a, b, 0),
            nr::__NR_lstat => self.stat(host, HERE, a, b, u64::from(nr::AT_SYMLINK_NOFOLLOW)),
            nr::__NR_newfstatat => self.stat(host, a, b, c, d),
            nr::__NR_fstat => self.fstat(host, a, b),
            nr::__NR_statx => self.statx(host, a, b, c, d, e),
            nr::__NR_name_to_handle_at => self.name_to_handle(host, a, b, e),
            nr::__NR_setxattr | nr::__NR_getxattr | nr::__NR_listxattr | nr::__NR_removexattr => {
                self.attributes(host, a, Attributes::Follow)
            }
            nr::__NR_lsetxattr
            | nr::__NR_lgetxattr
            | nr::__NR_llistxattr
            | nr::__NR_lremovexattr => self.attributes(host, a, Attributes::Link),
            nr::__NR_fsetxattr
            | nr::__NR_fgetxattr
            | nr::__NR_flistxattr
            | nr::__NR_fremovexattr => self.attributes(host, a, Attributes::Open),
            nr::__NR_fadvise64 => self.fadvise(a, c, d),
            nr::__NR_socket => self.new_socket(host, a, b, c),
            nr::__NR_bind => self.bind(host, a, b, c),
            nr::__NR_listen => self.listen(host, a, b),
            nr::__NR_connect => self.connect(host, a, b, c),
            nr::__NR_accept => self.accept(host, a, [b, c], 0),
            nr::__NR_accept4 => self.accept(host, a, [b, c], d),
            nr::__NR_socketpair => self.socket_pair(host, a, b, c, d),
            nr::__NR_shutdown => self.shutdown(host, a, b),
            nr::__NR_getsockname => self.socket_name(host, a, b, c),
            nr::__NR_getpeername => self.peer_name(host, a, b, c),
            nr::__NR_getsockopt => self.getsockopt(host, [a, b, c], d, e),
            nr::__NR_setsockopt => self.setsockopt(host, [a, b, c], d, e),
            nr::__NR_sendto => self.sendto(host, [a, b, c, d], [e, f]),
            nr::__NR_recvfrom => self.recvfrom(host, [a, b, c, d], [e, f]),
            nr::__NR_sendmsg => self.sendmsg(host, a, b, c),
            nr::__NR_recvmsg => self.recvmsg(host, a, b, c),
            nr::__NR_sendmmsg => self.sendmmsg(host, [a, b, c, d]),
            nr::__NR_eventfd => self.eventfd(host, a, 0),
            nr::__NR_eventfd2 => self.eventfd(host, a, b),
            nr::__NR_timerfd_create => self.timerfd(host, a, b),
            nr::__NR_timerfd_settime => self.timerfd_settime(host, a, b, c, d),
            nr::__NR_timerfd_gettime => self.timerfd_gettime(host, a, b),

            nr::__NR_select => self.select(host, a, [b, c, d], e),
            nr::__NR_pselect6 => self.pselect(host, a, [b, c, d], e, f),
            nr::__NR_epoll_create if a as i32 <= 0 => Err(Errno::EINVAL),
            nr::__NR_epoll_create => self.epoll_create(host, 0),
            nr::__NR_epoll_create1 => self.epoll_create(host, a),
            nr::__NR_epoll_ctl => self.epoll_ctl(host, a, b, c, d),
            nr::__NR_epoll_wait => self.epoll_wait_milliseconds(host, [a, b, c, d], [0; 2]),
            nr::__NR_epoll_pwait => self.epoll_wait_milliseconds(host, [a, b, c, d], [e, f]),
            nr::__NR_epoll_pwait2 => self.epoll_wait_time(host, [a, b, c, d], [e, f]),
            nr::__NR_inotify_init => self.inotify_init(host, 0),
            nr::__NR_inotify_init1 => self.inotify_init(host, a),
            nr::__NR_inotify_add_watch => self.inotify_add_watch(host, a, b, c),
            nr::__NR_inotify_rm_watch => self.inotify_rm_watch(host, a, b),
            nr::__NR_statfs => self.statfs_path(host, a, b),
            nr::__NR_fstatfs => self
                .files
                .get(a)
                .map(|_| ())
                .and_then(|()| self.statfs(host, b)),
            nr::__NR_access => self.access(host, HERE, a, b, 0),
            nr::__NR_faccessat => self.access(host, a, b, c, 0),
            nr::__NR_faccessat2 => self.access(host, a, b, c, d),
            nr::__NR_readlink => self.readlink(host, HERE, a, b, c),
            nr::__NR_readlinkat => self.readlink(host, a, b, c, d),
            nr::__NR_getdents64 => self.getdents(host, a, b, c),
            nr::__NR_getcwd => self.getcwd(host, a, b),
            nr::__NR_chdir => self.chdir(host, a),
            nr::__NR_fchdir => self.fchdir(host, a),

            nr::__NR_mkdir => self.mkdir(host, HERE, a, b),
            nr::__NR_mkdirat => self.mkdir(host, a, b, c),
            nr::__NR_rmdir => self.unlink(host, HERE, a, u64::from(nr::AT_REMOVEDIR)),
            nr::__NR_unlink => self.unlink(host, HERE, a, 0),
            nr::__NR_unlinkat => self.unlink(host, a, b, c),
            nr::__NR_rename => self.rename(host, [HERE, a], [HERE, b], 0),
            nr::__NR_renameat => self.rename(host, [a, b], [c, d], 0),
            nr::__NR_renameat2 => self.rename(host, [a, b], [c, d], e),
            nr::__NR_symlink => self.symlink(host, a, HERE, b),
            nr::__NR_symlinkat => self.symlink(host, a, b, c),
            nr::__NR_link => self.link(host, [HERE, a], [HERE, b], 0),
            nr::__NR_linkat => self.link(host, [a, b], [c, d], e),
            nr::__NR_chmod => self.chmod(host, HERE, a, b),
            nr::__NR_fchmod => self.fchmod(host, a, b),
            nr::__NR_fchmodat => self.chmod(host, a, b, c),
            nr::__NR_chown => self.chown(host, HERE, a, [b, c], 0),
            nr::__NR_lchown => {
                self.chown(host, HERE, a, [b, c], u64::from(nr::AT_SYMLINK_NOFOLLOW))
            }
            nr::__NR_fchownat => self.chown(host, a, b, [c, d], e),
            nr::__NR_fchown => self.fchown(a, b, c),
            nr::__NR_truncate => self.truncate(host, a, b),
            nr::__NR_fallocate => self.fallocate(host, a, b, c, d),
            nr::__NR_memfd_create => self.memfd_create(host, a, b),
            nr::__NR_ftruncate => self.ftruncate(host, a, b),
            nr::__NR_utimensat => self.utimensat(host, a, b, c, d),
            nr::__NR_umask => Ok(u64::from(core::mem::replace(
                &mut self.umask,
                (a & 0o777) as u16,
            ))),

            nr::__NR_poll => self.poll_milliseconds(host, a, b, c),
            nr::__NR_ppoll => self.ppoll(host, a, b, c, [d, e]),

            nr::__NR_mmap => self.mmap(host, a, b, c, d, e, f),
            nr::__NR_munmap => self.memory.unmap(host, a, b).map(|()| 0),
            nr::__NR_mprotect => self.mprotect(host, a, b, c),
            nr::__NR_mremap => self.mremap(host, a, b, c, d),
            nr::__NR_msync => self.msync(host, a, b, c),
            nr::__NR_mincore => self.mincore(host, a, b, c),
            nr::__NR_mlock | nr::__NR_munlock => self.mlock(a, b),
            nr::__NR_mlock2 => self.mlock2(a, b, c),
            nr::__NR_mlockall => self.mlockall(a),
            nr::__NR_munlockall => Ok(0),
            nr::__NR_madvise => self.madvise(host, a, b, c),
            nr::__NR_brk => Ok(self.memory.set_brk(host, a)),

            nr::__NR_rt_sigaction => self.rt_sigaction(host, a, b, c, d),
            nr::__NR_rt_sigpending => self.rt_sigpending(host, a, b),
            nr::__NR_rt_sigprocmask => self.rt_sigprocmask(host, a, b, c, d),
            nr::__NR_rt_sigsuspend => self.rt_sigsuspend(host, a, b),
            nr::__NR_rt_sigtimedwait => self.rt_sigtimedwait(host, a, b, c, d),
            nr::__NR_sigaltstack => self.sigaltstack(host, a, b, registers.rsp),
            nr::__NR_kill => self.kill(host, a, b),
            nr::__NR_tkill => self.tkill(host, a, b),
            nr::__NR_tgkill => self.tgkill(host, a, b, c),
            nr::__NR_pause => self.pause(host),
            nr::__NR_alarm => self.set_alarm_seconds(host, a),
            nr::__NR_getitimer => self.getitimer(host, a, b),
            nr::__NR_setitimer => self.setitimer(host, a, b, c),

            nr::__NR_clock_gettime => self.clock_gettime(host, a, b),
            nr::__NR_clock_getres => self.clock_getres(host, a, b),
            nr::__NR_gettimeofday => self.gettimeofday(host, a, b),
            nr::__NR_time => self.time(host, a),
            nr::__NR_nanosleep => {
                self.clock_nanosleep(host, u64::from(nr::CLOCK_MONOTONIC), 0, a, b)
            }
            nr::__NR_clock_nanosleep => self.clock_nanosleep(host, a, b, c, d),

            nr::__NR_futex => self.futex(host, registers),
            nr::__NR_sched_yield => {
                host.yield_now();
                Ok(0)
            }
            nr::__NR_sched_setaffinity => self.sched_setaffinity(host, a, b, c),
            nr::__NR_sched_getaffinity => self.sched_getaffinity(host, a, b, c),
            nr::__NR_sched_getscheduler => self.sched_getscheduler(a),
            nr::__NR_sched_getparam => self.sched_getparam(host, a, b),
            nr::__NR_sched_setscheduler => self.sched_setscheduler(host, a, Some(b), c),
            nr::__NR_sched_setparam => self.sched_setscheduler(host, a, None, b),
            nr::__NR_sched_get_priority_min => priorities(a as u32).map(|[least, _]| least.into()),
            nr::__NR_sched_get_priority_max => priorities(a as u32).map(|[_, most]| most.into()),
            nr::__NR_getpriority => self.getpriority(a, b),
            nr::__NR_setpriority => self.setpriority(a, b, c),
            nr::__NR_getcpu => self.getcpu(host, a, b),
            nr::__NR_getrusage => self.getrusage(host, a, b),
            nr::__NR_times => self.times(host, a),
            nr::__NR_getpid => Ok(self.shown(self.config.pid).into()),
            nr::__NR_gettid => Ok(self.shown(self.thread.number).into()),
            nr::__NR_set_tid_address => {
                self.thread.clear = a;
                Ok(u64::from(self.thread.number))
            }
            nr::__NR_getppid => Ok(self.shown(host.processes().parent()).into()),
            nr::__NR_getpgrp => self.getpgid(host, 0),
            nr::__NR_getpgid => self.getpgid(host, a),
            nr::__NR_setpgid => self.setpgid(host, a, b),
            nr::__NR_getsid => self.getsid(host, a),
            nr::__NR_setsid => self.setsid(host),
            nr::__NR_wait4 => self.wait4(host, a, b, c, d),
            // Looking at a child without taking it. Go programs do without when the call is missing.
            nr::__NR_waitid => self.waitid(host, [a, b], c, d, e),
            nr::__NR_getuid | nr::__NR_geteuid => Ok(self.id(Ids::Users).into()),
            nr::__NR_getgid | nr::__NR_getegid => Ok(self.id(Ids::Groups).into()),
            nr::__NR_getresuid | nr::__NR_getresgid => {
                let id = match number {
                    nr::__NR_getresuid => self.id(Ids::Users),
                    _ => self.id(Ids::Groups),
                };
                for place in [a, b, c] {
                    self.memory.write(host, place, &id.to_le_bytes())?;
                }
                Ok(0)
            }
            // No supplementary groups.
            nr::__NR_getgroups if (a as i32) < 0 => Err(Errno::EINVAL),
            nr::__NR_getgroups => Ok(0),
            // There is one user, and no way to become another.
            nr::__NR_setuid | nr::__NR_setgid => {
                if a as u32 == self.config.user {
                    Ok(0)
                } else {
                    Err(Errno::EPERM)
                }
            }
            nr::__NR_setreuid | nr::__NR_setregid => self.set_users(&[a, b]),
            nr::__NR_setresuid | nr::__NR_setresgid => self.set_users(&[a, b, c]),
            // It returns the user from before, and that is all that it tells about a failure.
            nr::__NR_setfsuid | nr::__NR_setfsgid => Ok(u64::from(self.config.user)),
            nr::__NR_setgroups => Err(Errno::EPERM),
            nr::__NR_capget => self.capget(host, a, b),
            nr::__NR_capset => self.capset(host, a, b),
            nr::__NR_process_vm_readv => self.other_memory(host, [a, b, c, d, e, f], false),
            nr::__NR_process_vm_writev => self.other_memory(host, [a, b, c, d, e, f], true),
            nr::__NR_prctl => self.prctl(host, a, [b, c, d, e]),
            nr::__NR_unshare => self.unshare(a),
            nr::__NR_chroot => self.chroot(host, a),
            nr::__NR_seccomp => self.seccomp(host, a, b, c),
            // Nobody has a limit on a disk here, which is what Firefox asks before it saves a file.
            nr::__NR_quotactl => Err(Errno::ESRCH),
            nr::__NR_arch_prctl => self.arch_prctl(host, a, b),
            nr::__NR_prlimit64 => self.prlimit(host, a, b, c, d),
            nr::__NR_getrlimit => self.prlimit(host, 0, a, 0, b),
            nr::__NR_setrlimit => self.prlimit(host, 0, a, b, 0),
            nr::__NR_uname => self.uname(host, a),
            nr::__NR_sysinfo => {
                let uptime = host.now(Clock::Monotonic) / 1_000_000_000;
                let memory = crate::layout::seen_memory(self.config.memory_cap, host.memory());
                let info = crate::layout::sysinfo(uptime, memory);
                self.memory.write(host, a, &info).map(|()| 0)
            }
            nr::__NR_getrandom => self.getrandom(host, a, b, c),
            nr::__NR_set_robust_list if b != ROBUST_LIST_SIZE => Err(Errno::EINVAL),
            nr::__NR_set_robust_list => {
                self.thread.robust = a;
                Ok(0)
            }
            // glibc tries them, `rseq` in every program and `clone3` for every thread, and does without.
            // A Linux for computers with one kind of memory does not have `get_mempolicy` either.
            nr::__NR_rseq | nr::__NR_clone3 | nr::__NR_get_mempolicy => Err(Errno::ENOSYS),
            _ => {
                self.unsupported.insert(number);
                Err(Errno::ENOSYS)
            }
        }
    }

    pub(crate) fn open_files(&self) -> usize {
        let limit = self
            .limits
            .get(nr::RLIMIT_NOFILE as usize)
            .map_or(0, |l| l[0]);
        limit.min(OPEN_FILES[1]) as usize
    }
}

/// What `creat` adds to a path.
const CREATE_FLAGS: u64 = (nr::O_CREAT | nr::O_WRONLY | nr::O_TRUNC) as u64;

/// `sizeof(struct robust_list_head)`.
const ROBUST_LIST_SIZE: u64 = 24;

/// Loading maps memory only; its errors are about space.
fn map_error(e: Errno) -> LoadError {
    match e {
        Errno::EACCES => LoadError::Host(HostError::Denied),
        Errno::ENOSYS => LoadError::Host(HostError::NotSupported),
        _ => LoadError::NoSpace,
    }
}
