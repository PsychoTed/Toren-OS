// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/proc`: what programs read to find out about the system and about each other (`proc(5)`).
//!
//! The group of programs ([`shared`](crate::shared)) has the folders, since only it knows which programs there are.
//! What a file says is written by the library of the program that reads it, when it reads.

use crate::memory::Mapping;
use crate::namespaces::Ids;
use crate::ram::{MOST_WATCHERS, MOST_WATCHES, ProgramTable};
use crate::threads::Thread;
use crate::{
    Clock, Entry, Errno, Files, Host, HostError, Kind, Metadata, Node, Process, Processes,
};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use core::ops::Range;

/// Marks a node of `/proc`. The numbers of the thread and of the program follow, and the index in [`PLACES`].
const MARK: Node = 1 << 62;
/// The numbers of programs and threads are below this, as `pid_max` says.
const NUMBERS: u32 = 1 << 22;
/// Where the numbers are in a node.
const PROGRAM: u32 = 8;
const THREAD: u32 = 30;
/// The folder of one thread, whose number is `#`.
const OF_THREAD: &str = "#/task/#";
const NAME: &[u8] = b"proc";

/// All that there is, with `#` for the number of a program and then of a thread.
const PLACES: &[(&str, Kind)] = &[
    ("", Kind::Folder),
    ("cpuinfo", Kind::File),
    ("filesystems", Kind::File),
    ("loadavg", Kind::File),
    ("meminfo", Kind::File),
    ("mounts", Kind::Link),
    ("net", Kind::Link),
    ("self", Kind::Link),
    ("stat", Kind::File),
    ("sys", Kind::Folder),
    ("sys/fs", Kind::Folder),
    ("sys/fs/inotify", Kind::Folder),
    ("sys/fs/inotify/max_user_instances", Kind::File),
    ("sys/fs/inotify/max_user_watches", Kind::File),
    ("sys/kernel", Kind::Folder),
    ("sys/kernel/hostname", Kind::File),
    ("sys/kernel/osrelease", Kind::File),
    ("sys/kernel/ostype", Kind::File),
    ("sys/kernel/pid_max", Kind::File),
    ("uptime", Kind::File),
    ("version", Kind::File),
    ("#", Kind::Folder),
    ("#/cmdline", Kind::File),
    ("#/comm", Kind::File),
    ("#/exe", Kind::Link),
    ("#/fd", Kind::Folder),
    ("#/fdinfo", Kind::Folder),
    ("#/gid_map", Kind::File),
    ("#/maps", Kind::File),
    ("#/mountinfo", Kind::File),
    ("#/mounts", Kind::File),
    ("#/net", Kind::Folder),
    ("#/net/dev", Kind::File),
    ("#/net/route", Kind::File),
    // Links on Linux, to what tells one namespace from another. Here they only say which kinds there are.
    ("#/ns", Kind::Folder),
    ("#/ns/ipc", Kind::File),
    ("#/ns/net", Kind::File),
    ("#/ns/pid", Kind::File),
    ("#/ns/user", Kind::File),
    ("#/setgroups", Kind::File),
    ("#/stat", Kind::File),
    ("#/statm", Kind::File),
    ("#/status", Kind::File),
    ("#/task", Kind::Folder),
    (OF_THREAD, Kind::Folder),
    ("#/task/#/comm", Kind::File),
    ("#/task/#/stat", Kind::File),
    ("#/task/#/status", Kind::File),
    ("#/uid_map", Kind::File),
    // No program can find it by a name.
    (NOWHERE_PATH, Kind::Folder),
];

const NOWHERE_PATH: &str = "nowhere#";
/// The root folder of a program that has locked itself in ([`Process::chroot`]): nothing is there, and never will be.
pub const NOWHERE: Node = MARK | (PLACES.len() as u64 - 1);

/// `/proc/mounts`.
const MOUNTS: &str = "toren / tfs rw,relatime 0 0\n\
    tmpfs /dev tmpfs rw,relatime 0 0\n\
    tmpfs /run tmpfs rw,relatime 0 0\n\
    proc /proc proc rw,relatime 0 0\n";

/// What a program can write, if it is about itself.
const WRITABLE: &[&str] = &["#/gid_map", "#/setgroups", "#/uid_map"];

