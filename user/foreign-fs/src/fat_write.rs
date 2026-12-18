// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing FAT12/16/32 through `hadris-fat`'s write path, for [`crate::WritableVolume`].
//!
//! What this file adds around the crate:
//!
//! * **The volume's dirty flags.** Before the first change the volume is marked "not cleanly
//!   unmounted" in both places systems look (`FAT[1]`'s clean bit, which Windows checks, and
//!   the boot sector's state byte, which Linux checks), and the mark is on the disk before
//!   anything else is written. [`FatFs::close`] clears it only after everything is on the
//!   disk and only if no change failed half-way: a crash or a failed write leaves the mark,
//!   so the next Windows or Linux mount offers a check (chkdsk / fsck) that reclaims what a
//!   half-done change left behind.
//! * **Refuse a volume that is already dirty**: another system may be using it (Windows Fast
//!   Startup or hibernation keeps the volume mounted), and writing into its cached view
//!   corrupts it.
//! * **Names Windows can use.** No reserved device names (`CON`, `NUL`, `COM1`, ...) and no
//!   trailing dot or space, on top of the crate's checks.
//! * **Clock.** Timestamps come from [`crate::set_clock`], stored as local time like the
//!   reader assumes (UTC until Toren has time zones).

use core::sync::atomic::{AtomicI64, Ordering};

use hadris_fat::error::Error as FatError;
use hadris_fat::sync::{FatDateTime, FatVolume, FatVolumeBuilder, FatVolumeWriteExt};
use hadris_fat::time::TimeProvider;

use crate::fat::{FatFs, Node};
use crate::io::Cursor;
use crate::{DiskWrite, Error, Info, Kind};

/// Seconds since 1970 for new timestamps; 0 until [`crate::set_clock`] is called.
static NOW: AtomicI64 = AtomicI64::new(0);

pub(crate) fn set_clock(unix_seconds: i64) {
    NOW.store(unix_seconds, Ordering::Relaxed);
}

pub(crate) fn now() -> i64 {
    NOW.load(Ordering::Relaxed)
}

#[derive(Debug)]
struct Clock;

static CLOCK: Clock = Clock;

impl TimeProvider for Clock {
    fn now(&self) -> FatDateTime {
        let (y, mo, d, h, mi, s) = unix_to_civil(NOW.load(Ordering::Relaxed));
        // FAT dates run from 1980 to 2107.
        if !(1980..=2107).contains(&y) {
            return FatDateTime::EPOCH;
        }
        FatDateTime::new(y as u16, mo as u8, d as u8, h as u8, mi as u8, s as u8)
    }
}

/// Civil date and time (UTC) from seconds since 1970 (Howard Hinnant's algorithm).
pub(crate) fn unix_to_civil(t: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        (secs / 3600) as u32,
        (secs / 60 % 60) as u32,
        (secs % 60) as u32,
    )
}

/// Where the dirty flags of a FAT volume are, from its boot sector.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Flags {
    /// Byte offsets of `FAT[1]` in every FAT copy (none on FAT12).
    fat1: [u64; 4],
    copies: usize,
    fat32: bool,
    /// Offset of the boot sector's state byte, if the extended boot signature is there.
    state: Option<u64>,
}

/// FAT16 `FAT[1]`: bit 15 set = cleanly unmounted, bit 14 set = no I/O errors.
const FAT16_CLEAN: u32 = 0x8000;
const FAT16_NO_ERRORS: u32 = 0x4000;
/// FAT32 `FAT[1]`: bit 27 and bit 26, same meaning.
const FAT32_CLEAN: u32 = 0x0800_0000;
const FAT32_NO_ERRORS: u32 = 0x0400_0000;
/// Boot sector state byte (Linux, Windows NT): bit 0 = "run a check".
const STATE_DIRTY: u8 = 0x01;

impl Flags {
    pub(crate) fn read<D: DiskWrite>(cursor: &mut Cursor<D>) -> Result<Flags, Error> {
        let mut bs = [0u8; 512];
        cursor.read_at(0, &mut bs).map_err(|_| Error::Io)?;
        let u16_at = |at: usize| u64::from(u16::from_le_bytes([bs[at], bs[at + 1]]));
        let u32_at = |at: usize| {
            u64::from(u32::from_le_bytes([
                bs[at],
                bs[at + 1],
                bs[at + 2],
                bs[at + 3],
            ]))
        };
        let bps = u16_at(11);
        let spc = u64::from(bs[13]);
        let reserved = u16_at(14);
        let copies = usize::from(bs[16]);
        let root_entries = u16_at(17);
        let total = match u16_at(19) {
            0 => u32_at(32),
            n => n,
        };
        let fat_size = match u16_at(22) {
            0 => u32_at(36),
            n => n,
        };
        if !(512..=4096).contains(&bps)
            || !bps.is_power_of_two()
            || spc == 0
            || !spc.is_power_of_two()
            || reserved == 0
            || !(1..=4).contains(&copies)
            || fat_size == 0
        {
            return Err(Error::Corrupt);
        }
        let root_sectors = (root_entries * 32).div_ceil(bps);
        let meta = reserved + copies as u64 * fat_size + root_sectors;
        let clusters = total.checked_sub(meta).ok_or(Error::Corrupt)? / spc;
        let (fat12, fat32) = (clusters < 4085, clusters >= 65_525);
        let mut fat1 = [0u64; 4];
        let entry = if fat32 { 4 } else { 2 };
        for (i, at) in fat1.iter_mut().enumerate().take(copies) {
            *at = (reserved + i as u64 * fat_size) * bps + entry;
        }
        let (sig_at, state_at) = if fat32 { (0x42, 0x41) } else { (0x26, 0x25) };
        Ok(Flags {
            fat1,
            copies: if fat12 { 0 } else { copies },
            fat32,
            state: (bs[sig_at] == 0x29 || bs[sig_at] == 0x28).then_some(state_at),
        })
    }

