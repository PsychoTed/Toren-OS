// SPDX-License-Identifier: MIT OR Apache-2.0
//! The conversation with `virgl_render_server` (virglrenderer 1.3.0). Each connection has a server in a cell of its own ([`Cell`]), which starts
//! one render process. That process reads the program's commands and calls Mesa. Its messages are C structures and change with virglrenderer's versions
//! (`server/render_protocol.h`).

use crate::cell::Cell;
use crate::system::{self, Counters};
use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::process::Command;
use std::sync::atomic::Ordering;

/// Venus and nothing else, with threads that wait for fences.
const SERVER_FLAGS: u32 = 1 << 1 | 1 << 6 | 1 << 7 | 1 << 8 | 1 << 9;
/// `VIRTGPU_DRM_CAPSET_VENUS`.
const VENUS: u32 = 4;

const SERVER_INIT: u32 = 1;
const SERVER_CREATE: u32 = 3;
const INIT: u32 = 1;
const IMPORT: u32 = 3;
const DESTROY_RESOURCE: u32 = 4;
const SUBMIT: u32 = 5;
const FENCE: u32 = 6;

/// `VIRGL_RESOURCE_FD_…`.
const DMABUF: u32 = 0;
const SHM: u32 = 2;
/// The commands in the first message of a submission.
const INLINE: usize = 256;
/// What may wait for a render process that does not read. `vm-host` lets a program have less on its way.
const QUEUE_MAX: usize = 32768;

fn words<const N: usize>(values: [u32; N]) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_le_bytes).collect()
}

impl Context {
    /// Starts a server and a render process as `user`.
    pub fn start(program: &str, user: u32) -> io::Result<Self> {
        let (server, theirs) = system::socket_pair()?;
        // Descriptor 0 of the new program is a copy that stays open.
        let cell = Cell::start(
            Command::new(program).args(["--socket-fd", "0"]),
            user,
            theirs,
        )?;
        system::send(&server, &words([SERVER_INIT, SERVER_FLAGS]), &[])?;
        // The server has no other.
        let mut request = words([SERVER_CREATE, 1]);
        request.extend([0; 32]);
        request[8..13].copy_from_slice(b"toren");
        system::send(&server, &request, &[])?;
        let mut reply = [0; 8];
        let (length, socket) = system::receive(&server, &mut reply)?;
        let (Some(socket), 1, 1) = (socket, length, reply[0]) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let (counters, event) = (Counters::new()?, system::event()?);
        let mut init = words([INIT, VENUS]);
        init.extend(((TIMELINES * 4) as u64).to_le_bytes());
        system::send(
            &socket,
            &init,
            &[counters.file.as_raw_fd(), event.as_raw_fd()],
        )?;
        Ok(Self {
            _cell: cell,
            server,
            socket,
            event,
            counters,
            timelines: (0..TIMELINES).map(|_| Timeline::default()).collect(),
            waiting: VecDeque::new(),
        })
    }
}

const TIMELINES: usize = 64;

#[derive(Default)]
struct Timeline {
    /// The render process counts to 2³².
    last: u32,
    fences: VecDeque<(u32, u64)>,
}

/// One render process and its server. Both are killed when this is dropped.
pub struct Context {
    _cell: Cell,
    /// It says nothing unasked, and ends when this is closed.
    pub server: OwnedFd,
    pub socket: OwnedFd,
    pub event: OwnedFd,
    counters: Counters,
    timelines: Vec<Timeline>,
    waiting: VecDeque<(Vec<u8>, Option<OwnedFd>)>,
}

impl Context {
    /// Is there something that [`flush`](Self::flush) could not send?
    pub fn is_behind(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Sends what the process takes without waiting. An error: it is gone.
    pub fn flush(&mut self) -> io::Result<()> {
        while let Some((message, file)) = self.waiting.front() {
            let file = file.as_ref().map(AsRawFd::as_raw_fd);
            let files: &[RawFd] = file.as_slice();
            match system::send(&self.socket, message, files) {
                Ok(()) => drop(self.waiting.pop_front()),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        if self.waiting.len() > QUEUE_MAX {
            return Err(io::ErrorKind::QuotaExceeded.into());
        }
        Ok(())
    }

    pub fn import(&mut self, number: u32, card: bool, size: u64, memory: OwnedFd) {
        // The padding is C's.
        let mut message = words([IMPORT, number, if card { DMABUF } else { SHM }, 0]);
        message.extend(size.to_le_bytes());
        self.waiting.push_back((message, Some(memory)));
    }

    pub fn drop_resource(&mut self, number: u32) {
        self.waiting
            .push_back((words([DESTROY_RESOURCE, number]), None));
    }

    /// `fence` is what [`passed`](Self::passed) tells when they have been carried out. `false`: no such timeline.
    pub fn submit(&mut self, commands: &[u8], timeline: u32, fence: u64) -> bool {
        let Some(line) = self.timelines.get_mut(timeline as usize) else {
            return false;
        };
        if !commands.is_empty() {
            let (first, rest) = commands.split_at(commands.len().min(INLINE));
            let mut message = words([SUBMIT, commands.len() as u32]);
            message.extend(first);
            message.resize(8 + INLINE, 0);
            self.waiting.push_back((message, None));
            if !rest.is_empty() {
                self.waiting.push_back((rest.to_vec(), None));
            }
        }
        line.last = line.last.wrapping_add(1);
        line.fences.push_back((line.last, fence));
        // The render process merges fences: the counter can go up by more than one.
        const MERGEABLE: u32 = 1;
        self.waiting
            .push_back((words([FENCE, MERGEABLE, timeline, line.last]), None));
        true
    }

    /// The highest fence that each timeline has passed since the last call, after the event was raised.
    pub fn passed(&mut self, mut tell: impl FnMut(u32, u64)) {
        // Before the counters, so that a later change raises it again.
        let mut count = [0; 8];
        // SAFETY: an event is read as eight bytes, and there is room for them. It does not wait.
        unsafe { libc::read(self.event.as_raw_fd(), count.as_mut_ptr().cast(), 8) };
        for (number, line) in self.timelines.iter_mut().enumerate() {
            let now = self.counters.get()[number].load(Ordering::Acquire);
            let mut highest = None;
            while let Some(&(count, fence)) = line.fences.front()
                && now.wrapping_sub(count) as i32 >= 0
            {
                highest = Some(fence);
                line.fences.pop_front();
            }
            if let Some(fence) = highest {
                tell(number as u32, fence);
            }
        }
    }
}