/// Linux counts these times in hundredths of a second.
const NANOSECONDS_PER_TICK: u64 = 10_000_000;

/// What a program tells the others about itself.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct About {
    /// Of its first thread, as `ps` shows it.
    pub name: Vec<u8>,
    /// The absolute path of its file.
    pub path: Vec<u8>,
    /// Its arguments, each with a zero after it. At most [`MAX_ARGUMENTS`] bytes.
    pub args: Vec<u8>,
    /// Nanoseconds since boot.
    pub started: u64,
}

/// More of a program's arguments is not told.
pub const MAX_ARGUMENTS: usize = 4096;

/// What everybody can know about a program.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Known {
    pub parent: u32,
    pub group: u32,
    pub session: u32,
    /// The device number of its terminal, or 0.
    pub terminal: u32,
    /// It has ended, and its parent has not asked how.
    pub ended: bool,
    /// A signal has stopped it.
    pub stopped: bool,
    pub about: About,
}

/// Whether the node is in `/proc`. The group has these, not the host's files.
pub fn is_system(node: Node) -> bool {
    node & MARK != 0 && !crate::shared::is_in_memory(node)
}

/// `/proc`, if `name` in `folder` means that. `root` is the root folder.
pub fn enter(root: Node, folder: Node, name: &[u8]) -> Option<Node> {
    (folder == root && name == NAME).then_some(MARK)
}

/// Add `/proc` to what is in `folder`, instead of a file with that name.
pub fn add_entry(root: Node, folder: Node, entries: &mut Vec<Entry>) {
    if folder == root {
        entries.retain(|entry| entry.name != NAME);
        entries.push(Entry {
            node: MARK,
            kind: Kind::Folder,
            name: NAME.into(),
        });
    }
}

/// What a node is about.
#[derive(Clone, Copy)]
struct Place {
    /// 0 for none.
    program: u32,
    /// 0 for none.
    thread: u32,
    path: &'static str,
    kind: Kind,
}

fn place(node: Node) -> Option<Place> {
    let (path, kind) = PLACES.get(usize::from(node as u8))?;
    let number = |at: u32| (node >> at) as u32 % NUMBERS;
    Some(Place {
        program: number(PROGRAM),
        thread: number(THREAD),
        path,
        kind: *kind,
    })
}

fn node(program: u32, thread: u32, path: &str) -> Option<Node> {
    let index = PLACES.iter().position(|(place, _)| *place == path)?;
    if program >= NUMBERS || thread >= NUMBERS {
        return None;
    }
    let program = if path.starts_with('#') { program } else { 0 };
    let thread = if path.starts_with(OF_THREAD) {
        thread
    } else {
        0
    };
    Some(MARK | u64::from(thread) << THREAD | u64::from(program) << PROGRAM | index as u64)
}

/// Whether the last name of a place is a number.
fn is_number(path: &str) -> bool {
    path.ends_with('#')
}

/// The folder and the last name of a place.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The number that a name stands for, only as Linux writes it.
fn number(name: &[u8]) -> Option<u32> {
    let text = core::str::from_utf8(name).ok()?;
    let number: u32 = text.parse().ok()?;
    (format!("{number}") == text).then_some(number)
}

/// Whether the node tells something about another program than `pid` and those that it has started.
pub fn is_about_others(programs: &ProgramTable, pid: u32, node: Node) -> bool {
    let program = place(node).map_or(0, |place| place.program);
    program != 0 && !programs.descends(program, pid)
}

fn existing(programs: &ProgramTable, node: Node) -> Result<Place, HostError> {
    let place = place(node).ok_or(HostError::NotFound)?;
    if place.path.starts_with('#') && !programs.exists(place.program) {
        return Err(HostError::NotFound);
    }
    Ok(place)
}