    fn masks(&self) -> (u32, u32) {
        if self.fat32 {
            (FAT32_CLEAN, FAT32_NO_ERRORS)
        } else {
            (FAT16_CLEAN, FAT16_NO_ERRORS)
        }
    }

    fn fat1<D: DiskWrite>(&self, cursor: &mut Cursor<D>, copy: usize) -> Result<u32, Error> {
        let mut b = [0u8; 4];
        let len = if self.fat32 { 4 } else { 2 };
        cursor
            .read_at(self.fat1[copy], &mut b[..len])
            .map_err(|_| Error::Io)?;
        Ok(u32::from_le_bytes(b))
    }

    /// Whether any copy says the volume was not cleanly unmounted or saw I/O errors.
    pub(crate) fn dirty<D: DiskWrite>(&self, cursor: &mut Cursor<D>) -> Result<bool, Error> {
        let (clean, no_errors) = self.masks();
        for copy in 0..self.copies {
            let v = self.fat1(cursor, copy)?;
            if v & clean == 0 || v & no_errors == 0 {
                return Ok(true);
            }
        }
        if let Some(at) = self.state {
            let mut b = [0u8; 1];
            cursor.read_at(at, &mut b).map_err(|_| Error::Io)?;
            if b[0] & STATE_DIRTY != 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Set (`dirty`) or clear the marks in every place, then put them on the disk.
    pub(crate) fn mark<D: DiskWrite>(
        &self,
        cursor: &mut Cursor<D>,
        dirty: bool,
    ) -> Result<(), Error> {
        let (clean, _) = self.masks();
        let len = if self.fat32 { 4 } else { 2 };
        for copy in 0..self.copies {
            let v = self.fat1(cursor, copy)?;
            let v = if dirty { v & !clean } else { v | clean };
            cursor
                .write_at(self.fat1[copy], &v.to_le_bytes()[..len])
                .map_err(|_| Error::Io)?;
        }
        if let Some(at) = self.state {
            let mut b = [0u8; 1];
            cursor.read_at(at, &mut b).map_err(|_| Error::Io)?;
            b[0] = if dirty {
                b[0] | STATE_DIRTY
            } else {
                b[0] & !STATE_DIRTY
            };
            cursor.write_at(at, &b).map_err(|_| Error::Io)?;
        }
        cursor.sync().map_err(|_| Error::Io)
    }
}

fn map(error: FatError) -> Error {
    match error {
        FatError::AlreadyExists => Error::Exists,
        FatError::DirectoryNotEmpty => Error::NotEmpty,
        FatError::NoFreeSpace | FatError::DirectoryFull => Error::Full,
        FatError::InvalidFilename | FatError::InvalidShortFilename => Error::BadName,
        other => crate::fat::map(other),
    }
}

/// Names Windows cannot open or delete normally: reserved device names (with any extension)
/// and a trailing dot or space.
pub(crate) fn windows_name_ok(name: &str) -> bool {
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = |s: &str| s.eq_ignore_ascii_case(stem);
    let reserved = ["CON", "PRN", "AUX", "NUL"].iter().any(|r| upper(r))
        || (stem.len() == 4
            && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    !reserved
}

/// The parent's components and the last name of `parts`, checked for writing.
fn split_last<'a, 'p>(parts: &'p [&'a str]) -> Result<(&'p [&'a str], &'a str), Error> {
    let (name, parent) = parts.split_last().ok_or(Error::BadPath)?;
    if !windows_name_ok(name) {
        return Err(Error::BadName);
    }
    Ok((parent, name))
}

impl<D: DiskWrite> FatFs<D> {
    /// Open for writing: refuse a dirty volume, mark it dirty on the disk, then mount.
    pub(crate) fn open_writable(mut cursor: Cursor<D>) -> Result<(Self, Info), Error> {
        let flags = Flags::read(&mut cursor)?;
        if flags.dirty(&mut cursor)? {
            return Err(Error::Dirty);
        }
        // Mount once before marking, so a volume the crate cannot read is never touched.
        let probe = FatVolume::open(cursor).map_err(map)?;
        let label = String::from(probe.volume_info().volume_label().trim_end());
        let mut cursor = probe.into_inner();
        flags.mark(&mut cursor, true)?;
        cursor.rewind();
        let volume = FatVolumeBuilder::new(cursor)
            .time_provider(&CLOCK)
            .open()
            .map_err(map)?;
        Ok((
            FatFs {
                volume,
                writable: Some(Writable {
                    flags,
                    damaged: false,
                }),
            },
            Info {
                kind: Kind::Fat,
                label: if label == "NO NAME" {
                    String::new()
                } else {
                    label
                },
                dirty: false,
            },
        ))
    }

