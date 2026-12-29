// SPDX-License-Identifier: MIT OR Apache-2.0

//! The group's side of what the host itself answers for ([`Server`]): the window server, with the crate `linux/wayland`,
//! and the bus, with `linux/bus`. Programs connect to it and can send it files.

use super::group::{Group, HasOpenFiles, Touched};
use super::memory::{Memory, is_in_memory};
use crate::files::{Hold, Object, Open};
use crate::{
    Address, Connection, End, Flow, HostError, Listener, Node, Passed, Peer, Pipes, Server,
};
use alloc::vec::Vec;
use linux_raw_sys::general::{F_SEAL_GROW, F_SEAL_SEAL, F_SEAL_SHRINK, F_SEAL_WRITE};

/// The most connections to a server at a time, with those that wait.
const MAX_PROGRAMS: usize = 32;

#[derive(Default)]
pub struct Servers {
    listeners: Vec<(Server, Listener)>,
    programs: Vec<Known>,
}

struct Known {
    server: Server,
    connection: Connection,
    /// The pipes' counts of changes when [`Group::has_news`] looked.
    seen: (u64, u64),
    /// There was no room for all that the server sent last: it waits for the program to read.
    is_full: bool,
}

/// A connection of a program to a server. Give it back with [`Group::disconnect`].
#[derive(Debug)]
pub struct Served(Connection);

impl Served {
    /// The number of the program that connected.
    pub fn program(&self) -> u32 {
        self.0.peer.program
    }
}

/// An open file of a program that a server has. It is held until [`Group::release_sent_file`].
#[derive(Debug)]
pub enum SentFile {
    /// With pictures, for example.
    Memory(Node),
    /// The end of a pipe that is written to, to be passed on to another program.
    Writer(Passed),
}

/// What a program sent.
#[derive(Debug)]
pub enum FromProgram {
    Nothing,
    /// So many bytes, and the files that came with the first one. `None` is one of another kind.
    Data(usize, Vec<Option<SentFile>>),
    /// It has closed the connection.
    End,
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// Programs can connect from now on.
    pub fn serve(&mut self, server: Server) -> Result<(), HostError> {
        let listener = self.pipes.bind(Address::Server(server), Flow::Bytes)?;
        self.pipes
            .listen(listener, MAX_PROGRAMS as u32, Peer::default());
        self.servers.listeners.push((server, listener));
        Ok(())
    }

    /// Whether a program did something that matters to the server since the last call.
    pub fn has_news(&mut self, server: Server) -> bool {
        let listener = self.listener_of(server);
        let pipes = &mut self.pipes;
        let mut news = listener.is_some_and(|listener| pipes.listener(listener).waiting > 0);
        let programs = self.servers.programs.iter_mut();
        for known in programs.filter(|known| known.server == server) {
            let now = (
                pipes.state(known.connection.receive).reader_changes,
                pipes.state(known.connection.send).writer_changes,
            );
            // That a program reads matters only then, and it does so after each answer.
            news |= now.0 != known.seen.0 || known.is_full && now.1 != known.seen.1;
            known.seen = now;
        }
        news
    }

    fn listener_of(&self, server: Server) -> Option<Listener> {
        let mut listeners = self.servers.listeners.iter();
        let found = listeners.find(|(known, _)| *known == server);
        found.map(|(_, listener)| *listener)
    }

    /// The next program that connects to `server`.
    pub fn accept_for(&mut self, server: Server) -> Option<Served> {
        let listener = self.listener_of(server)?;
        let programs = self.servers.programs.iter();
        if programs.filter(|known| known.server == server).count() >= MAX_PROGRAMS {
            return None;
        }
        let connection = self.pipes.accept(listener)?;
        self.touched.push(Touched::Anything);
        self.servers.programs.push(Known {
            server,
            connection: connection.clone(),
            seen: (0, 0),
            is_full: false,
        });
        Some(Served(connection))
    }

    pub fn receive_from(&mut self, program: &Served, buf: &mut [u8]) -> FromProgram {
        self.receive_noting(program, buf, |_| {})
    }