/// `asking` is the program that looks. Only its own library knows its threads, and checks afterwards that there is
/// one with this number ([`Process::has_place`]). Of the others the first thread is known.
pub fn lookup(
    programs: &ProgramTable,
    asking: u32,
    folder: Node,
    name: &[u8],
) -> Result<Node, HostError> {
    let folder = existing(programs, folder)?;
    if folder.kind != Kind::Folder {
        return Err(HostError::NotFolder);
    }
    let found = match (folder.path, number(name)) {
        ("", Some(program)) if programs.exists(program) => node(program, 0, "#"),
        ("#/task", Some(thread)) if [asking, thread].contains(&folder.program) => {
            node(folder.program, thread, OF_THREAD)
        }
        _ => core::str::from_utf8(name).ok().and_then(|name| {
            let (path, _) = PLACES.iter().find(|(path, _)| {
                !is_number(path) && !path.is_empty() && split(path) == (folder.path, name)
            })?;
            node(folder.program, folder.thread, path)
        }),
    };
    found.ok_or(HostError::NotFound)
}

pub fn metadata(programs: &ProgramTable, node: Node) -> Result<Metadata, HostError> {
    let Place { path, kind, .. } = existing(programs, node)?;
    Ok(Metadata {
        kind,
        // As on Linux: nobody knows it before reading.
        size: 0,
        permissions: match kind {
            Kind::Folder => 0o555,
            Kind::Link => 0o777,
            Kind::File if WRITABLE.contains(&path) => 0o644,
            Kind::File | Kind::Socket => 0o444,
        },
        links: match (path, kind) {
            ("#/task", _) => links_of_threads(1),
            (_, Kind::Folder) => 2,
            _ => 1,
        },
        modified: 0,
        to_read: false,
    })
}

/// Of the folder with that many threads: each folder in it has a link to it. Programs count their threads so.
fn links_of_threads(threads: usize) -> u32 {
    u32::try_from(threads).map_or(u32::MAX, |threads| threads.saturating_add(2))
}

/// A folder whose name is a number.
fn numbered(node: Option<Node>, number: u32) -> Option<Entry> {
    Some(Entry {
        node: node?,
        kind: Kind::Folder,
        name: format!("{number}").into_bytes(),
    })
}

pub fn list(programs: &ProgramTable, folder: Node) -> Result<Vec<Entry>, HostError> {
    let folder = existing(programs, folder)?;
    if folder.kind != Kind::Folder {
        return Err(HostError::NotFolder);
    }
    let inside = PLACES
        .iter()
        .filter(|(path, _)| !is_number(path) && !path.is_empty() && split(path).0 == folder.path);
    let mut entries: Vec<Entry> = inside
        .filter_map(|(path, kind)| {
            Some(Entry {
                node: node(folder.program, folder.thread, path)?,
                kind: *kind,
                name: split(path).1.into(),
            })
        })
        .collect();
    match folder.path {
        "" => {
            let programs = programs.numbers();
            entries.extend(programs.filter_map(|n| numbered(node(n, 0, "#"), n)));
        }
        "#/task" => entries.extend(first_thread(folder.program)),
        _ => {}
    }
    Ok(entries)
}

fn first_thread(program: u32) -> Option<Entry> {
    numbered(node(program, program, OF_THREAD), program)
}

/// `asking` is the program that follows the link.
pub fn read_link(programs: &ProgramTable, asking: u32, link: Node) -> Result<Vec<u8>, HostError> {
    let Place { program, path, .. } = existing(programs, link)?;
    match path {
        "self" => Ok(format!("{asking}").into_bytes()),
        "mounts" => Ok(b"self/mounts".into()),
        "net" => Ok(b"self/net".into()),
        // An ended program has none.
        "#/exe" => match programs.about(program) {
            Some(about) if !about.path.is_empty() => Ok(about.path.clone()),
            _ => Err(HostError::NotFound),
        },
        _ => Err(HostError::BadName),
    }
}

/// As its program has set it (`prctl`), without the zeroes after it.
fn short_name(thread: &Thread) -> Vec<u8> {
    let name = thread.name.split(|byte| *byte == 0).next();
    name.unwrap_or_default().into()
}

impl Process {
    /// Tell the other programs what this one is, after it has started or changed its name.
    pub(crate) fn introduce(&self, host: &mut impl Host) {
        let first = self.threads.get(&self.config.pid).unwrap_or(&self.thread);
        let args = self.arguments_now(host);
        host.processes().introduce(&About {
            name: short_name(first),
            path: self.name.clone(),
            args,
            started: self.started,
        });
    }

