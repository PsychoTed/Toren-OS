// SPDX-License-Identifier: MIT OR Apache-2.0
//! The few calls to Linux's sound drivers that playing needs, without a library. The structures are those of
//! `include/uapi/sound/asound.h` on a 64-bit computer.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::{io, mem};

const fn request(direction: u32, group: u8, number: u8, size: usize) -> u32 {
    direction << 30 | (size as u32) << 16 | (group as u32) << 8 | number as u32
}
const WRITE: u32 = 1;
const READ: u32 = 2;

const HW_PARAMS: u32 = request(READ | WRITE, b'A', 0x11, 608);
const SW_PARAMS: u32 = request(READ | WRITE, b'A', 0x13, 136);
const STATUS: u32 = request(READ, b'A', 0x20, 152);
const PREPARE: u32 = request(0, b'A', 0x40, 0);
const START: u32 = request(0, b'A', 0x42, 0);
const WRITE_FRAMES: u32 = request(WRITE, b'A', 0x50, 24);
const ELEMENTS: u32 = request(READ | WRITE, b'U', 0x10, 80);
const ELEMENT_INFO: u32 = request(READ | WRITE, b'U', 0x11, 272);
const ELEMENT_WRITE: u32 = request(READ | WRITE, b'U', 0x13, 1224);