    /// As [`Self::receive_from`]. `note` hears of every file that came, in their order: which file or folder of the disk it is, if it is one.
    pub fn receive_noting(
        &mut self,
        program: &Served,
        buf: &mut [u8],
        mut note: impl FnMut(Option<Node>),
    ) -> FromProgram {
        let received = match self.pipes.read(program.0.receive, buf) {
            Ok(None) => return FromProgram::Nothing,
            Ok(Some(received)) if received.bytes > 0 => received,
            _ => return FromProgram::End,
        };
        self.touched.push(Touched::Pipe(program.0.receive));
        if !received.passed.is_empty() {
            self.touched.push(Touched::Anything);
        }
        let mut files = Vec::new();
        for passed in received.passed {
            let node = match &passed.0.object {
                Object::File(node) => Some(*node),
                Object::Folder(folder) => Some(folder.node()),
                _ => None,
            };
            note(node.filter(|node| !is_in_memory(*node)));
            let file = match &passed.0.object {
                Object::File(node) if is_in_memory(*node) => {
                    // Only the file itself is of use here.
                    self.release(Hold::Open(passed.0.shared));
                    Some(SentFile::Memory(*node))
                }
                Object::Pipe(_, End::Write) => Some(SentFile::Writer(passed)),
                _ => {
                    let holds: Vec<Hold> = passed.0.holds().collect();
                    holds.into_iter().for_each(|hold| self.release(hold));
                    None
                }
            };
            files.push(file);
        }
        self.release_lost();
        FromProgram::Data(received.bytes, files)
    }

    /// How many bytes were taken, 0 without room. `Broken` if the program does not read any more. The files go with
    /// the first byte, those in memory for reading only, and the caller keeps them too.
    pub fn send_to(
        &mut self,
        program: &Served,
        data: &[u8],
        files: &[&SentFile],
    ) -> Result<usize, HostError> {
        if data.is_empty() {
            return Ok(0);
        }
        let mut passed = Vec::new();
        for file in files {
            passed.push(Passed(match file {
                SentFile::Memory(node) => {
                    self.memories.hold(*node);
                    Open {
                        object: Object::File(*node),
                        flags: 0,
                        shared: self.files.open_files().open(0, None),
                        listing: None,
                        path: Vec::new(),
                    }
                }
                SentFile::Writer(Passed(open)) => {
                    self.files.hold_open(open.shared);
                    if let Object::Pipe(pipe, end) = open.object {
                        self.pipes.hold(pipe, end);
                    }
                    open.clone()
                }
            }));
        }
        let holds: Vec<Hold> = passed.iter().flat_map(|passed| passed.0.holds()).collect();
        let sent = self.pipes.write(program.0.send, data, &mut passed);
        if !matches!(sent, Ok(Some(_))) {
            holds.into_iter().for_each(|hold| self.release(hold));
        }
        self.touched.push(Touched::Pipe(program.0.send));
        let len = sent?.unwrap_or(0);
        let mut programs = self.servers.programs.iter_mut();
        if let Some(known) = programs.find(|known| known.connection == program.0) {
            known.is_full = len < data.len();
        }
        Ok(len)
    }

    /// A file in memory with this in it, which nobody can change. Held until
    /// [`Group::release_sent_file`].
    pub fn create_window_file(&mut self, data: &[u8]) -> Result<SentFile, HostError> {
        let file = self.memories().create(None, 0o400, 0, 0);
        let seals = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
        let written = match self.memories.write(file, 0, data) {
            Ok(n) if n == data.len() => self.memories.add_seals(file, seals),
            Ok(_) => Err(HostError::NoMemory),
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            self.memories.release(file);
            return Err(e);
        }
        Ok(SentFile::Memory(file))
    }

    pub fn disconnect(&mut self, program: Served) {
        let Served(connection) = program;
        let programs = &mut self.servers.programs;
        programs.retain(|known| known.connection != connection);
        self.touched.push(Touched::Anything);
        self.release(Hold::End(connection.receive, End::Read));
        self.release(Hold::End(connection.send, End::Write));
        self.release_lost();
    }

    /// Memory of a file that came from a program, to read: as [`Group::map_memory`]. `TooLarge` if the file is
    /// not `at + len` bytes long.
    pub fn map_sent_file(
        &mut self,
        file: &SentFile,
        at: u64,
        len: u64,
    ) -> Result<(u64, u64, &mut M), HostError> {
        let SentFile::Memory(file) = *file else {
            return Err(HostError::NotSupported);
        };
        let size = self.memories.metadata(file)?.size;
        if at.checked_add(len).is_none_or(|end| end > size) {
            return Err(HostError::TooLarge);
        }
        self.memories().map(file, at, len, false)
    }

    pub fn release_sent_file(&mut self, file: SentFile) {
        match file {
            SentFile::Memory(node) => self.release(Hold::Node(node)),
            SentFile::Writer(Passed(open)) => {
                open.holds().for_each(|hold| self.release(hold));
                self.touched.push(Touched::Anything);
                self.release_lost();
            }
        }
    }
}