    /// The memory where the arguments were at the start: a program changes them to say what it does (`setproctitle`).
    /// See `proc_pid_cmdline(5)`.
    fn arguments_now(&self, host: &mut impl Host) -> Vec<u8> {
        let Range { start, end } = self.memory.arguments;
        let len = end.saturating_sub(start);
        let mut text = vec![0; len.min(MAX_ARGUMENTS as u64) as usize];
        // A program may have unmapped them, or have none.
        if text.is_empty() || self.memory.read(host, start, &mut text).is_err() {
            return self.args.clone();
        }
        // A title that is longer than the arguments goes on over the environment, up to its first zero.
        let whole = text.len() as u64 == len;
        if whole
            && text.last().is_some_and(|byte| *byte != 0)
            && let Ok(title) = self.memory.read_text(host, start, MAX_ARGUMENTS as u64)
        {
            text = title;
            text.push(0);
            text.truncate(MAX_ARGUMENTS);
        }
        text
    }

    /// Read a file, also one of `/proc`.
    pub(crate) fn read_node(
        &self,
        host: &mut impl Host,
        file: Node,
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, Errno> {
        if !is_system(file) {
            return Ok(host.files().read_file(file, offset, buf)?);
        }
        let text = self.system_text(host, file)?;
        let rest = usize::try_from(offset).ok().and_then(|at| text.get(at..));
        let pairs = buf.iter_mut().zip(rest.unwrap_or_default());
        Ok(pairs.map(|(to, from)| *to = *from).count())
    }

    /// The place of a file that this program can write in `/proc`. Those of its children, which Linux would let it write
    /// too, only they know.
    fn writable_place(&self, file: Node) -> Result<&'static str, Errno> {
        let place = place(file).filter(|place| WRITABLE.contains(&place.path));
        let own = place.filter(|place| place.program == self.config.pid);
        own.map(|place| place.path).ok_or(Errno::EPERM)
    }

    /// Before a file is opened to be written.
    pub(crate) fn check_writing(&self, file: Node) -> Result<(), Errno> {
        if !is_system(file) {
            return Ok(());
        }
        self.may_open_to_write(self.writable_place(file)?)
    }

    pub(crate) fn write_system(
        &mut self,
        file: Node,
        offset: u64,
        data: &[u8],
    ) -> Result<usize, Errno> {
        let path = self.writable_place(file)?;
        self.write_rights(path, offset, data)
    }

    /// All threads that have not ended.
    fn all_threads(&self) -> impl Iterator<Item = &Thread> {
        let others = self.threads.values().map(|thread| &**thread);
        others.chain([&*self.thread])
    }

    fn thread_with(&self, number: u32) -> Option<&Thread> {
        self.all_threads().find(|thread| thread.number == number)
    }

    /// Whether what [`lookup`] found is there: it does not know the threads of this program.
    pub(crate) fn has_place(&self, node: Node) -> bool {
        match place(node).filter(|_| is_system(node)) {
            Some(place)
                if place.program == self.config.pid && place.path.starts_with(OF_THREAD) =>
            {
                self.thread_with(place.thread).is_some()
            }
            _ => true,
        }
    }

    /// The links to a folder, if this program knows better than what [`metadata`] says.
    pub(crate) fn links_of(&self, node: Node) -> Option<u32> {
        let place = place(node).filter(|_| is_system(node))?;
        let threads = place.path == "#/task" && place.program == self.config.pid;
        threads.then(|| links_of_threads(self.all_threads().count()))
    }

    /// What is in the folder `fd` of this program, or in any other.
    pub(crate) fn list_node(
        &self,
        host: &mut impl Host,
        folder: Node,
    ) -> Result<Vec<Entry>, Errno> {
        let place = place(folder).filter(|_| is_system(folder));
        let own = place.is_some_and(|place| place.program == self.config.pid);
        match place.map(|place| place.path) {
            Some("#/fd") if own => {
                let number = |fd: u64| Entry {
                    // Only a program that has the descriptor can use it.
                    node: folder,
                    kind: Kind::Link,
                    name: format!("{fd}").into_bytes(),
                };
                Ok(self.files.numbers().map(number).collect())
            }
            // As on Linux for the programs of another user.
            Some("#/fd") => Err(Errno::EACCES),
            Some("#/task") if own => {
                let mut numbers: Vec<u32> = self.all_threads().map(|t| t.number).collect();
                numbers.sort_unstable();
                let folder = |n: u32| numbered(node(self.config.pid, n, OF_THREAD), n);
                Ok(numbers.into_iter().filter_map(folder).collect())
            }
            _ => Ok(host.files().list(folder)?),
        }
    }

