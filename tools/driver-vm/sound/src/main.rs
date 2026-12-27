// SPDX-License-Identifier: MIT OR Apache-2.0
//! The only program in the sound guest (ADR-0071): it plays what Toren sends through the pipe `sound` on the computer's
//! sound controller, and says after each period how late it was. The protocol is `user/sound-link.rs`.
//!
//! Console lines for the host: `driver-vm: sound card` once there is something to play on, then what becomes of each
//! stream.

mod alsa;
#[path = "../../../../user/sound-link.rs"]
#[allow(dead_code)] // Toren's side
mod link;

use alsa::Playback;
use link::{CHANNELS, FRAME, Format, RATE, Report};
use std::collections::VecDeque;
use std::ffi::CStr;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, ptr, thread};

fn mount(kind: &CStr, at: &CStr) -> io::Result<()> {
    let _ = fs::create_dir(at.to_str().unwrap_or("/"));
    // SAFETY: all strings are zero-terminated, and these file systems take no data.
    let result = unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, ptr::null()) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Before every other program and most of the kernel's own work, so that a period is written in time.
fn hurry() -> io::Result<()> {
    let priority: libc::c_int = 50;
    // The C library's own function for this only fails (musl).
    // SAFETY: for this thread, with Linux's structure: one number.
    let result = unsafe {
        libc::syscall(
            libc::SYS_sched_setscheduler,
            0,
            libc::SCHED_FIFO,
            &raw const priority,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The first output of the first card. Later numbers are digital outputs.
fn output() -> Option<PathBuf> {
    fs::read_dir("/dev/snd")
        .ok()?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with("pcm") && name.ends_with('p'))
        })
        .min()
}

/// The virtual port to Toren, if the host gave the guest one.
fn port() -> Option<fs::File> {
    let port = fs::read_dir("/sys/class/virtio-ports")
        .ok()?
        .filter_map(Result::ok)
        .find(|port| {
            fs::read_to_string(port.path().join("name")).is_ok_and(|name| name.trim() == "sound")
        })?;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(PathBuf::from("/dev").join(port.file_name()))
        .ok()
}

