// SPDX-License-Identifier: MIT OR Apache-2.0
//! The first program in the graphics guest (ADR-0071): it stands between Toren's pipe `graphics` and the render processes, one for
//! each connection (docs/DRIVER_VM.md, "How a program's drawing reaches the guest"). The messages are `user/graphics-link.rs`.
//!
//! It alone can open Toren's memory (`/dev/toren-area`). A render process gets descriptors for its own program's areas and nothing else, and
//! cannot reach the others' (`cell.rs`).
//!
//! Console lines for the host: `driver-vm: graphics ready`, and what goes wrong. When this program ends, the guest does.

mod cell;
#[path = "../../../../user/graphics-link.rs"]
#[allow(dead_code)] // Toren's side
mod link;
mod renderer;
mod system;

use cell::Users;
use link::{FromGuest, Head, ToGuest};
use renderer::Context;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, thread};

const SERVER: &str = "/usr/bin/virgl_render_server";
/// What the renderer can do, written when the RAM disk was made (`capset.c`).
const CAPSET: &str = "/etc/venus.capset";
/// The memory is looked at this often while a program draws.
const LOOK: Duration = Duration::from_millis(50);
const LOOK_IDLE: Duration = Duration::from_secs(2);
/// A smaller change is not told.
const WORTH: u64 = 4 << 20;
/// How much is read from Toren before the rest gets its turn.
const BURST: usize = 64 * 1024;

/// Toren's end of the pipe.
struct Pipe {
    port: fs::File,
    from: Vec<u8>,
    to: VecDeque<u8>,
}

impl Pipe {
    /// Waits for the port, which Linux finds after this program has started.
    fn open() -> io::Result<Self> {
        let named = |port: &fs::DirEntry| {
            fs::read_to_string(port.path().join("name")).is_ok_and(|name| name.trim() == "graphics")
        };
        let port = loop {
            let ports = fs::read_dir("/sys/class/virtio-ports").ok();
            let port = ports.and_then(|ports| ports.filter_map(Result::ok).find(named));
            if let Some(port) = port {
                break Path::new("/dev").join(port.file_name());
            }
            thread::sleep(Duration::from_millis(20));
        };
        let port = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(port)?;
        Ok(Self {
            port,
            from: Vec::new(),
            to: VecDeque::new(),
        })
    }