    fn system_text(&self, host: &mut impl Host, file: Node) -> Result<Vec<u8>, Errno> {
        let Place {
            program,
            thread,
            path,
            ..
        } = place(file).ok_or(Errno::ENOENT)?;
        let cpus = self.config.cpus.max(1);
        let uptime = host.now(Clock::Monotonic) / NANOSECONDS_PER_TICK;
        let seconds = |ticks: u64| format!("{}.{:02}", ticks / 100, ticks % 100);
        let release = self.config.release;
        let text = match path {
            "cpuinfo" => processors(cpus),
            "filesystems" => "nodev\tproc\n\ttfs\n".into(),
            // Not measured.
            "loadavg" => format!("0.00 0.00 0.00 1/1 {}\n", self.config.pid),
            "meminfo" => memory(crate::layout::seen_memory(
                self.config.memory_cap,
                host.memory(),
            )),
            // The same for all programs of a command.
            "#/net/dev" => crate::netlink::devices_text(host),
            "#/net/route" => crate::netlink::routes_text(host),
            "stat" => {
                let started = host.now(Clock::Real) / 1_000_000_000;
                let started = started.saturating_sub(uptime / 100);
                statistics(cpus, uptime, started)
            }
            "sys/fs/inotify/max_user_instances" => format!("{MOST_WATCHERS}\n"),
            "sys/fs/inotify/max_user_watches" => format!("{MOST_WATCHES}\n"),
            "sys/kernel/hostname" => "toren\n".into(),
            "sys/kernel/osrelease" => format!("{release}\n"),
            "sys/kernel/ostype" => "Linux\n".into(),
            "sys/kernel/pid_max" => "4194304\n".into(),
            "uptime" => {
                let idle = uptime.saturating_mul(cpus.into());
                format!("{} {}\n", seconds(uptime), seconds(idle))
            }
            "version" => format!("Linux version {release} (toren) #1 Toren OS\n"),
            _ => {
                let mut known = host.processes().known(program).ok_or(Errno::ESRCH)?;
                if program == self.config.pid && path == "#/cmdline" {
                    known.about.args = self.arguments_now(host);
                }
                if thread == 0 || program != self.config.pid {
                    return Ok(self.program_text(program, program, &known, path));
                }
                let of_thread = self.thread_with(thread).ok_or(Errno::ESRCH)?;
                known.about.name = short_name(of_thread);
                return Ok(self.program_text(program, thread, &known, path));
            }
        };
        Ok(text.into_bytes())
    }

