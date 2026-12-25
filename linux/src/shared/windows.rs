// SPDX-License-Identifier: MIT OR Apache-2.0

//! The group's side of a window server that is not one of its programs: the host answers for it, with the
//! crate `linux/wayland`. Programs connect to [`Address::WindowServer`] and share their pictures as files in
//! memory.

use super::group::{Group, HasOpenFiles, Touched};
use super::memory::{Memory, is_in_memory};
use crate::files::{Hold, Object, Open};
use crate::{Address, Connection, End, Flow, HostError, Listener, Node, Passed, Peer, Pipes};
use alloc::vec::Vec;
use linux_raw_sys::general::{F_SEAL_GROW, F_SEAL_SEAL, F_SEAL_SHRINK, F_SEAL_WRITE};

/// The most connections at a time, with those that wait.
const MAX_PROGRAMS: usize = 32;

#[derive(Default)]
pub struct Windows {
    listener: Option<Listener>,
    programs: Vec<Known>,
}

struct Known {
    connection: Connection,
    /// The pipes' counts of changes when [`Group::windows_have_news`] looked.
    seen: (u64, u64),
}

/// A connection of a program to the window server. Give it back with [`Group::disconnect_window_program`].
#[derive(Debug)]
pub struct WindowProgram(Connection);

/// An open file of a program that the window server has. It is held until [`Group::release_window_file`].
#[derive(Debug)]
pub enum WindowFile {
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
    Data(usize, Vec<Option<WindowFile>>),
    /// It has closed the connection.
    End,
}

impl<F: HasOpenFiles, M: Memory> Group<F, M> {
    /// Programs can connect from now on.
    pub fn serve_windows(&mut self) -> Result<(), HostError> {
        let listener = self.pipes.bind(Address::WindowServer, Flow::Bytes)?;
        self.pipes
            .listen(listener, MAX_PROGRAMS as u32, Peer::default());
        self.windows.listener = Some(listener);
        Ok(())
    }

    /// Whether a program did something that matters to the window server since the last call.
    pub fn windows_have_news(&mut self) -> bool {
        let pipes = &mut self.pipes;
        let listener = self.windows.listener;
        let mut news = listener.is_some_and(|listener| pipes.listener(listener).waiting > 0);
        for known in &mut self.windows.programs {
            let now = (
                pipes.state(known.connection.receive).reader_changes,
                pipes.state(known.connection.send).writer_changes,
            );
            news |= now != known.seen;
            known.seen = now;
        }
        news
    }

    pub fn accept_window_program(&mut self) -> Option<WindowProgram> {
        let listener = self.windows.listener?;
        if self.windows.programs.len() >= MAX_PROGRAMS {
            return None;
        }
        let connection = self.pipes.accept(listener)?;
        self.touched.push(Touched::Anything);
        self.windows.programs.push(Known {
            connection: connection.clone(),
            seen: (0, 0),
        });
        Some(WindowProgram(connection))
    }

    pub fn receive_from(&mut self, program: &WindowProgram, buf: &mut [u8]) -> FromProgram {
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
            let file = match &passed.0.object {
                Object::File(node) if is_in_memory(*node) => {
                    // Only the file itself is of use here.
                    self.release(Hold::Open(passed.0.shared));
                    Some(WindowFile::Memory(*node))
                }
                Object::Pipe(_, End::Write) => Some(WindowFile::Writer(passed)),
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
        program: &WindowProgram,
        data: &[u8],
        files: &[&WindowFile],
    ) -> Result<usize, HostError> {
        if data.is_empty() {
            return Ok(0);
        }
        let mut passed = Vec::new();
        for file in files {
            passed.push(Passed(match file {
                WindowFile::Memory(node) => {
                    self.memories.hold(*node);
                    Open {
                        object: Object::File(*node),
                        flags: 0,
                        shared: self.files.open_files().open(0, None),
                        listing: None,
                    }
                }
                WindowFile::Writer(Passed(open)) => {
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
        Ok(sent?.unwrap_or(0))
    }

    /// A file in memory with this text and a zero after it, which nobody can change. Held until
    /// [`Group::release_window_file`].
    pub fn create_window_text(&mut self, text: &str) -> Result<WindowFile, HostError> {
        let file = self.memories().create(None, 0o400, 0, 0);
        let mut data = Vec::from(text);
        data.push(0);
        let seals = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
        let written = match self.memories.write(file, 0, &data) {
            Ok(n) if n == data.len() => self.memories.add_seals(file, seals),
            Ok(_) => Err(HostError::NoMemory),
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            self.memories.release(file);
            return Err(e);
        }
        Ok(WindowFile::Memory(file))
    }

    pub fn disconnect_window_program(&mut self, program: WindowProgram) {
        let WindowProgram(connection) = program;
        let programs = &mut self.windows.programs;
        programs.retain(|known| known.connection != connection);
        self.touched.push(Touched::Anything);
        self.release(Hold::End(connection.receive, End::Read));
        self.release(Hold::End(connection.send, End::Write));
        self.release_lost();
    }

    /// Memory of a file that came from a program, to read: as [`Group::map_memory`]. `TooLarge` if the file is
    /// not `at + len` bytes long.
    pub fn map_window_file(
        &mut self,
        file: &WindowFile,
        at: u64,
        len: u64,
    ) -> Result<(u64, u64, &mut M), HostError> {
        let WindowFile::Memory(file) = *file else {
            return Err(HostError::NotSupported);
        };
        let size = self.memories.metadata(file)?.size;
        if at.checked_add(len).is_none_or(|end| end > size) {
            return Err(HostError::TooLarge);
        }
        self.memories().map(file, at, len, false)
    }

    pub fn release_window_file(&mut self, file: WindowFile) {
        match file {
            WindowFile::Memory(node) => self.release(Hold::Node(node)),
            WindowFile::Writer(Passed(open)) => {
                open.holds().for_each(|hold| self.release(hold));
                self.touched.push(Touched::Anything);
                self.release_lost();
            }
        }
    }
}