    fn fill(&mut self) -> io::Result<()> {
        let mut buffer = [0; 4096];
        while self.from.len() < BURST {
            match self.port.read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::ConnectionAborted.into()),
                Ok(length) => self.from.extend(&buffer[..length]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// The first whole message from `at` on, what follows it, and where the next one begins.
    fn message(&self, at: usize) -> io::Result<Option<(ToGuest, &[u8], usize)>> {
        let Some((head, rest)) = self.from[at..].split_first_chunk::<{ Head::SIZE }>() else {
            return Ok(None);
        };
        let message = ToGuest::decode(head).ok_or(io::ErrorKind::InvalidData)?;
        let end = at + Head::SIZE + message.more();
        Ok(rest.get(..message.more()).map(|more| (message, more, end)))
    }

    fn say(&mut self, message: FromGuest) {
        self.to.extend(message.encode());
    }

    fn flush(&mut self) -> io::Result<()> {
        while !self.to.is_empty() {
            match self.port.write(self.to.as_slices().0) {
                Ok(length) => drop(self.to.drain(..length)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

struct Connection {
    /// `None` when it has ended by itself or has been killed.
    context: Option<Context>,
    /// Those that something in the guest still uses.
    areas: HashSet<u32>,
    ending: bool,
}

struct Painter {
    pipe: Pipe,
    users: Users,
    memory: fs::File,
    connections: HashMap<u32, Connection>,
    looked: Instant,
    /// All its memory and what was available, as Toren was last told.
    told: (u64, u64),
}

impl Painter {
    fn lose(pipe: &mut Pipe, number: u32, connection: &mut Connection) {
        if connection.context.take().is_some() {
            println!("driver-vm: render process {number} has ended");
            pipe.say(FromGuest::Lost { connection: number });
        }
    }

    /// Toren sends nothing that makes no sense, so then this guest is of no more use.
    fn obey(&mut self, message: ToGuest, commands: &[u8]) -> io::Result<()> {
        let bad = io::ErrorKind::InvalidData;
        match message {
            ToGuest::Begin { connection } => {
                let context = Context::start(SERVER, self.users.next()?);
                if let Err(error) = &context {
                    println!("driver-vm: no render process {connection}: {error}");
                    self.pipe.say(FromGuest::Lost { connection });
                }
                let new = Connection {
                    context: context.ok(),
                    areas: HashSet::new(),
                    ending: false,
                };
                if self.connections.insert(connection, new).is_some() {
                    return Err(bad.into());
                }
            }
            ToGuest::End { connection } => {
                let place = self.connections.get_mut(&connection).ok_or(bad)?;
                (place.context, place.ending) = (None, true);
                self.finish(connection);
            }
            ToGuest::Area {
                connection,
                number,
                card,
                start,
                size,
            } => {
                let place = self.connections.get_mut(&connection).ok_or(bad)?;
                if !place.areas.insert(number) {
                    return Err(bad.into());
                }
                let name = u64::from(connection) << 32 | u64::from(number);
                // Opened also when the process is gone, so that it is told as dropped like any other.
                let memory = system::area(&self.memory, start, size, name)?;
                if let Some(context) = &mut place.context {
                    context.import(number, card, size, memory);
                }
            }
            ToGuest::Drop { connection, number } => {
                let place = self.connections.get_mut(&connection).ok_or(bad)?;
                if let Some(context) = &mut place.context {
                    context.drop_resource(number);
                }
            }
            ToGuest::Submit {
                connection,
                timeline,
                fence,
                ..
            } => {
                let place = self.connections.get_mut(&connection).ok_or(bad)?;
                if let Some(context) = &mut place.context
                    && !context.submit(commands, timeline, fence)
                {
                    return Err(bad.into());
                }
            }
        }
        Ok(())
    }

    /// Tells that a connection is over, once nothing uses its memory.
    fn finish(&mut self, number: u32) {
        let over = |connection: &Connection| connection.ending && connection.areas.is_empty();
        if self.connections.get(&number).is_some_and(over) {
            self.connections.remove(&number);
            self.pipe.say(FromGuest::Ended { connection: number });
        }
    }

    /// Areas that nobody has any more.
    fn dropped(&mut self) -> io::Result<()> {
        let mut name = [0; 8];
        loop {
            match self.memory.read(&mut name) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
            }
            let name = u64::from_le_bytes(name);
            let (connection, number) = ((name >> 32) as u32, name as u32);
            if let Some(place) = self.connections.get_mut(&connection) {
                place.areas.remove(&number);
                self.pipe.say(FromGuest::Dropped { connection, number });
                self.finish(connection);
            }
        }
    }

    /// Toren gives and takes memory after what this says.
    fn tell_memory(&mut self) -> io::Result<()> {
        self.looked = Instant::now();
        let all = fs::read_to_string("/proc/meminfo")?;
        let bytes = |name: &str| {
            let mut lines = all.lines();
            let value = lines.find_map(|line| line.strip_prefix(name)?.strip_suffix("kB"));
            value?.trim().parse::<u64>().ok().map(|value| value * 1024)
        };
        let values = bytes("MemTotal:").zip(bytes("MemAvailable:"));
        let (total, available) = values.ok_or(io::ErrorKind::InvalidData)?;
        if total != self.told.0 || available.abs_diff(self.told.1) >= WORTH {
            self.told = (total, available);
            self.pipe.say(FromGuest::Memory { total, available });
        }
        Ok(())
    }

    fn run(&mut self) -> io::Result<()> {
        loop {
            let entry = |fd: RawFd, more: bool| libc::pollfd {
                fd,
                events: libc::POLLIN | if more { libc::POLLOUT } else { 0 },
                revents: 0,
            };
            let mut files = vec![
                entry(self.pipe.port.as_raw_fd(), !self.pipe.to.is_empty()),
                entry(self.memory.as_raw_fd(), false),
            ];
            let mut numbers = Vec::new();
            for (&number, connection) in &self.connections {
                if let Some(context) = &connection.context {
                    numbers.push(number);
                    files.push(entry(context.event.as_raw_fd(), false));
                    files.push(entry(context.socket.as_raw_fd(), context.is_behind()));
                    files.push(entry(context.server.as_raw_fd(), false));
                }
            }
            let often = if self.connections.is_empty() {
                LOOK_IDLE
            } else {
                LOOK
            };
            system::wait(&mut files, often)?;
            if self.looked.elapsed() >= LOOK {
                self.tell_memory()?;
            }
            cell::reap();
            for (number, files) in numbers.into_iter().zip(files[2..].as_chunks::<3>().0) {
                let Some(connection) = self.connections.get_mut(&number) else {
                    continue;
                };
                if files[0].revents != 0
                    && let Some(context) = &mut connection.context
                {
                    context.passed(|timeline, fence| {
                        self.pipe.say(FromGuest::Done {
                            connection: number,
                            timeline,
                            fence,
                        });
                    });
                }
                // Neither the render process nor its server says anything here: this is their end.
                if (files[1].revents | files[2].revents) & !libc::POLLOUT != 0 {
                    Self::lose(&mut self.pipe, number, connection);
                }
            }
            if files[0].revents & !libc::POLLOUT != 0 {
                self.pipe.fill()?;
                let mut at = 0;
                while let Some((message, commands, next)) = self.pipe.message(at)? {
                    let commands = commands.to_vec();
                    self.obey(message, &commands)?;
                    at = next;
                }
                self.pipe.from.drain(..at);
            }
            for (&number, connection) in &mut self.connections {
                if connection
                    .context
                    .as_mut()
                    .is_some_and(|c| c.flush().is_err())
                {
                    Self::lose(&mut self.pipe, number, connection);
                }
            }
            self.dropped()?;
            self.pipe.flush()?;
        }
    }
}

/// Lets the render processes use the card.
fn give_card() -> io::Result<()> {
    let Ok(units) = fs::read_dir("/dev/dri") else {
        return Ok(());
    };
    for unit in units.filter_map(Result::ok) {
        if unit.file_name().to_string_lossy().starts_with("renderD") {
            chown(unit.path(), Some(0), Some(cell::CARD))?;
            fs::set_permissions(unit.path(), fs::Permissions::from_mode(0o660))?;
        }
    }
    Ok(())
}

fn start() -> io::Result<Painter> {
    if Path::new("/system.erofs").exists() {
        system::open_image(c"/system.erofs", c"/usr")?;
    }
    let capset = fs::read(CAPSET)?;
    let memory = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/toren-area")?;
    give_card()?;
    // Linux's own messages can tell where things lie in its memory.
    fs::set_permissions("/dev/kmsg", fs::Permissions::from_mode(0o600))?;
    let mut pipe = Pipe::open()?;
    let length = u32::try_from(capset.len()).unwrap_or(u32::MAX);
    if capset.len() > link::MORE_MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    pipe.say(FromGuest::Ready { length });
    pipe.to.extend(capset);
    pipe.flush()?;
    println!("driver-vm: graphics ready");
    let mut painter = Painter {
        pipe,
        users: Users::new(),
        memory,
        connections: HashMap::new(),
        looked: Instant::now(),
        told: (0, 0),
    };
    painter.tell_memory()?;
    painter.pipe.flush()?;
    Ok(painter)
}

fn main() {
    for (kind, at, options) in [
        // A user sees its own processes only.
        (c"proc", c"/proc", c"hidepid=2"),
        (c"sysfs", c"/sys", c""),
        (c"devtmpfs", c"/dev", c""),
        // Render processes keep nothing here, so they cannot leave each other anything.
        (c"tmpfs", c"/tmp", c"mode=755"),
    ] {
        system::mount(kind, at, options);
    }
    println!("driver-vm: started");
    if let Err(error) = start().and_then(|mut painter| painter.run()) {
        println!("driver-vm: FAIL graphics: {error}");
    }
}