    /// Of itself a program knows more than the others tell. `thread` is the one it is about.
    fn program_text(&self, program: u32, thread: u32, known: &Known, path: &str) -> Vec<u8> {
        let own = program == self.config.pid;
        let about = &known.about;
        let waits = |other: &Thread| {
            other.number == thread && other.call.as_ref().is_some_and(|call| call.waits)
        };
        let (state, state_name) = match known.ended {
            true => ('Z', "zombie"),
            false if known.stopped => ('T', "stopped"),
            false if own && !self.threads.values().any(|other| waits(other)) => ('R', "running"),
            false => ('S', "sleeping"),
        };
        let threads = if own { self.all_threads().count() } else { 1 };
        let size = self.memory.mappings().map(|mapping| {
            let range = mapping.range;
            range.end.saturating_sub(range.start)
        });
        let size: u64 = if own { size.sum() } else { 0 };
        let name = String::from_utf8_lossy(&about.name);
        let Known {
            parent,
            group,
            session,
            terminal,
            ..
        } = known;
        match path
            .strip_prefix(OF_THREAD)
            .map_or(path, |_| match split(path).1 {
                "comm" => "#/comm",
                "stat" => "#/stat",
                _ => "#/status",
            }) {
            "#/cmdline" if known.ended => Vec::new(),
            "#/cmdline" => about.args.clone(),
            "#/comm" => [&about.name, b"\n".as_slice()].concat(),
            "#/gid_map" if own => self.rights.map_text(Ids::Groups, self.config.user).into(),
            "#/uid_map" if own => self.rights.map_text(Ids::Users, self.config.user).into(),
            "#/setgroups" if own => self.rights.setgroups_text().into(),
            "#/maps" if own => self.maps().into_bytes(),
            "#/mounts" => MOUNTS.into(),
            // With the device numbers that `stat` gives.
            "#/mountinfo" => concat!(
                "1 1 0:1 / / rw,relatime - tfs toren rw\n",
                "2 1 0:6 / /proc rw,relatime - proc proc rw\n"
            )
            .into(),
            "#/stat" => {
                let started = about.started / NANOSECONDS_PER_TICK;
                // Processor time is not measured per program, nor is the memory of others known.
                format!(
                    "{thread} ({name}) {state} {parent} {group} {session} {terminal} -1 0 0 0 0 0 \
                     0 0 0 0 20 0 {threads} 0 {started} {size} {} {} 0 0 0 0 0 0 0 0 0 0 0 0 17 0 0 \
                     0 0 0 0 0 0 0 0 0 0 0 0\n",
                    size / 4096,
                    u64::MAX,
                )
                .into()
            }
            "#/statm" => format!("{0} {0} 0 0 0 {0} 0\n", size / 4096).into(),
            "#/status" => {
                let (user, size) = (self.config.user, size / 1024);
                format!(
                    "Name:\t{name}\nState:\t{state} ({state_name})\nTgid:\t{program}\nNgid:\t0\nPid:\t{thread}\n\
                     PPid:\t{parent}\nTracerPid:\t0\nUid:\t{user}\t{user}\t{user}\t{user}\n\
                     Gid:\t{user}\t{user}\t{user}\t{user}\nFDSize:\t64\nGroups:\t\n\
                     VmSize:\t{size:8} kB\nVmRSS:\t{size:8} kB\nThreads:\t{threads}\n",
                )
                .into()
            }
            _ => Vec::new(),
        }
    }

    /// Without the names of files, which the library does not keep.
    fn maps(&self) -> String {
        let mut text = String::new();
        let mut mappings: Vec<Mapping> = Vec::new();
        for mapping in self.memory.mappings() {
            // Whether pages are loaded yet does not show.
            if mapping.file.is_none()
                && let Some(last) = mappings.last_mut()
                && last.file.is_none()
                && last.range.end == mapping.range.start
                && last.prot == mapping.prot
            {
                last.range.end = mapping.range.end;
            } else {
                mappings.push(mapping);
            }
        }
        for mapping in mappings {
            let (start, end) = (mapping.range.start, mapping.range.end);
            let flag = |set: bool, flag: char| if set { flag } else { '-' };
            let prot = mapping.prot;
            let shared = if mapping.file.is_some() { 's' } else { 'p' };
            let (offset, node) = mapping.file.map_or((0, 0), |file| (file.offset, file.node));
            // Writing to a `String` does not fail.
            let _ = writeln!(
                text,
                "{start:08x}-{end:08x} {}{}{}{shared} {offset:08x} 00:{:02x} {node}",
                flag(prot.readable(), 'r'),
                flag(prot.writable(), 'w'),
                flag(prot.executable(), 'x'),
                u8::from(node != 0),
            );
        }
        text
    }
}

fn memory([total, free]: [u64; 2]) -> String {
    let (total, free) = (total / 1024, free / 1024);
    let mut text = String::new();
    for (name, value) in [
        ("MemTotal:", total),
        ("MemFree:", free),
        ("MemAvailable:", free),
        ("Buffers:", 0),
        ("Cached:", 0),
        ("SwapCached:", 0),
        ("SwapTotal:", 0),
        ("SwapFree:", 0),
        ("Shmem:", 0),
        ("Slab:", 0),
        ("SReclaimable:", 0),
    ] {
        let _ = writeln!(text, "{name:<15} {value:>8} kB");
    }
    text
}