fn call<T>(file: &File, request: u32, argument: *mut T) -> io::Result<()> {
    // SAFETY: every caller passes the structure that belongs to the request, or nothing for one without.
    let result = unsafe { libc::ioctl(file.as_raw_fd(), request as libc::Ioctl, argument) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn act(file: &File, request: u32) -> io::Result<()> {
    call(file, request, std::ptr::null_mut::<u8>())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interval {
    min: u32,
    max: u32,
    flags: u32,
}

/// Both ends belong to the range, and it holds whole numbers.
const INTEGER: u32 = 4;
const ANY: Interval = Interval {
    min: 0,
    max: u32::MAX,
    flags: 0,
};

#[repr(C)]
struct HwParams {
    flags: u32,
    masks: [[u32; 8]; 8],
    intervals: [Interval; 21],
    rmask: u32,
    cmask: u32,
    info: u32,
    msbits: u32,
    rate: [u32; 2],
    fifo: u64,
    reserved: [u8; 64],
}
const _: () = assert!(mem::size_of::<HwParams>() == 608);

const ACCESS: usize = 0;
const FORMAT: usize = 1;
const ACCESS_WRITE: u32 = 3;
const FORMAT_S16: u32 = 2;
const INTERVAL_CHANNELS: usize = 2;
const INTERVAL_RATE: usize = 3;
const INTERVAL_PERIOD: usize = 5;
const INTERVAL_PERIODS: usize = 7;

#[repr(C)]
#[derive(Default)]
struct SwParams {
    timestamps: i32,
    period_step: u32,
    sleep_min: u32,
    available_min: u64,
    align: u64,
    start: u64,
    stop: u64,
    silence: u64,
    silence_size: u64,
    boundary: u64,
    protocol: u32,
    timestamp_kind: u32,
    reserved: [u64; 7],
}
const _: () = assert!(mem::size_of::<SwParams>() == 136);

#[repr(C)]
#[derive(Default)]
struct RawStatus {
    state: i32,
    times: [u64; 4],
    written: u64,
    played: u64,
    rest: [u64; 12],
}
const _: () = assert!(mem::size_of::<RawStatus>() == 152);
const STATE_XRUN: i32 = 4;

#[repr(C)]
struct Transfer {
    result: i64,
    buffer: *const u8,
    frames: u64,
}

/// How far the controller has come, in frames since the start.
pub struct Status {
    pub played: u64,
    /// It ran out of sound and stopped.
    pub stopped: bool,
}

pub struct Playback(File);

impl Playback {
    /// Opens the device for signed 16-bit samples. Fails if the driver cannot do exactly what is asked for.
    pub fn open(
        path: &Path,
        channels: u32,
        rate: u32,
        period: u32,
        periods: u32,
    ) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        let mut hw = HwParams {
            flags: 0,
            masks: [[u32::MAX; 8]; 8],
            intervals: [ANY; 21],
            rmask: u32::MAX,
            cmask: 0,
            info: u32::MAX,
            msbits: 0,
            rate: [0; 2],
            fifo: 0,
            reserved: [0; 64],
        };
        hw.masks[ACCESS] = [1 << ACCESS_WRITE, 0, 0, 0, 0, 0, 0, 0];
        hw.masks[FORMAT] = [1 << FORMAT_S16, 0, 0, 0, 0, 0, 0, 0];
        for (at, value) in [
            (INTERVAL_CHANNELS, channels),
            (INTERVAL_RATE, rate),
            (INTERVAL_PERIOD, period),
            (INTERVAL_PERIODS, periods),
        ] {
            hw.intervals[at] = Interval {
                min: value,
                max: value,
                flags: INTEGER,
            };
        }
        call(&file, HW_PARAMS, &mut hw)?;
        let buffer = u64::from(period) * u64::from(periods);
        let mut sw = SwParams {
            period_step: 1,
            available_min: period.into(),
            align: 1,
            // Never by itself: `start` does it when the buffer is full.
            start: i64::MAX as u64,
            stop: buffer,
            ..SwParams::default()
        };
        call(&file, SW_PARAMS, &mut sw)?;
        let playback = Self(file);
        playback.prepare()?;
        Ok(playback)
    }

    /// Empties the buffer and counts frames from 0 again.
    pub fn prepare(&self) -> io::Result<()> {
        act(&self.0, PREPARE)
    }

    pub fn start(&self) -> io::Result<()> {
        act(&self.0, START)
    }

    pub fn status(&self) -> io::Result<Status> {
        let mut raw = RawStatus::default();
        call(&self.0, STATUS, &mut raw)?;
        Ok(Status {
            played: raw.played,
            stopped: raw.state == STATE_XRUN,
        })
    }

    /// Puts whole frames of `frame` bytes at the end of the buffer. All of them must fit. `false`: the controller ran out
    /// of sound just before, and stopped.
    pub fn write(&self, sound: &[u8], frame: usize) -> io::Result<bool> {
        let mut transfer = Transfer {
            result: 0,
            buffer: sound.as_ptr(),
            frames: (sound.len() / frame) as u64,
        };
        match call(&self.0, WRITE_FRAMES, &mut transfer) {
            Err(error) if error.raw_os_error() == Some(libc::EPIPE) => Ok(false),
            Err(error) => Err(error),
            Ok(()) if transfer.result == transfer.frames as i64 => Ok(true),
            Ok(()) => Err(io::ErrorKind::WriteZero.into()),
        }
    }
}

impl AsRawFd for Playback {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.0.as_raw_fd()
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ElementId {
    number: u32,
    interface: i32,
    device: [u32; 2],
    name: [u8; 44],
    index: u32,
}
const NO_ELEMENT: ElementId = ElementId {
    number: 0,
    interface: 0,
    device: [0; 2],
    name: [0; 44],
    index: 0,
};

#[repr(C)]
struct ElementList {
    offset: u32,
    space: u32,
    used: u32,
    count: u32,
    ids: *mut ElementId,
    reserved: [u8; 50],
}
const _: () = assert!(mem::size_of::<ElementList>() == 80);

#[repr(C)]
struct ElementInfo {
    id: ElementId,
    kind: i32,
    access: u32,
    count: u32,
    owner: i32,
    /// For whole numbers: the least, the greatest and the step.
    value: [i64; 16],
    reserved: [u8; 64],
}
const _: () = assert!(mem::size_of::<ElementInfo>() == 272);
const KIND_SWITCH: i32 = 1;
const KIND_NUMBER: i32 = 2;
const ACCESS_CAN_WRITE: u32 = 2;

#[repr(C)]
struct ElementValue {
    id: ElementId,
    indirect: u32,
    value: [i64; 128],
    reserved: [u8; 128],
}
const _: () = assert!(mem::size_of::<ElementValue>() == 1224);

/// The outputs that are turned on. Everything else stays as the driver left it: among the rest are switches that play
/// the microphone in the loudspeakers.
const OUTPUTS: [&str; 10] = [
    "Master",
    "PCM",
    "Speaker",
    "Bass Speaker",
    "Headphone",
    "Front",
    "Surround",
    "Center",
    "LFE",
    "Line Out",
];

/// What to do with the control of this name, if anything: `(output, is it a volume)`.
pub fn output(name: &str) -> Option<(&str, bool)> {
    let (output, volume) = match name.strip_suffix(" Playback Volume") {
        Some(output) => (output, true),
        None => (name.strip_suffix(" Playback Switch")?, false),
    };
    OUTPUTS.contains(&output).then_some((output, volume))
}

/// Of the range: `Master` stays below full, since the loudness of an unknown loudspeaker is unknown.
pub fn level(output: &str, least: i64, greatest: i64) -> i64 {
    let range = greatest.saturating_sub(least).max(0);
    if output == "Master" {
        least.saturating_add(range / 4 * 3)
    } else {
        greatest
    }
}

/// Turns the outputs on: drivers start them silent. Answers how many controls were set.
pub fn unmute(card: &Path) -> io::Result<usize> {
    let file = OpenOptions::new().read(true).write(true).open(card)?;
    let mut ids = vec![NO_ELEMENT; 512];
    let mut list = ElementList {
        offset: 0,
        space: ids.len() as u32,
        used: 0,
        count: 0,
        ids: ids.as_mut_ptr(),
        reserved: [0; 50],
    };
    call(&file, ELEMENTS, &mut list)?;
    if list.count > list.used {
        println!(
            "driver-vm: {} of the card's {} controls left out: room for {}",
            list.count - list.used,
            list.count,
            list.space
        );
    }
    let mut set = 0;
    for id in ids.iter().take(list.used as usize) {
        let length = id.name.iter().position(|b| *b == 0).unwrap_or(44);
        let Some((output, volume)) = str::from_utf8(&id.name[..length]).ok().and_then(output)
        else {
            continue;
        };
        let mut info = ElementInfo {
            id: *id,
            kind: 0,
            access: 0,
            count: 0,
            owner: 0,
            value: [0; 16],
            reserved: [0; 64],
        };
        call(&file, ELEMENT_INFO, &mut info)?;
        let wanted = if volume { KIND_NUMBER } else { KIND_SWITCH };
        if info.kind != wanted || info.access & ACCESS_CAN_WRITE == 0 {
            continue;
        }
        let value = if volume {
            level(output, info.value[0], info.value[1])
        } else {
            1
        };
        let mut element = ElementValue {
            id: *id,
            indirect: 0,
            value: [0; 128],
            reserved: [0; 128],
        };
        element
            .value
            .iter_mut()
            .take(info.count as usize)
            .for_each(|v| *v = value);
        call(&file, ELEMENT_WRITE, &mut element)?;
        set += 1;
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outputs_are_turned_on() {
        assert_eq!(output("Master Playback Switch"), Some(("Master", false)));
        assert_eq!(output("Speaker Playback Volume"), Some(("Speaker", true)));
        for other in [
            "Mic Playback Switch",
            "Loopback Mixing",
            "Beep Playback Switch",
            "Headphone Mic Playback Volume",
            "Capture Switch",
            "Master",
            "",
        ] {
            assert_eq!(output(other), None, "{other}");
        }
    }

    #[test]
    fn the_master_stays_below_full() {
        assert_eq!(level("Master", 0, 87), 63);
        assert_eq!(level("Speaker", 0, 87), 87);
        assert_eq!(level("Master", 5, 5), 5);
        assert_eq!(
            level("Master", i64::MIN, i64::MAX),
            i64::MAX / 4 * 3 + i64::MIN
        );
        assert_eq!(level("Master", 9, 3), 9);
    }
}
