// SPDX-License-Identifier: MIT OR Apache-2.0

//! Pseudoterminals (`pty(7)`): the two sides as files, and `ioctl_tty(2)` for them.

use crate::calls::{Reply, int};
use crate::files::{Object, Open};
use crate::signals::{Delivery, Detail, Info};
use crate::terminal::SIZE;
use crate::{
    Errno, Host, HostError, PairChange, PairNumber, Pipes, Process, Processes, Side, Source,
    Stream, Target, Terminal,
};
use alloc::vec::Vec;
use linux_raw_sys::{general as raw, ioctl};

/// The major number of `/dev/pts/<number>`, and `/dev/ptmx` whole.
const PROGRAM_DEVICES: u64 = 136 << 8;
const SCREEN_DEVICE: u64 = 0x502;

/// `/dev/ptmx`. Opening it makes a new pair.
pub(crate) fn is_screen(path: &[u8]) -> bool {
    matches!(path, b"/dev/ptmx" | b"/dev/pts/ptmx")
}

/// The number in `/dev/pts/<number>`.
pub(crate) fn number(path: &[u8]) -> Option<PairNumber> {
    let digits = path.strip_prefix(b"/dev/pts/")?;
    let text = core::str::from_utf8(digits).ok()?;
    let number = text.parse::<PairNumber>().ok()?;
    // Neither `+1` nor `01`.
    (alloc::format!("{number}") == text).then_some(number)
}

fn change(host: &mut impl Host, pair: PairNumber, change: PairChange) -> Reply {
    host.pipes().change_pair(pair, change);
    Ok(0)
}

/// The name that leads to this side.
pub(crate) fn path(pair: PairNumber, side: Side) -> Vec<u8> {
    match side {
        Side::Screen => b"/dev/ptmx".into(),
        Side::Program => alloc::format!("/dev/pts/{pair}").into_bytes(),
    }
}

/// The device number and the permissions.
pub(crate) fn device(pair: PairNumber, side: Side) -> (u64, u32) {
    match side {
        Side::Screen => (SCREEN_DEVICE, 0o666),
        Side::Program => (PROGRAM_DEVICES.saturating_add(pair.into()), 0o620),
    }
}

impl Process {
    /// Open the terminal that this path stands for, if it does. What it holds of the host's is held once.
    pub(crate) fn open_terminal(
        &mut self,
        host: &mut impl Host,
        path: &[u8],
        flags: u32,
    ) -> Result<Option<Object>, Errno> {
        if is_screen(path) {
            let pair = host.pipes().create_pair()?;
            return Ok(Some(Object::Pair(pair, Side::Screen)));
        }
        if path == b"/dev/tty" {
            let session = host.processes().session(Target::Process(self.config.pid));
            if let Ok(session) = session {
                if let Some(pair) = host.pipes().pair_of(session.number) {
                    host.pipes().open_pair(pair, true)?;
                    return Ok(Some(Object::Pair(pair, Side::Program)));
                }
                if !session.console {
                    return Err(Errno::ENXIO);
                }
            }
            if host.console_size().is_none() {
                return Err(Errno::ENXIO);
            }
            return Ok(Some(Object::Console {
                input: true,
                output: Some(Stream::Output),
            }));
        }
        let Some(pair) = number(path) else {
            return Ok(None);
        };
        self.open_program_side(host, pair, flags).map(Some)
    }

    fn open_program_side(
        &mut self,
        host: &mut impl Host,
        pair: PairNumber,
        flags: u32,
    ) -> Result<Object, Errno> {
        host.pipes().open_pair(pair, false)?;
        if flags & raw::O_NOCTTY == 0 {
            // Only for a session without a terminal, and a terminal without a session.
            let _ = self.take_terminal(host, pair);
        }
        Ok(Object::Pair(pair, Side::Program))
    }

    /// Make this the terminal of the session that the program began.
    fn take_terminal(&mut self, host: &mut impl Host, pair: PairNumber) -> Reply {
        let pid = self.config.pid;
        let session = host.processes().session(Target::Process(pid))?;
        let owner = host.pipes().pair(pair, Side::Program).session;
        if owner == session.number && pid == session.number {
            return Ok(0);
        }
        let has_one = session.console || host.pipes().pair_of(session.number).is_some();
        if pid != session.number || has_one || owner != 0 {
            return Err(Errno::EPERM);
        }
        let owner = PairChange::Owner {
            session: pid,
            foreground: host.processes().group(pid)?,
        };
        host.pipes().change_pair(pair, owner);
        Ok(0)
    }

    /// Whether this is the terminal of the program's session.
    fn is_own(&self, host: &mut impl Host, pair: PairNumber) -> bool {
        let session = host.processes().session(Target::Process(self.config.pid));
        session.is_ok_and(|session| host.pipes().pair_of(session.number) == Some(pair))
    }