/// `uptime` in ticks and `started` in seconds since 1970. How busy the processors are is not known here, so all
/// time counts as idle.
fn statistics(cpus: u32, uptime: u64, started: u64) -> String {
    let all = uptime.saturating_mul(cpus.into());
    let mut text = format!("cpu  0 0 0 {all} 0 0 0 0 0 0\n");
    for cpu in 0..cpus {
        let _ = writeln!(text, "cpu{cpu} 0 0 0 {uptime} 0 0 0 0 0 0");
    }
    let _ = write!(
        text,
        "intr 0\nctxt 0\nbtime {started}\nprocesses 0\nprocs_running 1\nprocs_blocked 0\n"
    );
    text
}

fn processors(cpus: u32) -> String {
    let description = describe_processor();
    (0..cpus)
        .map(|cpu| format!("processor\t: {cpu}\n{description}\n"))
        .collect()
}

/// What the processor says about itself (`cpuid`), in the words of Linux. AVX only where the system has
/// turned it on.
#[cfg(target_arch = "x86_64")]
fn describe_processor() -> String {
    use core::arch::x86_64::{__cpuid, __cpuid_count};
    let text = |registers: &[u32]| {
        let bytes: Vec<u8> = registers.iter().flat_map(|r| r.to_le_bytes()).collect();
        let text = String::from_utf8_lossy(&bytes);
        String::from(text.trim_matches(['\0', ' ']))
    };
    let vendor = __cpuid(0);
    let one = __cpuid(1);
    let family = one.eax >> 8 & 0xF;
    let model = one.eax >> 4 & 0xF;
    let (family, model) = match family {
        6 => (family, model | one.eax >> 12 & 0xF0),
        15 => (
            (one.eax >> 20 & 0xFF).saturating_add(15),
            model | one.eax >> 12 & 0xF0,
        ),
        _ => (family, model),
    };
    let name: Vec<u32> = if __cpuid(0x8000_0000).eax >= 0x8000_0004 {
        (0x8000_0002..=0x8000_0004)
            .map(__cpuid)
            .flat_map(|part| [part.eax, part.ebx, part.ecx, part.edx])
            .collect()
    } else {
        Vec::new()
    };
    let low = [
        (0, "fpu"),
        (4, "tsc"),
        (5, "msr"),
        (8, "cx8"),
        (15, "cmov"),
        (19, "clflush"),
        (23, "mmx"),
        (24, "fxsr"),
        (25, "sse"),
        (26, "sse2"),
        (28, "ht"),
    ];
    let high = [
        (0, "pni"),
        (1, "pclmulqdq"),
        (9, "ssse3"),
        (13, "cx16"),
        (19, "sse4_1"),
        (20, "sse4_2"),
        (22, "movbe"),
        (23, "popcnt"),
        (25, "aes"),
        (30, "rdrand"),
    ];
    // With the registers of AVX, which OSXSAVE stands for.
    let avx = [(12, "fma"), (26, "xsave"), (28, "avx"), (29, "f16c")];
    let wide = [(5, "avx2")];
    let more = [
        (3, "bmi1"),
        (8, "bmi2"),
        (9, "erms"),
        (18, "rdseed"),
        (19, "adx"),
        (29, "sha_ni"),
    ];
    let wide_keys = [(9, "vaes"), (10, "vpclmulqdq")];
    let amd = [(0, "lahf_lm"), (5, "abm"), (8, "3dnowprefetch")];
    let seven = if vendor.eax >= 7 {
        let seven = __cpuid_count(7, 0);
        [seven.ebx, seven.ecx]
    } else {
        [0; 2]
    };
    let vectors = |register: u32| if one.ecx >> 27 & 1 != 0 { register } else { 0 };
    let extended = __cpuid(0x8000_0000).eax >= 0x8000_0001;
    let extended = if extended {
        __cpuid(0x8000_0001).ecx
    } else {
        0
    };
    let flags = |register: u32, names: &[(u32, &'static str)]| {
        let names = names.iter().filter(|(bit, _)| register >> bit & 1 != 0);
        names.map(|(_, name)| *name).collect::<Vec<_>>()
    };
    let flags = [
        flags(one.edx, &low),
        flags(one.ecx, &high),
        flags(vectors(one.ecx), &avx),
        flags(vectors(seven[0]), &wide),
        flags(seven[0], &more),
        flags(vectors(seven[1]), &wide_keys),
        flags(extended, &amd),
    ]
    .concat();
    format!(
        "vendor_id\t: {}\ncpu family\t: {family}\nmodel\t\t: {model}\nmodel name\t: {}\n\
         stepping\t: {}\nflags\t\t: {} lm\n",
        text(&[vendor.ebx, vendor.edx, vendor.ecx]),
        text(&name),
        one.eax & 0xF,
        flags.join(" "),
    )
}

#[cfg(not(target_arch = "x86_64"))]
fn describe_processor() -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_calls::tests::{DATA, start};
    use crate::host::testing::{self, TestHost};
    use crate::layout::{SYSINFO_SIZE, u64_at};
    use crate::process::{Outcome, Registers};
    use core::mem::offset_of;
    use linux_raw_sys::general as nr;
    use linux_raw_sys::system::sysinfo as sysinfo_raw;

    /// The total that `/proc/meminfo` reports to `p`, in bytes, read through the real file path.
    fn meminfo_total(p: &Process, host: &mut TestHost) -> u64 {
        let file = node(p.config.pid, 0, "meminfo").expect("a meminfo node");
        let text = String::from_utf8(p.system_text(host, file).expect("meminfo text")).unwrap();
        let line = text.lines().find(|l| l.starts_with("MemTotal:")).unwrap();
        let kb: u64 = line
            .trim_end_matches(" kB")
            .rsplit(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        kb * 1024
    }

    /// The total that the `sysinfo` call reports to `p`, in bytes, read through the real syscall.
    fn sysinfo_total(p: &mut Process, host: &mut TestHost) -> u64 {
        let mut registers = Registers {
            rax: nr::__NR_sysinfo.into(),
            rdi: DATA,
            ..Registers::default()
        };
        assert_eq!(testing::syscall(p, host, &mut registers), Outcome::Continue);
        let mut info = [0u8; SYSINFO_SIZE];
        p.memory()
            .read(host, DATA, &mut info)
            .expect("read sysinfo back");
        u64_at(&info, offset_of!(sysinfo_raw, totalram)).unwrap()
    }

    #[test]
    fn a_memory_cap_reaches_both_proc_meminfo_and_sysinfo() {
        let mut host = TestHost::default();
        let real = host.memory()[0];
        // A cap below the host's real memory, so it bites and the reported total must differ from real.
        let cap = 512 << 20;
        assert!(
            cap < real,
            "the cap must be below the host's real memory to bite"
        );

        let mut p = start(&mut host);
        p.config.memory_cap = Some(cap);

        // Both the file and the call report the capped total, not the host's real memory. This fails if
        // either call site reads host.memory() directly again.
        assert_eq!(meminfo_total(&p, &mut host), cap);
        assert_eq!(sysinfo_total(&mut p, &mut host), cap);

        // A child after fork keeps the setting, end to end.
        let mut registers = Registers::default();
        let child = p.child(&mut host, p.config.pid + 1, &mut registers);
        // `/proc` shows a copy as its parent, but it has started nothing itself.
        assert_eq!(p.arguments(), Some(&p.args[..]));
        assert_eq!((child.arguments(), &child.args), (None, &p.args));
        assert_eq!(child.config.memory_cap, Some(cap));
        assert_eq!(meminfo_total(&child, &mut host), cap);

        // A cap above the real memory never raises it: the true size still shows. (Fresh host, since a
        // program maps its pages into the host and two cannot share one test host.)
        let mut big = TestHost::default();
        let mut under = start(&mut big);
        under.config.memory_cap = Some(real + (1 << 30));
        assert_eq!(meminfo_total(&under, &mut big), real);
        assert_eq!(sysinfo_total(&mut under, &mut big), real);

        // Without the cap, the real memory shows through unchanged.
        let mut bare = TestHost::default();
        let mut plain = start(&mut bare);
        assert_eq!(meminfo_total(&plain, &mut bare), real);
        assert_eq!(sysinfo_total(&mut plain, &mut bare), real);
    }
}
