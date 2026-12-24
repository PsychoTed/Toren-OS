// SPDX-License-Identifier: MIT OR Apache-2.0

//! `/proc`: what programs read to find out about the system and about each other (`proc(5)`).
//!
//! The group of programs ([`shared`](crate::shared)) has the folders, since only it knows which programs there are.
//! What a file says is written by the library of the program that reads it, when it reads.

use crate::ram::ProgramTable;
use crate::{
    Clock, Entry, Errno, Files, Host, HostError, Kind, Metadata, Node, Process, Processes,
};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Marks a node of `/proc`. The number of the program follows, and the index in [`PLACES`].
const MARK: Node = 1 << 62;
const NAME: &[u8] = b"proc";

/// All that there is, with `#` for the number of a program.
const PLACES: &[(&str, Kind)] = &[
    ("", Kind::Folder),
    ("cpuinfo", Kind::File),
    ("filesystems", Kind::File),
    ("loadavg", Kind::File),
    ("meminfo", Kind::File),
    ("mounts", Kind::Link),
    ("self", Kind::Link),
    ("stat", Kind::File),
    ("sys", Kind::Folder),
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
    ("#/maps", Kind::File),
    ("#/mountinfo", Kind::File),
    ("#/mounts", Kind::File),
    ("#/stat", Kind::File),
    ("#/statm", Kind::File),
    ("#/status", Kind::File),
];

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

/// The program that a node is about, and its place.
fn place(node: Node) -> Option<(u32, &'static str, Kind)> {
    let (path, kind) = PLACES.get(usize::from(node as u8))?;
    Some(((node >> 8) as u32, *path, *kind))
}