    /// Only the group in front uses the terminal of its session. Others get this signal, which stops them
    /// until they are in front.
    fn come_to_front(
        &mut self,
        host: &mut impl Host,
        pair: PairNumber,
        signal: u32,
    ) -> Result<(), Errno> {
        let front = host.pipes().pair(pair, Side::Program).foreground;
        let own = Target::Process(self.config.pid);
        if front == 0 || !self.is_own(host, pair) {
            return Ok(());
        }
        let group = host.processes().group(self.config.pid)?;
        if group == front {
            return Ok(());
        }
        let ignored = self.signals.delivery(signal) == Delivery::Ignored;
        if ignored || self.signals.is_blocked(signal) {
            // It may still write.
            return match signal {
                raw::SIGTTOU => Ok(()),
                _ => Err(Errno::EIO),
            };
        }
        if host.processes().session(own)?.alone {
            return Err(Errno::EIO);
        }
        let info = Info {
            signal,
            code: raw::SI_KERNEL as i32,
            detail: Detail::None,
        };
        host.processes().send(Target::Group(group), info)?;
        self.collect(host);
        if self.signals.interrupt() {
            return Err(Errno::EINTR);
        }
        // From the beginning, when the program goes on.
        let call = self.call();
        call.sources.clear();
        call.again = true;
        Err(Errno::WAIT)
    }

    /// Read once. Waits for the first byte until `deadline`.
    pub(crate) fn read_pair(
        &mut self,
        host: &mut impl Host,
        (pair, side): (PairNumber, Side),
        deadline: u64,
        buf: &mut [u8],
    ) -> Result<usize, Errno> {
        if side == Side::Program {
            self.come_to_front(host, pair, raw::SIGTTIN)?;
        }
        let patience = match side {
            Side::Program if deadline != 0 => {
                let state = host.pipes().pair(pair, side);
                state.terminal.patience()
            }
            _ => None,
        };
        let deadline = match patience {
            None => deadline,
            Some(time) => self.deadline(host, time),
        };
        let mut waits = deadline != 0;
        loop {
            // A blocking read waits for as many keys as the program wants, others take what is there.
            let least = Source::PairReadable(pair, side);
            let enough = !waits || side == Side::Screen || self.fills(host, pair, buf.len());
            if (enough || host.is_ready(least))
                && let Some(n) = host.pipes().read_pair(pair, side, buf)?
            {
                return Ok(n);
            }
            if !waits {
                return patience.map(|_| 0).ok_or(Errno::EAGAIN);
            }
            // Once more after the time is up, without waiting.
            waits = self.wait(host, &[least], deadline)?;
        }
    }

    /// Whether what is there fills a buffer of this size, which is as good as enough keys.
    fn fills(&self, host: &mut impl Host, pair: PairNumber, len: usize) -> bool {
        host.pipes().pair(pair, Side::Program).bytes >= len
    }

    /// Write once, at least one byte. Waits for room until `deadline`.
    pub(crate) fn write_pair(
        &mut self,
        host: &mut impl Host,
        (pair, side): (PairNumber, Side),
        deadline: u64,
        data: &[u8],
    ) -> Result<usize, Errno> {
        let state = host.pipes().pair(pair, side);
        if side == Side::Program && state.terminal.stops_writers() {
            self.come_to_front(host, pair, raw::SIGTTOU)?;
        }
        loop {
            if let Some(n) = host.pipes().write_pair(pair, side, data)? {
                return Ok(n);
            }
            if !self.wait(host, &[Source::PairWritable(pair, side)], deadline)? {
                return Err(Errno::EAGAIN);
            }
        }
    }