/// Waits for the events of each file, and answers what happened. An event of 0 leaves a file out, except for errors.
fn wait<const N: usize>(files: [(RawFd, libc::c_short); N]) -> io::Result<[libc::c_short; N]> {
    let mut waiting = files.map(|(fd, events)| libc::pollfd {
        fd,
        events,
        revents: 0,
    });
    // SAFETY: as many valid entries as it says.
    if unsafe { libc::poll(waiting.as_mut_ptr(), N as libc::nfds_t, -1) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(waiting.map(|entry| entry.revents))
}

/// Toren's end of the pipe and the sound that has arrived.
struct Source {
    port: fs::File,
    sound: VecDeque<u8>,
    /// Toren has closed its end.
    closed: bool,
}

impl Source {
    /// Reads what is there, at most until `limit` bytes wait. The rest stays in the pipe, which then holds Toren back.
    fn fill(&mut self, limit: usize) -> io::Result<()> {
        let mut buffer = [0; 4096];
        while !self.closed && self.sound.len() < limit {
            let room = (limit - self.sound.len()).min(buffer.len());
            match self.port.read(&mut buffer[..room]) {
                Ok(0) => self.closed = true,
                Ok(length) => self.sound.extend(&buffer[..length]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Waits until `out` can be filled. `false`: the pipe was closed first.
    fn take(&mut self, out: &mut [u8]) -> io::Result<bool> {
        loop {
            self.fill(out.len())?;
            if self.ready(out) {
                return Ok(true);
            }
            if self.closed {
                return Ok(false);
            }
            wait([(self.port.as_raw_fd(), libc::POLLIN)])?;
        }
    }

    /// Fills `out` if there is enough.
    fn ready(&mut self, out: &mut [u8]) -> bool {
        let length = out.len();
        if self.sound.len() < length {
            return false;
        }
        for (to, from) in out.iter_mut().zip(self.sound.drain(..length)) {
            *to = from;
        }
        true
    }

    /// Throws away what comes until Toren closes its end: after a failed stream the rest of it means nothing.
    fn finish(&mut self) -> io::Result<()> {
        while !self.closed {
            wait([(self.port.as_raw_fd(), libc::POLLIN)])?;
            self.fill(64 * 1024)?;
            self.sound.clear();
        }
        Ok(())
    }

    /// A report that finds no room is left out: the sound must not wait for whoever reads them.
    fn report(&mut self, report: Report) -> io::Result<()> {
        match self.port.write(&report.encode()) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            done => done.map(|_| ()),
        }
    }
}

/// Plays one stream until Toren closes the pipe.
fn play(source: &mut Source, output: &Path) -> io::Result<()> {
    let mut head = [0; Format::SIZE];
    if !source.take(&mut head)? {
        return Ok(());
    }
    let Some(format) = Format::decode(&head) else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    let playback = Playback::open(output, CHANNELS as u32, RATE, format.period, format.periods)?;
    let mut period = vec![0; format.period_bytes()];
    // `periods` of them wait in the controller's buffer, and as many again here at most.
    let limit = period.len() * format.periods as usize;
    let length = u64::from(format.period);
    for _ in 0..format.periods {
        if !source.take(&mut period)? {
            return Ok(());
        }
        playback.write(&period, FRAME)?;
    }
    playback.start()?;
    source.report(Report::Started)?;
    println!(
        "driver-vm: sound {} frames, {} times",
        format.period, format.periods
    );
    let (mut boundary, mut missed, mut starved) = (length, 0u32, 0u32);
    while !source.closed {
        let more = if source.sound.len() < limit {
            libc::POLLIN
        } else {
            0
        };
        let [toren, card] = wait([
            (source.port.as_raw_fd(), more),
            (playback.as_raw_fd(), libc::POLLOUT),
        ])?;
        if toren != 0 {
            source.fill(limit)?;
        }
        if card == 0 {
            continue;
        }
        // One round for each period that has been played, also when the program slept through one.
        loop {
            let status = playback.status()?;
            if !status.stopped && status.played < boundary {
                break;
            }
            let mut stopped = status.stopped;
            let mut late = format.period * format.periods;
            if !stopped {
                late = u32::try_from(status.played - boundary).unwrap_or(u32::MAX);
                boundary += length;
                if !source.ready(&mut period) {
                    period.fill(0);
                    starved += 1;
                }
                stopped = !playback.write(&period, FRAME)?;
            }
            if stopped {
                missed += 1;
                // From the beginning, with silence before what comes next.
                playback.prepare()?;
                period.fill(0);
                for _ in 0..format.periods {
                    playback.write(&period, FRAME)?;
                }
                playback.start()?;
                boundary = length;
            }
            source.report(Report::Played {
                late,
                missed,
                starved,
            })?;
        }
    }
    println!("driver-vm: sound ended, {missed} missed, {starved} starved");
    Ok(())
}

fn main() {
    for (kind, at) in [(c"sysfs", c"/sys"), (c"devtmpfs", c"/dev")] {
        if let Err(error) = mount(kind, at) {
            println!("driver-vm: FAIL mount {at:?}: {error}");
        }
    }
    println!("driver-vm: started");
    if let Err(error) = hurry() {
        println!("driver-vm: FAIL priority: {error}");
    }
    // Linux finds the controller, and then what is behind it, after this program has started.
    let card = loop {
        if let Some(card) = output() {
            break card;
        }
        thread::sleep(Duration::from_millis(100));
    };
    println!("driver-vm: sound card {}", card.display());
    match alsa::unmute(Path::new("/dev/snd/controlC0")) {
        Ok(set) => println!("driver-vm: {set} controls set"),
        Err(error) => println!("driver-vm: FAIL controls: {error}"),
    }
    loop {
        if let Some(port) = port() {
            let mut source = Source {
                port,
                sound: VecDeque::new(),
                closed: false,
            };
            if let Err(error) = play(&mut source, &card) {
                println!("driver-vm: FAIL sound: {error}");
                let number = error.raw_os_error().unwrap_or(0);
                // Toren may be gone already, which `finish` finds out too.
                let _ = source.report(Report::Failed(number.unsigned_abs()));
                let _ = source.finish();
            }
        }
        // Toren opens its end for the next stream when this one is closed.
        thread::sleep(Duration::from_millis(50));
    }
}