fn node(program: u32, path: &str) -> Option<Node> {
    let index = PLACES.iter().position(|(place, _)| *place == path)?;
    let program = if path.starts_with('#') { program } else { 0 };
    Some(MARK | u64::from(program) << 8 | index as u64)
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

fn existing(programs: &ProgramTable, node: Node) -> Result<(u32, &'static str, Kind), HostError> {
    let (program, path, kind) = place(node).ok_or(HostError::NotFound)?;
    if path.starts_with('#') && !programs.exists(program) {
        return Err(HostError::NotFound);
    }
    Ok((program, path, kind))
}

pub fn lookup(programs: &ProgramTable, folder: Node, name: &[u8]) -> Result<Node, HostError> {
    let (program, folder, kind) = existing(programs, folder)?;
    if kind != Kind::Folder {
        return Err(HostError::NotFolder);
    }
    if folder.is_empty()
        && let Some(program) = number(name)
    {
        return Some(program)
            .filter(|program| programs.exists(*program))
            .and_then(|program| node(program, "#"))
            .ok_or(HostError::NotFound);
    }
    let name = core::str::from_utf8(name).map_err(|_| HostError::NotFound)?;
    let found = PLACES
        .iter()
        .find(|(path, _)| *path != "#" && !path.is_empty() && split(path) == (folder, name));
    found
        .and_then(|(path, _)| node(program, path))
        .ok_or(HostError::NotFound)
}

pub fn metadata(programs: &ProgramTable, node: Node) -> Result<Metadata, HostError> {
    let (_, _, kind) = existing(programs, node)?;
    Ok(Metadata {
        kind,
        // As on Linux: nobody knows it before reading.
        size: 0,
        permissions: match kind {
            Kind::Folder => 0o555,
            Kind::Link => 0o777,
            Kind::File | Kind::Socket => 0o444,
        },
        links: if kind == Kind::Folder { 2 } else { 1 },
        modified: 0,
    })
}

pub fn list(programs: &ProgramTable, folder: Node) -> Result<Vec<Entry>, HostError> {
    let (program, folder, kind) = existing(programs, folder)?;
    if kind != Kind::Folder {
        return Err(HostError::NotFolder);
    }
    let entry = |program, path: &str, kind, name: String| {
        node(program, path).map(|node| Entry {
            node,
            kind,
            name: name.into_bytes(),
        })
    };
    let inside = PLACES
        .iter()
        .filter(|(path, _)| *path != "#" && !path.is_empty() && split(path).0 == folder);
    let mut entries: Vec<Entry> = inside
        .filter_map(|(path, kind)| entry(program, path, *kind, split(path).1.into()))
        .collect();
    if folder.is_empty() {
        let programs = programs.numbers();
        entries.extend(
            programs.filter_map(|program| entry(program, "#", Kind::Folder, format!("{program}"))),
        );
    }
    Ok(entries)
}

/// `asking` is the program that follows the link.
pub fn read_link(programs: &ProgramTable, asking: u32, link: Node) -> Result<Vec<u8>, HostError> {
    match existing(programs, link)? {
        (_, "self", _) => Ok(format!("{asking}").into_bytes()),
        (_, "mounts", _) => Ok(b"self/mounts".into()),
        // An ended program has none.
        (program, "#/exe", _) => match programs.about(program) {
            Some(about) if !about.path.is_empty() => Ok(about.path.clone()),
            _ => Err(HostError::NotFound),
        },
        _ => Err(HostError::BadName),
    }
}

impl Process {
    /// Tell the other programs what this one is, after it has started or changed its name.
    pub(crate) fn introduce(&self, host: &mut impl Host) {
        let first = self.threads.get(&self.config.pid).unwrap_or(&self.thread);
        let name = first.name.split(|byte| *byte == 0).next();
        host.processes().introduce(&About {
            name: name.unwrap_or_default().into(),
            path: self.name.clone(),
            args: self.args.clone(),
            started: self.started,
        });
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

    /// What is in the folder `fd` of this program, or in any other.
    pub(crate) fn list_node(
        &self,
        host: &mut impl Host,
        folder: Node,
    ) -> Result<Vec<Entry>, Errno> {
        match place(folder).filter(|_| is_system(folder)) {
            Some((program, "#/fd", _)) if program == self.config.pid => {
                let number = |fd: u64| Entry {
                    // Only a program that has the descriptor can use it.
                    node: folder,
                    kind: Kind::Link,
                    name: format!("{fd}").into_bytes(),
                };
                Ok(self.files.numbers().map(number).collect())
            }
            // As on Linux for the programs of another user.
            Some((_, "#/fd", _)) => Err(Errno::EACCES),
            _ => Ok(host.files().list(folder)?),
        }
    }

    fn system_text(&self, host: &mut impl Host, file: Node) -> Result<Vec<u8>, Errno> {
        let (program, path, _) = place(file).ok_or(Errno::ENOENT)?;
        let cpus = self.config.cpus.max(1);
        let uptime = host.now(Clock::Monotonic) / NANOSECONDS_PER_TICK;
        let seconds = |ticks: u64| format!("{}.{:02}", ticks / 100, ticks % 100);
        let release = self.config.release;
        let text = match path {
            "cpuinfo" => processors(cpus),
            "filesystems" => "nodev\tproc\n\ttfs\n".into(),
            // Not measured.
            "loadavg" => format!("0.00 0.00 0.00 1/1 {}\n", self.config.pid),
            "meminfo" => memory(host.memory()),
            "stat" => {
                let started = host.now(Clock::Real) / 1_000_000_000;
                let started = started.saturating_sub(uptime / 100);
                statistics(cpus, uptime, started)
            }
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
                let known = host.processes().known(program).ok_or(Errno::ESRCH)?;
                return Ok(self.program_text(program, &known, path));
            }
        };
        Ok(text.into_bytes())
    }

    /// Of itself a program knows more than the others tell.
    fn program_text(&self, program: u32, known: &Known, path: &str) -> Vec<u8> {
        let own = program == self.config.pid;
        let about = &known.about;
        let (state, state_name) = match known.ended {
            true => ('Z', "zombie"),
            false if known.stopped => ('T', "stopped"),
            false if own => ('R', "running"),
            false => ('S', "sleeping"),
        };
        let threads = if own {
            self.threads.len().saturating_add(1)
        } else {
            1
        };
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
        match path {
            "#/cmdline" if known.ended => Vec::new(),
            "#/cmdline" => about.args.clone(),
            "#/comm" => [&about.name, b"\n".as_slice()].concat(),
            "#/maps" if own => self.maps().into_bytes(),
            "#/mounts" => "toren / tfs rw,relatime 0 0\nproc /proc proc rw,relatime 0 0\n".into(),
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
                    "{program} ({name}) {state} {parent} {group} {session} {terminal} -1 0 0 0 0 0 \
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
                    "Name:\t{name}\nState:\t{state} ({state_name})\nTgid:\t{program}\nPid:\t{program}\n\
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
        for mapping in self.memory.mappings() {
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

/// What the processor says about itself (`cpuid`), in the words of Linux. Nothing about AVX, which Toren does
/// not switch on.
#[cfg(target_arch = "x86_64")]
fn describe_processor() -> String {
    use core::arch::x86_64::__cpuid;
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
    let flags = |register: u32, names: &[(u32, &'static str)]| {
        let names = names.iter().filter(|(bit, _)| register >> bit & 1 != 0);
        names.map(|(_, name)| *name).collect::<Vec<_>>()
    };
    let flags = [flags(one.edx, &low), flags(one.ecx, &high)].concat();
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