    pub(crate) fn pair_ioctl(
        &mut self,
        host: &mut impl Host,
        (pair, side): (PairNumber, Side),
        request: u64,
        arg: u64,
    ) -> Reply {
        let state = host.pipes().pair(pair, side);
        let request = int(request);
        if side == Side::Screen {
            match request {
                ioctl::TIOCGPTN => return self.put_number(host, arg, pair),
                ioctl::TIOCGPTLCK => return self.put_number(host, arg, state.locked.into()),
                ioctl::TIOCSPTLCK => {
                    let locked = self.get::<4>(host, arg)? != [0; 4];
                    host.pipes().change_pair(pair, PairChange::Locked(locked));
                    return Ok(0);
                }
                ioctl::TIOCGPTPEER => {
                    self.files.check_room(1, self.open_files())?;
                    let flags = int(arg);
                    let object = self.open_program_side(host, pair, flags)?;
                    let known = raw::O_ACCMODE | raw::O_NONBLOCK;
                    let open = Open::new(host, object, flags & known);
                    let close_on_exec = flags & raw::O_CLOEXEC != 0;
                    return self.files.open(open, self.open_files(), close_on_exec);
                }
                _ => {}
            }
        } else if state.hung_up {
            return Err(match request {
                ioctl::TIOCSPGRP | ioctl::TIOCGPGRP => Errno::ENOTTY,
                _ => Errno::EIO,
            });
        }
        let changes = matches!(
            request,
            ioctl::TCSETS
                | ioctl::TCSETSW
                | ioctl::TCSETSF
                | ioctl::TCSBRK
                | ioctl::TCSBRKP
                | ioctl::TCFLSH
                | ioctl::TCXONC
                | ioctl::TIOCSPGRP
        );
        if changes && side == Side::Program {
            self.come_to_front(host, pair, raw::SIGTTOU)?;
        }
        match request {
            ioctl::TIOCGWINSZ => {
                let [rows, columns, x, y] = state.size.map(u16::to_le_bytes);
                let size = [rows, columns, x, y].concat();
                self.memory.write(host, arg, &size)?;
                Ok(0)
            }
            ioctl::TIOCSWINSZ => {
                let [a, b, c, d, e, f, g, h] = self.get::<8>(host, arg)?;
                let size = [[a, b], [c, d], [e, f], [g, h]].map(u16::from_le_bytes);
                host.pipes().change_pair(pair, PairChange::Size(size));
                Ok(0)
            }
            ioctl::TCGETS => {
                self.memory.write(host, arg, &state.terminal.to_bytes())?;
                Ok(0)
            }
            ioctl::TCSETS | ioctl::TCSETSW | ioctl::TCSETSF => {
                let terminal = Terminal::from_bytes(self.get::<SIZE>(host, arg)?);
                if request == ioctl::TCSETSF {
                    host.pipes().change_pair(pair, PairChange::DropInput);
                }
                host.pipes()
                    .change_pair(pair, PairChange::Terminal(terminal));
                Ok(0)
            }
            // What was written is with the screen already, and there is no line to break.
            ioctl::TCSBRK | ioctl::TCSBRKP => Ok(0),
            ioctl::TCFLSH => {
                // For the screen, input is what programs wrote.
                let (input, output) = match side {
                    Side::Program => (PairChange::DropInput, PairChange::DropOutput),
                    Side::Screen => (PairChange::DropOutput, PairChange::DropInput),
                };
                match int(arg) {
                    raw::TCIFLUSH => change(host, pair, input),
                    raw::TCOFLUSH => change(host, pair, output),
                    raw::TCIOFLUSH => {
                        change(host, pair, input)?;
                        change(host, pair, output)
                    }
                    _ => Err(Errno::EINVAL),
                }
            }
            ioctl::TCXONC => match int(arg) {
                raw::TCOOFF => change(host, pair, PairChange::Stopped(true)),
                raw::TCOON => change(host, pair, PairChange::Stopped(false)),
                // These would send Ctrl+S and Ctrl+Q to the screen.
                raw::TCIOFF | raw::TCION => Ok(0),
                _ => Err(Errno::EINVAL),
            },
            ioctl::FIONREAD => self.put_number(host, arg, state.bytes as u32),
            ioctl::TIOCOUTQ => self.put_number(host, arg, 0),
            ioctl::TIOCSCTTY => self.take_terminal(host, pair),
            ioctl::TIOCNOTTY => {
                if !self.is_own(host, pair) {
                    return Err(Errno::ENOTTY);
                }
                if state.session == self.config.pid {
                    return change(host, pair, PairChange::NoOwner);
                }
                // One program alone cannot leave the terminal of its session here.
                Err(Errno::EPERM)
            }
            ioctl::TIOCGSID | ioctl::TIOCGPGRP if side == Side::Program => {
                if !self.is_own(host, pair) {
                    return Err(Errno::ENOTTY);
                }
                let session = request == ioctl::TIOCGSID;
                let number = if session {
                    state.session
                } else {
                    state.foreground
                };
                self.put_number(host, arg, self.shown(number))
            }
            ioctl::TIOCGSID if state.session == 0 => Err(Errno::ENOTTY),
            ioctl::TIOCGSID => self.put_number(host, arg, self.shown(state.session)),
            ioctl::TIOCGPGRP => self.put_number(host, arg, self.shown(state.foreground)),
            ioctl::TIOCSPGRP => {
                if !self.is_own(host, pair) {
                    return Err(Errno::ENOTTY);
                }
                let foreground = u32::from_le_bytes(self.get(host, arg)?);
                if foreground as i32 <= 0 {
                    return Err(Errno::EINVAL);
                }
                let foreground = self.meant(foreground);
                let session = match host.processes().session(Target::Group(foreground)) {
                    Err(HostError::NotFound) => return Err(Errno::ESRCH),
                    session => session?.number,
                };
                if session != state.session {
                    return Err(Errno::EPERM);
                }
                let owner = PairChange::Owner {
                    session,
                    foreground,
                };
                host.pipes().change_pair(pair, owner);
                Ok(0)
            }
            _ => Err(Errno::ENOTTY),
        }
    }

    /// A number as the answer in the program's memory.
    fn put_number(&mut self, host: &mut impl Host, addr: u64, number: u32) -> Reply {
        self.memory.write(host, addr, &number.to_le_bytes())?;
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(number(b"/dev/pts/0"), Some(0));
        assert_eq!(number(b"/dev/pts/12"), Some(12));
        for other in [
            "/dev/pts/",
            "/dev/pts/+1",
            "/dev/pts/01",
            "/dev/pts/4294967296",
        ] {
            assert_eq!(number(other.as_bytes()), None, "{other}");
        }
        assert_eq!(number(&path(7, Side::Program)), Some(7));
        assert!(is_screen(&path(7, Side::Screen)));
    }
}