    fn state(&mut self) -> Result<&mut Writable, Error> {
        self.writable.as_mut().ok_or(Error::ReadOnly)
    }

    /// Run a change; a failure after it may have written leaves the volume marked dirty.
    fn change<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, Error>) -> Result<T, Error> {
        self.state()?;
        let result = f(self);
        if let (Err(e), Some(w)) = (&result, self.writable.as_mut())
            && !matches!(
                e,
                Error::NotFound
                    | Error::Exists
                    | Error::BadName
                    | Error::BadPath
                    | Error::NotADirectory
                    | Error::IsADirectory
                    | Error::NotEmpty
            )
        {
            w.damaged = true;
        }
        result
    }

    /// Create file `parts` (which must not exist) with the bytes `source` gives, until it
    /// gives 0. Returns the size written.
    pub(crate) fn create_file(
        &mut self,
        parts: &[&str],
        source: &mut dyn FnMut(&mut [u8]) -> Result<usize, Error>,
        progress: &dyn Fn(),
    ) -> Result<u64, Error> {
        let (parent, name) = split_last(parts)?;
        self.change(|fs| {
            let dir = fs.dir_of(parent)?;
            let entry = fs.volume.create_file(&dir, name).map_err(map)?;
            let mut writer = fs.volume.write_file(&entry).map_err(map)?;
            let mut buf = alloc::vec![0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                let n = source(&mut buf)?;
                if n == 0 {
                    break;
                }
                let mut done = 0;
                while done < n {
                    match writer.write(&buf[done..n]).map_err(map)? {
                        0 => return Err(Error::Io),
                        k => done += k,
                    }
                }
                total += n as u64;
                progress();
            }
            writer.finish().map_err(map)?;
            Ok(total)
        })
    }

    pub(crate) fn create_dir(&mut self, parts: &[&str]) -> Result<(), Error> {
        let (parent, name) = split_last(parts)?;
        self.change(|fs| {
            let dir = fs.dir_of(parent)?;
            fs.volume.create_dir(&dir, name).map(|_| ()).map_err(map)
        })
    }

    /// Delete a file or an empty directory.
    pub(crate) fn remove(&mut self, parts: &[&str]) -> Result<(), Error> {
        self.change(|fs| match fs.resolve(parts)? {
            Node::Root => Err(Error::BadPath),
            Node::Entry(entry) => fs.volume.delete(&entry).map_err(map),
        })
    }

    fn dir_of(&self, parts: &[&str]) -> Result<hadris_fat::sync::FatDir<'_, Cursor<D>>, Error> {
        let node = self.resolve(parts)?;
        if let Node::Entry(e) = &node
            && !e.is_directory()
        {
            return Err(Error::NotADirectory);
        }
        self.dir(&node).map_err(|e| match e {
            Error::IsADirectory => Error::NotADirectory,
            e => e,
        })
    }

    /// Put everything on the disk and, if no change failed half-way, clear the dirty mark.
    /// Returns the disk, and whether the volume was left marked dirty.
    pub(crate) fn close(self) -> Result<(Cursor<D>, bool), Error> {
        let FatFs { volume, writable } = self;
        volume.flush().map_err(map)?;
        let mut cursor = volume.into_inner();
        cursor.sync().map_err(|_| Error::Io)?;
        let Some(w) = writable else {
            return Ok((cursor, false));
        };
        if w.damaged {
            return Ok((cursor, true));
        }
        w.flags.mark(&mut cursor, false)?;
        Ok((cursor, false))
    }
}

use alloc::string::String;

/// The write state of a [`FatFs`] opened with [`FatFs::open_writable`].
pub(crate) struct Writable {
    flags: Flags,
    damaged: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for t in [0i64, 315_532_800, 1_797_575_400, 951_868_799, 4_354_819_199] {
            let (y, mo, d, h, mi, s) = unix_to_civil(t);
            assert_eq!(crate::civil_to_unix(y, mo, d, h, mi, s), Some(t), "{t}");
        }
    }

    #[test]
    fn windows_names() {
        for ok in [
            "a.txt",
            "CONFIG.SYS",
            "COM0",
            "com10",
            "LPTX",
            ".hidden",
            "x y.z",
        ] {
            assert!(windows_name_ok(ok), "{ok}");
        }
        for bad in [
            "CON",
            "con.txt",
            "NUL.tar.gz",
            "Com1",
            "lpt9.log",
            "a.",
            "a ",
            "AUX .x",
        ] {
            assert!(!windows_name_ok(bad), "{bad}");
        }
    }
}
