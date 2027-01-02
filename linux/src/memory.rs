// SPDX-License-Identifier: MIT OR Apache-2.0

//! The library's own map of the program's address space.
//!
//! Every mapping is made here, so the map is what decides whether a pointer from the program is
//! good (`EFAULT` if not) and where the next mapping fits.

use crate::shared::is_in_memory;
use crate::{Errno, Files, Host, HostError, Node, Protection};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

pub const PAGE: u64 = 4096;
/// The end of user addresses on x86-64 Linux.
const USER_END: u64 = 0x7FFF_FFFF_F000;
/// `vm.max_map_count`. Linux itself has 65,530, which is too few for some games, so Fedora, Ubuntu and Arch have this number too.
const MAX_AREAS: usize = 1 << 20;
/// Copies between the program and the library go through a buffer of at most this size.
pub const CHUNK: u64 = 128 * 1024;
/// How much of a file is loaded when the program touches one page of it.
const PART: u64 = 64 * 1024;
/// Shorter mappings are loaded at once: a few faults would take longer than that.
const LOAD_AT_ONCE: u64 = 4 * PART;
/// Programs ask for more than this at once without using most of it: every thread has a stack of some MiB, and V8 makes 512 MiB for
/// code ready in every process. So pages without contents in a longer mapping are made when the program touches them, as on Linux,
/// and there can be too little memory then. Shorter ones are there when the call returns.
const LARGE: u64 = 1 << 20;
/// How much is made then. With 2 MiB, Steam's sign-in window took 1.6 GiB of such memory, with this 1.1, and it uses 0.7.
const LARGE_PART: u64 = 256 << 10;
/// Up to this a program is taken at its word: it gets nothing if there is not as much left now, and can still do something about it.
/// Whoever asks for more only wants the addresses, so then it only has to be less than the machine has.
const MEANT: u64 = 32 << 20;

pub type Range = core::ops::Range<u64>;

pub fn align_down(addr: u64) -> u64 {
    addr & !(PAGE - 1)
}

pub fn align_up(addr: u64) -> Option<u64> {
    addr.checked_next_multiple_of(PAGE)
}

/// What the program may do with a mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    /// What the pages allow now.
    now: Protection,
    /// The program was promised to write and to execute here. A page allows one of them at a time
    /// (W^X, ADR-0015), and [`AddressSpace::switch`] changes which.
    both: bool,
}

impl Access {
    pub const WRITE_AND_EXECUTE: Access = Access {
        now: Protection::ReadWrite,
        both: true,
    };

    /// What it allows all the time.
    pub fn only(self) -> Option<Protection> {
        (!self.both).then_some(self.now)
    }

    pub fn writable(self) -> bool {
        self.both || self.now.writable()
    }
}

impl From<Protection> for Access {
    fn from(now: Protection) -> Access {
        Access { now, both: false }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Use {
    Program(Access),
    /// Mapped for the program, which cannot change that.
    Fixed(Access),
    /// Not the program's: the library's own code and memory.
    Reserved,
}

#[derive(Clone, Copy, Debug)]
struct Area {
    end: u64,
    usage: Use,
    /// The file whose pages these are, for all programs that map it.
    file: Option<SharedFile>,
    /// The host has no pages here yet, and what they will hold.
    unloaded: Option<Contents>,
    /// The pages are the file's, which other programs change in their memory, and the program sees that. The host has them
    /// only to read. The program gets a page of its own when it writes there, or runs code: no page that another program can
    /// write to is ever code (ADR-0015).
    follows: Option<Unloaded>,
}

/// What pages hold when the program first touches them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Contents {
    Zeros,
    File(Unloaded),
}

impl Contents {
    fn skip(self, by: u64) -> Contents {
        match self {
            Contents::Zeros => Contents::Zeros,
            Contents::File(file) => Contents::File(file.skip(by)),
        }
    }

    fn file(self) -> Option<Unloaded> {
        match self {
            Contents::Zeros => None,
            Contents::File(file) => Some(file),
        }
    }

    /// As [`Unloaded::read`].
    fn read(self, host: &mut impl Host, by: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        match self {
            Contents::Zeros => {
                buf.fill(0);
                Ok(buf.len())
            }
            Contents::File(file) => file.read(host, by, buf),
        }
    }
}

impl Area {
    fn new(end: u64, usage: Use) -> Area {
        Area {
            end,
            usage,
            file: None,
            unloaded: None,
            follows: None,
        }
    }

    /// The file that this holds.
    fn node(&self) -> Option<Node> {
        let later = self.unloaded.and_then(Contents::file).or(self.follows);
        let shared = self.file.map(|file| file.node);
        shared.or(later.map(|file| file.node))
    }
}

/// A part of a file that the program gets a copy of when it touches it (ADR-0061).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unloaded {
    pub node: Node,
    /// Where in the file the first page is, a multiple of the page size.
    pub offset: u64,
    /// The program sees zeros from here on in the file. Without it, pages after the end of the file cannot be used.
    pub zeros_from: Option<u64>,
}

impl Unloaded {
    fn skip(self, by: u64) -> Unloaded {
        Unloaded {
            offset: self.offset.saturating_add(by),
            ..self
        }
    }

    /// The bytes from `by` on. Returns how many of them there are, with the zeros.
    fn read(self, host: &mut impl Host, by: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        let from = self.offset.saturating_add(by);
        let wanted = self
            .zeros_from
            .map_or(u64::MAX, |end| end.saturating_sub(from));
        let wanted = wanted.min(buf.len() as u64) as usize;
        let mut done = 0;
        while let Some(rest) = buf.get_mut(done..wanted).filter(|rest| !rest.is_empty()) {
            let at = from.saturating_add(done as u64);
            let n = host.files().read_file(self.node, at, rest)?;
            if n == 0 {
                break;
            }
            done = done.saturating_add(n);
        }
        buf.get_mut(done..).unwrap_or_default().fill(0);
        Ok(match self.zeros_from {
            Some(_) => buf.len(),
            None => done,
        })
    }
}

/// What a call answers when it cannot write to the program's memory because of that.
fn not_loaded(missing: Missing) -> Errno {
    match missing {
        Missing::Memory => Errno::ENOMEM,
        _ => Errno::EFAULT,
    }
}

/// Why pages of a file are not there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Missing {
    /// Nothing is left to load at that address.
    Nothing,
    /// The file ends before it, or could not be read (`SIGBUS`).
    Contents,
    Memory,
}

/// Pages of a file that all programs share (`MAP_SHARED`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SharedFile {
    pub node: Node,
    /// Where in the file the first page is.
    pub offset: u64,
    /// The program opened the file for writing.
    pub writable: bool,
}

impl SharedFile {
    /// The pages from `by` bytes further on.
    fn skip(self, by: u64) -> SharedFile {
        SharedFile {
            offset: self.offset.saturating_add(by),
            ..self
        }
    }
}

/// Something mapped for the program.
#[derive(Clone, Debug)]
pub struct Mapping {
    pub range: Range,
    pub prot: Protection,
    pub file: Option<SharedFile>,
    /// The host has pages here.
    pub loaded: bool,
}

/// `EFAULT` for a buffer that reaches beyond user addresses. Linux checks this before anything else,
/// also when the buffer is empty.
pub fn check_user(addr: u64, len: u64) -> Result<(), Errno> {
    if addr.checked_add(len).is_some_and(|end| end <= USER_END) {
        Ok(())
    } else {
        Err(Errno::EFAULT)
    }
}

/// Where `map` may put a new mapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Place {
    /// Anywhere; the address is a wish.
    Any(u64),
    /// Exactly there, replacing what is mapped.
    Replace(u64),
    /// Exactly there, only if nothing is mapped (`MAP_FIXED_NOREPLACE`).
    Free(u64),
}

#[derive(Clone, Debug)]
pub struct AddressSpace {
    bounds: Range,
    areas: BTreeMap<u64, Area>,
    brk_start: u64,
    brk: u64,
    /// Where the program's arguments are, each with a zero after it. It may write over them.
    pub(crate) arguments: Range,
    /// Where the numbers for the clock are (`vdso.rs`), 0 for nowhere.
    clock: u64,
    /// Some mapping was not loaded at once.
    loads_later: bool,
    /// [`LARGE`], but less in tests.
    large: u64,
}

impl AddressSpace {
    /// The program may use `bounds` except the `reserved` ranges, all page-aligned.
    pub fn new(bounds: Range, reserved: &[Range]) -> AddressSpace {
        let mut space = AddressSpace {
            bounds,
            areas: BTreeMap::new(),
            brk_start: 0,
            brk: 0,
            arguments: 0..0,
            clock: 0,
            loads_later: false,
            large: LARGE,
        };
        for range in reserved {
            space.reserve(range.clone());
        }
        space
    }

    /// Everything that is mapped for the program.
    pub fn mappings(&self) -> impl Iterator<Item = Mapping> {
        self.areas
            .iter()
            .filter_map(|(start, area)| match area.usage {
                Use::Program(access) | Use::Fixed(access) => Some(Mapping {
                    range: *start..area.end,
                    prot: access.now,
                    file: area.file,
                    loaded: area.unloaded.is_none(),
                }),
                Use::Reserved => None,
            })
    }

    /// Keep the program out of `range`, except where something is mapped already.
    pub fn reserve(&mut self, range: Range) {
        if range.start < range.end && self.is_free(&range) {
            self.areas
                .insert(range.start, Area::new(range.end, Use::Reserved));
        }
    }

    /// The numbers for the clock are at `addr`. The program cannot change these `len` bytes of mappings from now on, so
    /// the library can always write there.
    pub fn keep_clock(&mut self, addr: u64, len: u64) {
        self.clock = addr;
        let range = addr..addr.saturating_add(len);
        for (start, area) in self.cut(&range) {
            if let Use::Program(access) = area.usage {
                let area = Area::new(area.end, Use::Fixed(access));
                self.areas.insert(start, area);
            }
        }
    }

    pub fn clock(&self) -> Option<u64> {
        (self.clock != 0).then_some(self.clock)
    }

    /// The areas that touch `range`, in increasing order.
    fn touching(&self, range: &Range) -> impl Iterator<Item = (u64, Area)> {
        // An area that starts before the range can reach into it.
        let first = self
            .areas
            .range(..=range.start)
            .next_back()
            .map_or(range.start, |(start, _)| *start);
        let from = range.start;
        self.areas
            .range(first..range.end.max(first))
            .map(|(s, a)| (*s, *a))
            .filter(move |(_, a)| a.end > from)
    }

    /// How many bytes from `addr`, at most `len`, the program may read (or write).
    pub fn accessible(&self, addr: u64, len: u64, write: bool) -> u64 {
        let end = addr.saturating_add(len);
        let mut at = addr;
        for (start, area) in self.touching(&(addr..end)) {
            let ok = match area.usage {
                Use::Program(access) if write => access.writable(),
                Use::Program(access) => access.now.readable(),
                Use::Fixed(access) => !write && access.now.readable(),
                Use::Reserved => false,
            };
            if start > at || !ok {
                break;
            }
            at = area.end;
        }
        at.min(end).saturating_sub(addr)
    }

    /// The program's bytes from `addr` up to a zero, or `limit` bytes if none of them is zero.
    pub fn read_text(&self, host: &mut impl Host, addr: u64, limit: u64) -> Result<Vec<u8>, Errno> {
        let mut text = Vec::new();
        while (text.len() as u64) < limit {
            let at = addr.saturating_add(text.len() as u64);
            // The text may be the last thing in mapped memory.
            let want = limit.saturating_sub(text.len() as u64).min(256);
            let have = self.accessible(at, want, false);
            if have == 0 {
                return Err(Errno::EFAULT);
            }
            let start = text.len();
            text.resize(start.saturating_add(have as usize), 0);
            let part = text.get_mut(start..).unwrap_or_default();
            self.read(host, at, part)?;
            if let Some(end) = part.iter().position(|b| *b == 0) {
                text.truncate(start.saturating_add(end));
                break;
            }
        }
        Ok(text)
    }

    pub fn read(&self, host: &mut impl Host, addr: u64, buf: &mut [u8]) -> Result<(), Errno> {
        if self.accessible(addr, buf.len() as u64, false) != buf.len() as u64 {
            return Err(Errno::EFAULT);
        }
        if !self.loads_later {
            return Ok(host.read_memory(addr, buf)?);
        }
        // What is not loaded stays so.
        let end = addr.saturating_add(buf.len() as u64);
        let mut rest = buf;
        for (start, area) in self.touching(&(addr..end)) {
            let from = start.max(addr);
            let len = area.end.min(end).saturating_sub(from) as usize;
            let (part, others) = core::mem::take(&mut rest)
                .split_at_mut_checked(len)
                .ok_or(Errno::EFAULT)?;
            rest = others;
            match area.unloaded {
                None => host.read_memory(from, part)?,
                Some(contents) => {
                    let there = contents.read(host, from.saturating_sub(start), part)? as u64;
                    let last = from.saturating_add(there);
                    // The rest of the last page is zeros.
                    if align_up(last).is_none_or(|last| last < from.saturating_add(len as u64)) {
                        return Err(Errno::EFAULT);
                    }
                }
            }
        }
        Ok(())
    }

    /// Load what is missing of `range`, for the library to write there.
    fn load(&mut self, host: &mut impl Host, range: &Range) -> Result<(), Errno> {
        if !self.loads_later {
            return Ok(());
        }
        self.load_missing(host, range)?;
        let follows = |(_, area): (u64, Area)| area.follows.is_some();
        if self.touching(range).any(follows) {
            let pages = align_down(range.start)..align_up(range.end).ok_or(Errno::EFAULT)?;
            self.make_own(host, &pages).map_err(not_loaded)?;
        }
        Ok(())
    }

    fn load_missing(&mut self, host: &mut impl Host, range: &Range) -> Result<(), Errno> {
        let missing = |space: &Self| {
            let mut areas = space.touching(range);
            areas.find(|(_, area)| area.unloaded.is_some())
        };
        while let Some((start, _)) = missing(self) {
            self.load_part(host, start.max(range.start))
                .map_err(not_loaded)?;
        }
        Ok(())
    }

    /// The program writes to `at`, or runs code there: give it a page of its own if it had one that follows the file, which
    /// allows neither. `may` says which of the two its mapping has to allow. Returns whether it had one.
    pub fn take_own(
        &mut self,
        host: &mut impl Host,
        at: u64,
        may: fn(Protection) -> bool,
    ) -> Result<bool, Missing> {
        let page = align_down(at)..align_down(at).saturating_add(PAGE);
        let Some((start, area)) = self.touching(&page).next() else {
            return Ok(false);
        };
        let allowed = matches!(area.usage, Use::Program(access) if may(access.now));
        if area.follows.is_none() || !allowed {
            return Ok(false);
        }
        // The program gets more than the page if there would be too many mappings.
        let may_cut = self.areas.len().saturating_add(2) <= MAX_AREAS;
        let range = if may_cut { page } else { start..area.end };
        self.make_own(host, &range).map(|()| true)
    }

    /// Copy those of the pages in `range` that follow a file, so that they are the program's.
    fn make_own(&mut self, host: &mut impl Host, range: &Range) -> Result<(), Missing> {
        self.stop_following(host, range)
            .map_err(|_| Missing::Memory)?;
        let mut at = range.start;
        while at < range.end {
            let area = self.touching(&(at..range.end)).next();
            let Some((start, area)) = area else { break };
            at = at.max(start);
            if let Some(Contents::File(_)) = area.unloaded {
                self.load_as(host, at, false)?;
            }
            // What was loaded can end before the area did.
            let there = self.touching(&(at..at.saturating_add(1))).next();
            at = there.map_or(area.end, |(_, area)| area.end);
        }
        self.join(range);
        Ok(())
    }

    /// The pages in `range` that follow a file are gone, to be loaded again.
    fn stop_following(&mut self, host: &mut impl Host, range: &Range) -> Result<(), HostError> {
        for (start, area) in self.cut(range) {
            if let Some(file) = area.follows {
                host.unmap(start, area.end.saturating_sub(start))?;
                let area = Area {
                    unloaded: Some(Contents::File(file)),
                    follows: None,
                    ..area
                };
                self.areas.insert(start, area);
            }
        }
        Ok(())
    }

    /// Whether the host has a page at `addr` that allows what the program wants, which `may` says of an access. Only known
    /// for a program that has mappings that are loaded later.
    pub fn is_loaded(&self, addr: u64, may: fn(Protection) -> bool) -> bool {
        let area = self.touching(&(addr..addr.saturating_add(1))).next();
        self.loads_later
            && area.is_some_and(|(_, area)| match area.usage {
                Use::Program(access) => {
                    may(access.now) && area.unloaded.is_none() && area.file.is_none()
                }
                _ => false,
            })
    }

    /// The program touched `at`: load the part around it, if that was all that was missing.
    pub fn load_part(&mut self, host: &mut impl Host, at: u64) -> Result<(), Missing> {
        self.load_as(host, at, true)
    }

    /// As [`Self::load_part`]. `may_follow`: the pages can be the file's, if other programs change them there.
    fn load_as(&mut self, host: &mut impl Host, at: u64, may_follow: bool) -> Result<(), Missing> {
        let area = self.touching(&(at..at.saturating_add(1))).next();
        let Some((start, area)) = area else {
            return Err(Missing::Nothing);
        };
        let (Some(contents), Use::Program(access)) = (area.unloaded, area.usage) else {
            return Err(Missing::Nothing);
        };
        if !access.now.readable() || self.areas.len().saturating_add(2) > MAX_AREAS {
            return Err(Missing::Nothing);
        }
        let Contents::File(file) = contents else {
            let from = at.saturating_sub(at % LARGE_PART);
            let range = from.max(start)..from.saturating_add(LARGE_PART).min(area.end);
            return self
                .fill_in(host, &range, access)
                .map_err(|_| Missing::Memory);
        };
        let may_follow = may_follow && !access.both;
        // A file in memory is there anyway, so all of it at once: the host can have only so many mappings of the same memory.
        if may_follow && file.zeros_from.is_none() && is_in_memory(file.node) {
            let size = host.files().metadata(file.node).map_or(0, |m| m.size);
            let there = align_up(size.saturating_sub(file.offset)).unwrap_or(u64::MAX);
            let range = start..start.saturating_add(there).min(area.end);
            let len = range.end.saturating_sub(start);
            if range.contains(&at)
                && host
                    .map_changing(start, len, file.node, file.offset)
                    .is_ok()
            {
                self.is_there(&range);
                self.follow(&range, file);
                return Ok(());
            }
        }
        // The same parts of the file for every program, wherever they are mapped.
        let wanted = file.offset.saturating_add(at.saturating_sub(start));
        let first = wanted.saturating_sub(wanted % PART).max(file.offset);
        let from = start.saturating_add(first.saturating_sub(file.offset));
        let len = PART.saturating_sub(first % PART);
        let len = len.min(area.end.saturating_sub(from));
        let pages =
            |there: u64, most| from.saturating_add(align_up(there).unwrap_or(most).min(most));
        let until = |there| pages(there, len);
        let all_of_file = file
            .zeros_from
            .is_none_or(|end| first.saturating_add(len) <= end);
        // More at once if the host has it anyway.
        let more = LARGE_PART.saturating_sub(first % PART);
        let more = more.min(area.end.saturating_sub(from));
        let has_more = |end| first.saturating_add(more) <= end;
        let most = match file.zeros_from.is_none_or(has_more) {
            true => more,
            false => len,
        };
        let same = if all_of_file {
            host.map_same(from, most, access.now, file.node, first)
        } else {
            Err(HostError::NotSupported)
        };
        let follows = same.is_err()
            && all_of_file
            && may_follow
            && host.map_changing(from, len, file.node, first).is_ok();
        let range = match same {
            Ok(there) => from..pages(there, most),
            Err(HostError::NoMemory) => return Err(Missing::Memory),
            Err(_) if follows => {
                let size = host.files().metadata(file.node).map_or(0, |m| m.size);
                let there = until(size.saturating_sub(first));
                if there < from.saturating_add(len) {
                    host.unmap(there, from.saturating_add(len).saturating_sub(there))
                        .map_err(|_| Missing::Memory)?;
                }
                from..there
            }
            Err(_) => {
                let mut data = alloc::vec![0; len as usize];
                let there = file
                    .read(host, from.saturating_sub(start), &mut data)
                    .map_err(|_| Missing::Contents)?;
                let range = from..until(there as u64);
                if !range.contains(&at) {
                    return Err(Missing::Contents);
                }
                data.truncate(range.end.saturating_sub(from) as usize);
                host.map_filled(from, &data, access.now)
                    .map_err(|e| match e {
                        HostError::NoMemory => Missing::Memory,
                        _ => Missing::Contents,
                    })?;
                range
            }
        };
        if !range.is_empty() {
            self.is_there(&range);
        }
        if follows {
            self.follow(&range, file.skip(from.saturating_sub(start)));
        }
        if !self.maps(file.node) {
            host.files().release(file.node);
        }
        if range.contains(&at) {
            Ok(())
        } else {
            Err(Missing::Contents)
        }
    }

    /// The pages of `range`, which the host has now, are those of `file`.
    fn follow(&mut self, range: &Range, file: Unloaded) {
        for (start, area) in self.cut(range) {
            let follows = Some(file.skip(start.saturating_sub(range.start)));
            self.areas.insert(start, Area { follows, ..area });
        }
        self.join(range);
    }

    /// Make the pages of `range`, which are to be zeros.
    fn fill_in(
        &mut self,
        host: &mut impl Host,
        range: &Range,
        access: Access,
    ) -> Result<(), HostError> {
        let len = range.end.saturating_sub(range.start);
        host.map(range.start, len, access.now)?;
        self.is_there(range);
        Ok(())
    }

    fn is_there(&mut self, range: &Range) {
        for (start, area) in self.cut(range) {
            let loaded = Area {
                unloaded: None,
                ..area
            };
            self.areas.insert(start, loaded);
        }
        self.join(range);
    }

    /// Whether `len` bytes without contents are only made when the program touches them. As on Linux there can never
    /// be more than the machine has.
    fn is_made_later(&self, host: &mut impl Host, len: u64, access: Access) -> Result<bool, Errno> {
        let later = len > self.large && host.can_map_filled();
        if later && access.now != Protection::None {
            // 0 if the host does not know.
            let [total, free] = host.memory();
            let most = if len > MEANT { total } else { free };
            if total != 0 && len > most {
                return Err(Errno::ENOMEM);
            }
        }
        Ok(later)
    }

    pub fn write(&mut self, host: &mut impl Host, addr: u64, data: &[u8]) -> Result<(), Errno> {
        if self.accessible(addr, data.len() as u64, true) != data.len() as u64 {
            return Err(Errno::EFAULT);
        }
        let range = addr..addr.saturating_add(data.len() as u64);
        self.load(host, &range)?;
        self.switch(host, range, Protection::ReadWrite)?;
        Ok(host.write_memory(addr, data)?)
    }

    /// Replace the number at `addr` by what `change` makes of it, in one step for the other threads. Returns
    /// what was there. `change` can be asked several times; with `None` everything stays.
    pub fn update(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        change: impl Fn(u32) -> Option<u32>,
    ) -> Result<u32, Errno> {
        let end = addr.saturating_add(4);
        if !addr.is_multiple_of(4) || self.accessible(addr, 4, true) != 4 {
            return Err(Errno::EFAULT);
        }
        self.load(host, &(addr..end))?;
        self.switch(host, addr..end, Protection::ReadWrite)?;
        let mut there = [0; 4];
        host.read_memory(addr, &mut there)?;
        let mut old = u32::from_le_bytes(there);
        while let Some(new) = change(old) {
            let found = host.exchange(addr, old, new)?;
            if found == old {
                break;
            }
            old = found;
        }
        Ok(old)
    }

    /// Whether the program has something at `addr`, with or without access to it.
    pub fn is_mapped(&self, addr: u64) -> bool {
        self.touching(&(addr..addr.saturating_add(1)))
            .any(|(_, area)| matches!(area.usage, Use::Program(_)))
    }

    /// Whether the program was promised to write and to execute at `addr`.
    pub fn is_both(&self, addr: u64) -> bool {
        self.touching(&(addr..addr.saturating_add(1)))
            .any(|(_, area)| matches!(area.usage, Use::Program(access) if access.both))
    }

    /// Let the pages around `range` that the program may write and execute allow `now`.
    pub fn switch(
        &mut self,
        host: &mut impl Host,
        range: Range,
        now: Protection,
    ) -> Result<(), Errno> {
        let other = Use::Program(Access {
            now: match now {
                Protection::ReadWrite => Protection::ReadExecute,
                _ => Protection::ReadWrite,
            },
            both: true,
        });
        let pages = align_down(range.start)..align_up(range.end).ok_or(Errno::EFAULT)?;
        if !self.touching(&pages).any(|(_, area)| area.usage == other) {
            return Ok(());
        }
        if self.areas.len().saturating_add(2) > MAX_AREAS {
            return Err(Errno::ENOMEM);
        }
        for (start, area) in self.cut(&pages) {
            if area.usage == other {
                if area.unloaded.is_none() {
                    host.protect(start, area.end.saturating_sub(start), now)?;
                }
                let usage = Use::Program(Access { now, both: true });
                self.areas.insert(start, Area { usage, ..area });
            }
        }
        self.join(&pages);
        Ok(())
    }

    /// A page-aligned, not empty range inside the bounds.
    fn range(&self, addr: u64, len: u64) -> Option<Range> {
        let end = addr.checked_add(align_up(len)?)?;
        (addr.is_multiple_of(PAGE)
            && len != 0
            && self.bounds.start <= addr
            && end <= self.bounds.end)
            .then_some(addr..end)
    }

    fn is_free(&self, range: &Range) -> bool {
        self.touching(range).next().is_none()
    }

    fn touches_reserved(&self, range: &Range) -> bool {
        self.touching(range)
            .any(|(_, area)| !matches!(area.usage, Use::Program(_)))
    }

    /// The highest free range of `len` bytes, so mappings grow down from the top as on Linux.
    fn find_free(&self, len: u64) -> Option<Range> {
        let len = align_up(len)?;
        let mut top = self.bounds.end;
        for (start, area) in self.areas.iter().rev() {
            if top.checked_sub(area.end).is_some_and(|gap| gap >= len) {
                break;
            }
            top = top.min(*start);
        }
        let start = top.checked_sub(len)?;
        (start >= self.bounds.start).then_some(start..top)
    }

    /// Split the area around `at`, so that no area crosses it.
    fn split(&mut self, at: u64) {
        if let Some((start, area)) = self.areas.range_mut(..at).next_back()
            && area.end > at
        {
            let mut tail = *area;
            let by = at.saturating_sub(*start);
            tail.file = area.file.map(|file| file.skip(by));
            tail.unloaded = area.unloaded.map(|file| file.skip(by));
            tail.follows = area.follows.map(|file| file.skip(by));
            area.end = at;
            self.areas.insert(at, tail);
        }
    }

    /// The areas inside `range` as areas of their own, cut at its ends.
    fn cut(&mut self, range: &Range) -> Vec<(u64, Area)> {
        self.split(range.start);
        self.split(range.end);
        self.touching(range).collect()
    }

    /// Join neighbours with the same access around `range`, so the map stays small.
    fn join(&mut self, range: &Range) {
        let first = self
            .areas
            .range(..range.start)
            .next_back()
            .map_or(range.start, |(s, _)| *s);
        let starts: Vec<u64> = self
            .areas
            .range(first..=range.end)
            .map(|(s, _)| *s)
            .collect();
        let mut kept: Option<u64> = None;
        for start in starts {
            let Some(area) = self.areas.get(&start).copied() else {
                continue;
            };
            if let Some((from, before)) = kept.and_then(|k| Some((k, self.areas.get_mut(&k)?)))
                && before.end == start
                && before.usage == area.usage
                && before
                    .file
                    .map(|file| file.skip(start.saturating_sub(from)))
                    == area.file
                && before
                    .unloaded
                    .map(|file| file.skip(start.saturating_sub(from)))
                    == area.unloaded
                && before
                    .follows
                    .map(|file| file.skip(start.saturating_sub(from)))
                    == area.follows
            {
                before.end = area.end;
                self.areas.remove(&start);
            } else {
                kept = Some(start);
            }
        }
    }

    pub fn map(
        &mut self,
        host: &mut impl Host,
        place: Place,
        len: u64,
        access: impl Into<Access>,
    ) -> Result<u64, Errno> {
        let range = self.make_room(host, place, len)?;
        self.add(host, range, access.into())
    }

    /// Map pages that are there when this returns, however many, for the library to fill.
    pub fn map_to_fill(
        &mut self,
        host: &mut impl Host,
        place: Place,
        len: u64,
    ) -> Result<u64, Errno> {
        let start = self.map(host, place, len, Protection::ReadWrite)?;
        match self.load(host, &(start..start.saturating_add(len))) {
            Ok(()) => Ok(start),
            Err(e) => {
                self.unmap(host, start, len)?;
                Err(e)
            }
        }
    }

    /// Map pages of a file that all programs share. `ENOSYS` if the host cannot do it.
    pub fn map_file(
        &mut self,
        host: &mut impl Host,
        place: Place,
        len: u64,
        prot: Protection,
        file: SharedFile,
    ) -> Result<u64, Errno> {
        let range = self.make_room(host, place, len)?;
        let len = range.end.saturating_sub(range.start);
        host.map_file(range.start, len, prot, file)?;
        if !self.maps(file.node) {
            host.files().hold(file.node);
        }
        let mut area = Area::new(range.end, Use::Program(prot.into()));
        area.file = Some(file);
        self.areas.insert(range.start, area);
        self.join(&range);
        Ok(range.start)
    }

    /// Map pages that begin as a copy of a file, which is made when the program touches them, or at once if they are few.
    /// `None` if the host cannot do that.
    pub fn map_later(
        &mut self,
        host: &mut impl Host,
        place: Place,
        len: u64,
        prot: Protection,
        file: Unloaded,
    ) -> Result<Option<u64>, Errno> {
        if !host.can_map_filled() || !file.offset.is_multiple_of(PAGE) {
            return Ok(None);
        }
        let range = self.make_room(host, place, len)?;
        if !self.maps(file.node) {
            host.files().hold(file.node);
        }
        self.loads_later = true;
        let mut area = Area::new(range.end, Use::Program(prot.into()));
        area.unloaded = Some(Contents::File(file));
        self.areas.insert(range.start, area);
        self.join(&range);
        if len <= LOAD_AT_ONCE && prot.readable() {
            // Pages after the end of the file are an error only when the program touches them.
            if self.load(host, &range) == Err(Errno::ENOMEM) {
                self.unmap(host, range.start, len)?;
                return Err(Errno::ENOMEM);
            }
        }
        Ok(Some(range.start))
    }

    /// Whether pages of this file are mapped, or will be, which holds it once.
    fn maps(&self, node: Node) -> bool {
        self.areas.values().any(|area| area.node() == Some(node))
    }

    /// Whether the program can write to pages of this file, or make them so with `mprotect`.
    pub fn may_write_to(&self, node: Node) -> bool {
        let mut files = self.areas.values().filter_map(|area| area.file);
        files.any(|file| file.node == node && file.writable)
    }

    /// The files that the program still reads through its memory, and whether it can write to each.
    pub(crate) fn files(&self) -> impl Iterator<Item = (Node, bool)> {
        self.areas
            .values()
            .filter_map(|area| Some((area.node()?, area.file.is_some_and(|file| file.writable))))
    }

    /// Whether all pages from `addr` are mapped, and whether some of them are a file's that programs share.
    pub fn shares_file(&self, addr: u64, len: u64) -> Result<(bool, bool), Errno> {
        let end = align_up(len).and_then(|len| addr.checked_add(len));
        let range = addr..end.ok_or(Errno::ENOMEM)?;
        let file = |(_, area): (u64, Area)| area.file.is_some();
        let whole = self.covered(&range) == range.end;
        Ok((whole, !range.is_empty() && self.touching(&range).any(file)))
    }

    /// Hold the files that are mapped, or give them back, for one more program with these mappings.
    pub fn each_file(&self, mut with: impl FnMut(Node)) {
        let files = self.areas.values().filter_map(Area::node);
        files
            .collect::<BTreeSet<_>>()
            .into_iter()
            .for_each(&mut with);
    }

    /// Find the place for a mapping, and unmap what it replaces.
    fn make_room(&mut self, host: &mut impl Host, place: Place, len: u64) -> Result<Range, Errno> {
        if len == 0 {
            return Err(Errno::EINVAL);
        }
        // The two splits of a replacement add at most two areas, the mapping itself one.
        if self.areas.len().saturating_add(3) > MAX_AREAS {
            return Err(Errno::ENOMEM);
        }
        let range = match place {
            Place::Any(wish) => self
                .range(align_down(wish), len)
                .filter(|r| self.is_free(r))
                .or_else(|| self.find_free(len))
                .ok_or(Errno::ENOMEM)?,
            Place::Replace(addr) | Place::Free(addr) => {
                if !addr.is_multiple_of(PAGE) {
                    return Err(Errno::EINVAL);
                }
                // Not `EEXIST` above our part, although Linux has addresses there: Wine then tries them one by one.
                self.range(addr, len).ok_or(Errno::ENOMEM)?
            }
        };
        match place {
            Place::Free(_) if !self.is_free(&range) => return Err(Errno::EEXIST),
            Place::Replace(_) if self.touches_reserved(&range) => return Err(Errno::ENOMEM),
            Place::Replace(_) => self.remove(host, &range)?,
            _ => {}
        }
        Ok(range)
    }

    /// Map a code segment of a program file at `addr`, where nothing is mapped yet.
    pub fn map_code(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        at: u64,
        code: &[u8],
    ) -> Result<(), Errno> {
        let range = self.range(addr, len).ok_or(Errno::ENOMEM)?;
        if !self.is_free(&range) {
            return Err(Errno::EEXIST);
        }
        host.map_code(addr, range.end.saturating_sub(addr), at, code)?;
        self.insert(range, Protection::ReadExecute.into());
        Ok(())
    }

    /// Map a range that is known to be free.
    fn add(&mut self, host: &mut impl Host, range: Range, access: Access) -> Result<u64, Errno> {
        let (start, len) = (range.start, range.end.saturating_sub(range.start));
        if self.is_made_later(host, len, access)? {
            self.loads_later = true;
            let mut area = Area::new(range.end, Use::Program(access));
            area.unloaded = Some(Contents::Zeros);
            self.areas.insert(start, area);
            self.join(&range);
            return Ok(start);
        }
        host.map(start, len, access.now)?;
        self.insert(range, access);
        Ok(start)
    }

    fn insert(&mut self, range: Range, access: Access) {
        self.areas
            .insert(range.start, Area::new(range.end, Use::Program(access)));
        self.join(&range);
    }

    fn remove(&mut self, host: &mut impl Host, range: &Range) -> Result<(), Errno> {
        for (start, area) in self.cut(range) {
            if area.unloaded.is_none() {
                host.unmap(start, area.end.saturating_sub(start))?;
            }
            self.areas.remove(&start);
            if let Some(node) = area.node().filter(|node| !self.maps(*node)) {
                host.files().release(node);
            }
        }
        Ok(())
    }

    /// `munmap`: holes in the range are fine.
    pub fn unmap(&mut self, host: &mut impl Host, addr: u64, len: u64) -> Result<(), Errno> {
        let range = self.range(addr, len).ok_or(Errno::EINVAL)?;
        if self.touches_reserved(&range) {
            return Err(Errno::EINVAL);
        }
        if self.areas.len().saturating_add(2) > MAX_AREAS {
            return Err(Errno::ENOMEM);
        }
        self.remove(host, &range)
    }

    /// `mprotect`. With a hole in the range nothing changes (Linux changes the part before it).
    pub fn protect(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        len: u64,
        access: impl Into<Access>,
    ) -> Result<(), Errno> {
        let access = access.into();
        if !addr.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        if len == 0 {
            return Ok(());
        }
        let range = self.range(addr, len).ok_or(Errno::ENOMEM)?;
        if self.covered(&range) != range.end || self.areas.len().saturating_add(2) > MAX_AREAS {
            return Err(Errno::ENOMEM);
        }
        let allowed = |file: SharedFile| match access.now {
            Protection::ReadWrite => file.writable && !access.both,
            Protection::ReadExecute => false,
            Protection::None | Protection::Read => true,
        };
        if self
            .touching(&range)
            .filter_map(|(_, area)| area.file)
            .any(|file| !allowed(file))
        {
            return Err(Errno::EACCES);
        }
        if access.both {
            self.stop_following(host, &range)?;
        }
        for (start, area) in self.cut(&range) {
            let same = matches!(area.usage, Use::Program(old) if old.now == access.now);
            let len = area.end.saturating_sub(start);
            let mut area = area;
            match area.unloaded {
                // The program gets its own page when it writes or runs code there. Until then the
                // pages still show what others change: Wine lets old programs run code in all that they may read, also in
                // what `wineserver` tells them.
                None if area.follows.is_some()
                    && (access.now.writable() || access.now.executable()) =>
                {
                    host.protect(start, len, Protection::Read)?;
                }
                None if !same => host.protect(start, len, access.now)?,
                // A small part of a large mapping, which the program is going to use.
                Some(Contents::Zeros)
                    if access.now != Protection::None
                        && !self.is_made_later(host, len, access)? =>
                {
                    host.map(start, len, access.now)?;
                    area.unloaded = None;
                }
                _ => {}
            }
            let usage = Use::Program(access);
            self.areas.insert(start, Area { usage, ..area });
        }
        self.join(&range);
        Ok(())
    }

    /// `madvise(MADV_DONTNEED)`: the pages read as zero again.
    pub fn discard(&mut self, host: &mut impl Host, addr: u64, len: u64) -> Result<(), Errno> {
        if len == 0 {
            return Ok(());
        }
        let range = self.range(addr, len).ok_or(Errno::EINVAL)?;
        if self.covered(&range) != range.end {
            return Err(Errno::ENOMEM);
        }
        for (start, area) in self.cut(&range) {
            let len = area.end.saturating_sub(start);
            // What is in a file stays, and what is not there yet is zeros.
            if let (Use::Program(access), None, None) = (area.usage, area.file, area.unloaded)
                && area.follows.is_none()
            {
                host.unmap(start, len)?;
                self.areas.remove(&start);
                self.add(host, start..area.end, access)?;
            }
        }
        self.join(&range);
        Ok(())
    }

    /// The end of the program's mappings that follow each other from the start of `range`.
    fn covered(&self, range: &Range) -> u64 {
        let mut at = range.start;
        for (start, area) in self.touching(range) {
            if start > at || !matches!(area.usage, Use::Program(_)) {
                break;
            }
            at = area.end;
        }
        at.min(range.end)
    }

    /// `mremap` without a fixed target: shrink or grow in place, or move if `may_move`.
    pub fn remap(
        &mut self,
        host: &mut impl Host,
        addr: u64,
        old_len: u64,
        new_len: u64,
        may_move: bool,
    ) -> Result<u64, Errno> {
        let old = self.range(addr, old_len).ok_or(Errno::EINVAL)?;
        let new_len = align_up(new_len)
            .filter(|len| *len != 0)
            .ok_or(Errno::EINVAL)?;
        // One mapping, as Linux requires.
        let (access, file) = match self.touching(&old).next() {
            Some((
                start,
                Area {
                    end,
                    usage: Use::Program(access),
                    file,
                    ..
                },
            )) if start <= old.start && end >= old.end => (access, file),
            _ => return Err(Errno::EFAULT),
        };
        let new_end = addr.checked_add(new_len).ok_or(Errno::ENOMEM)?;
        if new_end <= old.end {
            if new_end < old.end {
                self.unmap(host, new_end, old.end.saturating_sub(new_end))?;
            }
            return Ok(addr);
        }
        if file.is_some() {
            return Err(Errno::ENOMEM);
        }
        // What comes from a file cannot go on as zeros in the same mapping.
        if self.touching(&old).any(|(_, area)| {
            area.follows.is_some() || area.unloaded.and_then(Contents::file).is_some()
        }) {
            self.load(host, &old)?;
        }
        let growth = old.end..new_end;
        if new_end <= self.bounds.end && self.is_free(&growth) {
            self.add(host, growth, access)?;
            return Ok(addr);
        }
        // The copy below needs to read the old pages and write the new ones.
        if !may_move || access.now != Protection::ReadWrite {
            return Err(Errno::ENOMEM);
        }
        let new = self.map(host, Place::Any(0), new_len, access)?;
        let copied = self
            .copy(host, old.clone(), new)
            .and_then(|()| self.remove(host, &old));
        if let Err(e) = copied {
            self.unmap(host, new, new_len)?;
            return Err(e);
        }
        Ok(new)
    }

    fn copy(&mut self, host: &mut impl Host, from: Range, to: u64) -> Result<(), Errno> {
        let mut buf = alloc::vec![0; CHUNK as usize];
        let mut at = from.start;
        while at < from.end {
            let n = from.end.saturating_sub(at).min(CHUNK);
            let range = at..at.saturating_add(n);
            // The new pages are zeros too.
            if !self
                .touching(&range)
                .any(|(_, area)| area.unloaded != Some(Contents::Zeros))
            {
                at = at.saturating_add(n);
                continue;
            }
            let part = buf.get_mut(..n as usize).ok_or(Errno::EFAULT)?;
            self.read(host, at, part)?;
            let done = at.saturating_sub(from.start);
            self.write(host, to.saturating_add(done), part)?;
            at = at.saturating_add(n);
        }
        Ok(())
    }

    /// The program break starts at `addr`, after the program's data.
    pub fn set_brk_start(&mut self, addr: u64) {
        self.brk_start = addr;
        self.brk = addr;
    }

    /// `brk`: the new break, or the old one if it cannot move there.
    pub fn set_brk(&mut self, host: &mut impl Host, wanted: u64) -> u64 {
        let (Some(old_end), Some(new_end)) = (align_up(self.brk), align_up(wanted)) else {
            return self.brk;
        };
        if wanted < self.brk_start || new_end > self.bounds.end {
            return self.brk;
        }
        let moved = if new_end > old_end {
            let range = old_end..new_end;
            self.is_free(&range) && self.add(host, range, Protection::ReadWrite.into()).is_ok()
        } else {
            new_end == old_end
                || self
                    .unmap(host, new_end, old_end.saturating_sub(new_end))
                    .is_ok()
        };
        if moved {
            self.brk = wanted;
        }
        self.brk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;
    use crate::host::testing::TestHost;
    use proptest::prelude::*;

    const LOW: u64 = 0x1_0000;
    const HIGH: u64 = 0x10_0000;
    const RW: Protection = Protection::ReadWrite;

    fn space() -> (AddressSpace, TestHost) {
        (
            AddressSpace::new(LOW..HIGH, core::slice::from_ref(&(0x8_0000..0x9_0000))),
            TestHost::default(),
        )
    }

    #[test]
    fn mappings_go_top_down_around_the_reserved_range() {
        let (mut m, mut h) = space();
        assert_eq!(m.map(&mut h, Place::Any(0), 1, RW), Ok(0xF_F000));
        assert_eq!(
            m.map(&mut h, Place::Any(0x2_0123), 0x1000, RW),
            Ok(0x2_0000)
        );
        assert_eq!(
            m.map(&mut h, Place::Any(0x2_0000), 0x1000, RW),
            Ok(0xF_E000)
        );
        // Fills the space above the reserved range exactly; the next one goes below it.
        assert_eq!(m.map(&mut h, Place::Any(0), 0x6_E000, RW), Ok(0x9_0000));
        assert_eq!(m.map(&mut h, Place::Any(0), 0x5_F000, RW), Ok(0x2_1000));
        assert_eq!(
            m.map(&mut h, Place::Any(0), 0x8_0000, RW),
            Err(Errno::ENOMEM)
        );
        assert_eq!(m.map(&mut h, Place::Any(0), 0, RW), Err(Errno::EINVAL));
        assert_eq!(
            m.map(&mut h, Place::Any(0), u64::MAX, RW),
            Err(Errno::ENOMEM)
        );
    }

    #[test]
    fn the_reserved_range_is_out_of_reach() {
        let (mut m, mut h) = space();
        assert_eq!(
            m.map(&mut h, Place::Replace(0x7_F000), 0x2000, RW),
            Err(Errno::ENOMEM)
        );
        assert_eq!(
            m.map(&mut h, Place::Free(0x8_F000), 0x1000, RW),
            Err(Errno::EEXIST)
        );
        assert_eq!(m.unmap(&mut h, 0x8_0000, 0x1000), Err(Errno::EINVAL));
        assert_eq!(m.protect(&mut h, 0x8_0000, 0x1000, RW), Err(Errno::ENOMEM));
        assert_eq!(
            m.remap(&mut h, 0x8_0000, 0x1000, 0x2000, true),
            Err(Errno::EFAULT)
        );
        assert_eq!(m.accessible(0x8_0000, 1, false), 0);
        assert!(h.pages.is_empty());
    }

    #[test]
    fn access_is_checked_across_neighbouring_mappings() {
        let (mut m, mut h) = space();
        m.map(&mut h, Place::Replace(0x2_0000), 0x3000, RW).unwrap();
        m.protect(&mut h, 0x2_1000, 0x1000, Protection::Read)
            .unwrap();
        assert_eq!(m.accessible(0x2_0FFF, 0x5000, false), 0x2001);
        assert_eq!(m.accessible(0x2_0FFF, 0x5000, true), 1);
        assert_eq!(m.accessible(u64::MAX, u64::MAX, false), 0);
        assert_eq!(m.accessible(0x2_0000, 0, false), 0);
        assert_eq!(m.write(&mut h, 0x2_0FF8, &[7; 9]), Err(Errno::EFAULT));
        assert_eq!(m.write(&mut h, 0x2_0FF8, &[7; 8]), Ok(()));
        let mut b = [0; 16];
        m.read(&mut h, 0x2_0FF0, &mut b).unwrap();
        assert_eq!(b, [0, 0, 0, 0, 0, 0, 0, 0, 7, 7, 7, 7, 7, 7, 7, 7]);
    }

    #[test]
    fn protect_needs_every_page_mapped() {
        let (mut m, mut h) = space();
        m.map(&mut h, Place::Replace(0x2_0000), 0x1000, RW).unwrap();
        m.map(&mut h, Place::Replace(0x2_2000), 0x1000, RW).unwrap();
        assert_eq!(
            m.protect(&mut h, 0x2_0000, 0x3000, Protection::None),
            Err(Errno::ENOMEM)
        );
        assert_eq!(m.accessible(0x2_0000, 0x1000, true), 0x1000);
        assert_eq!(m.protect(&mut h, 0x2_0001, 0x1000, RW), Err(Errno::EINVAL));
        assert_eq!(m.unmap(&mut h, 0x2_0000, 0x3000), Ok(()));
        assert!(h.pages.is_empty());
    }

    #[test]
    fn the_break_grows_shrinks_and_stops_at_a_mapping() {
        let (mut m, mut h) = space();
        m.set_brk_start(0x2_0800);
        m.map(&mut h, Place::Replace(0x2_0000), 0x1000, RW).unwrap();
        assert_eq!(m.set_brk(&mut h, 0), 0x2_0800);
        assert_eq!(m.set_brk(&mut h, 0x2_0900), 0x2_0900);
        assert_eq!(m.set_brk(&mut h, 0x2_2001), 0x2_2001);
        assert_eq!(m.accessible(0x2_0000, 0x9000, true), 0x3000);
        assert_eq!(m.set_brk(&mut h, 0x2_1000), 0x2_1000);
        assert_eq!(m.accessible(0x2_0000, 0x9000, true), 0x1000);
        m.map(&mut h, Place::Replace(0x2_3000), 0x1000, RW).unwrap();
        assert_eq!(m.set_brk(&mut h, 0x2_3001), 0x2_1000);
        assert_eq!(m.set_brk(&mut h, u64::MAX), 0x2_1000);
        assert_eq!(m.set_brk(&mut h, 0x2_07FF), 0x2_1000);
    }

    #[test]
    fn remap_keeps_the_contents_when_it_moves() {
        let (mut m, mut h) = space();
        let a = m.map(&mut h, Place::Replace(0x2_0000), 0x2000, RW).unwrap();
        m.write(&mut h, a + 0x1FFF, &[9]).unwrap();
        assert_eq!(m.remap(&mut h, a, 0x2000, 0x3000, false), Ok(a));
        m.map(&mut h, Place::Replace(0x2_3000), 0x1000, Protection::Read)
            .unwrap();
        assert_eq!(
            m.remap(&mut h, a, 0x3000, 0x4000, false),
            Err(Errno::ENOMEM)
        );
        let b = m.remap(&mut h, a, 0x3000, 0x4000, true).unwrap();
        assert_ne!(a, b);
        let mut byte = [0];
        m.read(&mut h, b + 0x1FFF, &mut byte).unwrap();
        assert_eq!((byte, m.accessible(a, 1, false)), ([9], 0));
        assert_eq!(m.remap(&mut h, b, 0x4000, 0x1000, false), Ok(b));
        assert_eq!(m.accessible(b, 0x4000, true), 0x1000);
    }

    /// A file in which each page begins with its number, and which ends in the middle of a page.
    fn file(h: &mut TestHost, pages: u64) -> Node {
        let root = h.tree.root();
        let node = h.tree.create(root, b"file", Kind::File, 0o644).unwrap();
        for page in 0..pages {
            h.tree.write_file(node, page * PAGE, &[page as u8]).unwrap();
        }
        node
    }

    fn whole(node: Node) -> Unloaded {
        Unloaded {
            node,
            offset: 0,
            zeros_from: None,
        }
    }

    #[test]
    fn only_what_is_touched_is_loaded() {
        let (mut m, mut h) = space();
        let node = file(&mut h, 100);
        let short = m.map_later(&mut h, Place::Any(0), LOAD_AT_ONCE, RW, whole(node));
        assert_eq!(h.pages.len() as u64 * PAGE, LOAD_AT_ONCE);
        m.unmap(&mut h, short.unwrap().unwrap(), LOAD_AT_ONCE)
            .unwrap();
        let at = LOW;
        let mapped = m.map_later(&mut h, Place::Replace(at), 100 * PAGE, RW, whole(node));
        assert_eq!(mapped, Ok(Some(at)));
        assert!(h.pages.is_empty());

        // The library reads without loading, and loads for writing.
        let mut byte = [0];
        m.read(&mut h, at + 90 * PAGE, &mut byte).unwrap();
        assert_eq!((byte, h.pages.len()), ([90], 0));
        m.write(&mut h, at + 20 * PAGE - 1, &[7, 8]).unwrap();
        assert_eq!(h.pages.len(), 16);
        m.read(&mut h, at + 20 * PAGE, &mut byte).unwrap();
        assert_eq!(byte, [8]);

        // The program touches the last page, which the file does not fill.
        assert_eq!(m.load_part(&mut h, at + 99 * PAGE + 5), Ok(()));
        assert_eq!(h.pages.len(), 16 + 4);
        let is_loaded = |page| m.is_loaded(at + page * PAGE, Protection::readable);
        assert!(is_loaded(99) && !is_loaded(95));
        assert_eq!(
            m.load_part(&mut h, at + 99 * PAGE),
            Err(Missing::Nothing),
            "loaded twice"
        );
        m.unmap(&mut h, at, 100 * PAGE).unwrap();
        assert!(h.pages.is_empty());
    }

    /// The host gives more than the part that the program touches, and that is not asked for again.
    #[test]
    fn several_parts_at_once() {
        let (mut m, mut h) = space();
        let node = file(&mut h, 100);
        let len = 110 * PAGE;
        m.map_later(
            &mut h,
            Place::Replace(LOW),
            len,
            Protection::Read,
            whole(node),
        )
        .unwrap();
        let is_loaded =
            |m: &AddressSpace, page| m.is_loaded(LOW + page * PAGE, Protection::readable);
        // Up to four, and no more than there are until something that is there already.
        h.same = Some(3);
        assert_eq!(m.load_part(&mut h, LOW + 33 * PAGE), Ok(()));
        assert_eq!(h.pages.len(), 64);
        assert!(!is_loaded(&m, 31) && is_loaded(&m, 32) && is_loaded(&m, 95) && !is_loaded(&m, 96));
        h.same = Some(3);
        assert_eq!(m.load_part(&mut h, LOW), Ok(()));
        assert_eq!(h.pages.len(), 96);
        // The end of the file.
        h.same = Some(3);
        assert_eq!(m.load_part(&mut h, LOW + 96 * PAGE), Ok(()));
        assert_eq!(h.pages.len(), 100);
        for page in [0, 31, 32, 99] {
            assert_eq!(h.pages[&(LOW + page * PAGE)].data[0], page as u8);
        }
        m.unmap(&mut h, LOW, len).unwrap();
        // Not over the end of what the file fills.
        let zeros = Unloaded {
            zeros_from: Some(40 * PAGE),
            ..whole(node)
        };
        m.map_later(&mut h, Place::Replace(LOW), len, Protection::Read, zeros)
            .unwrap();
        h.same = Some(3);
        assert_eq!(m.load_part(&mut h, LOW), Ok(()));
        assert_eq!(h.pages.len(), 16);
        m.unmap(&mut h, LOW, len).unwrap();
        assert!(h.pages.is_empty());
    }

    #[test]
    fn what_is_only_read_can_be_the_same_for_all() {
        let (mut m, mut h) = space();
        h.same = Some(0);
        let node = file(&mut h, 40);
        // From the third page of a part, and the end of the file is in the next.
        let part = Unloaded {
            offset: 2 * PAGE,
            ..whole(node)
        };
        let len = 70 * PAGE;
        m.map_later(&mut h, Place::Replace(LOW), len, Protection::Read, part)
            .unwrap();
        assert_eq!(m.load_part(&mut h, LOW + PAGE), Ok(()));
        assert_eq!((h.pages.len(), h.same), (14, Some(1)));
        assert_eq!(h.pages[&LOW].data[0], 2);
        // A program that opens it for writing goes on with what it has.
        m.protect(&mut h, LOW, PAGE, RW).unwrap();
        m.write(&mut h, LOW, &[9]).unwrap();
        assert_eq!((h.pages.len(), h.same), (14, Some(1)));
        let mut byte = [0];
        h.tree.read_file(node, 2 * PAGE, &mut byte).unwrap();
        assert_eq!(byte, [2]);
        // Pages 32 to 47 of the file, of which there are 8.
        let after = LOW + 38 * PAGE;
        assert_eq!(m.load_part(&mut h, after), Err(Missing::Contents));
        assert_eq!((h.pages.len(), h.same), (14 + 8, Some(2)));
        assert_eq!(m.load_part(&mut h, after - PAGE), Err(Missing::Nothing));
        let is_loaded = |at| m.is_loaded(at, Protection::readable);
        assert!(is_loaded(after - PAGE) && !is_loaded(after));
        // Nothing of the file is there.
        let far = LOW + 50 * PAGE;
        assert_eq!(m.load_part(&mut h, far), Err(Missing::Contents));
        assert_eq!(h.pages.len(), 14 + 8);
        h.full = true;
        assert_eq!(m.load_part(&mut h, LOW + 20 * PAGE), Err(Missing::Memory));
        assert_eq!(h.pages.len(), 14 + 8);
        h.full = false;
        m.unmap(&mut h, LOW, len).unwrap();
        assert!(h.pages.is_empty());

        // Also what the program can write to, but not what ends in zeros that are not the file's.
        h.same = Some(0);
        m.map_later(&mut h, Place::Replace(LOW), len, RW, whole(node))
            .unwrap();
        assert_eq!(m.load_part(&mut h, LOW), Ok(()));
        assert_eq!(h.same, Some(1));
        m.write(&mut h, LOW, &[9]).unwrap();
        h.same = Some(0);
        let zeros = Unloaded {
            zeros_from: Some(20 * PAGE + 1),
            ..whole(node)
        };
        m.map_later(
            &mut h,
            Place::Replace(LOW),
            len,
            Protection::ReadExecute,
            zeros,
        )
        .unwrap();
        assert_eq!(m.load_part(&mut h, LOW + 21 * PAGE), Ok(()));
        assert_eq!((h.pages[&(LOW + 21 * PAGE)].data[0], h.same), (0, Some(0)));
        assert_eq!(m.load_part(&mut h, LOW), Ok(()));
        assert_eq!(h.same, Some(1));
    }

    #[test]
    fn a_large_mapping_takes_only_the_memory_that_is_used() {
        let (mut m, mut h) = space();
        m.large = 0x1_0000;
        let at = m
            .map(&mut h, Place::Replace(LOW), 0x6_0000, Protection::None)
            .unwrap();
        assert_eq!(m.load_part(&mut h, at), Err(Missing::Nothing));
        // The whole of it, as V8 does.
        m.protect(&mut h, at, 0x6_0000, Access::WRITE_AND_EXECUTE)
            .unwrap();
        m.protect(&mut h, at, 0x6_0000, Protection::None).unwrap();
        assert!(h.pages.is_empty());

        // A small part is there at once.
        m.protect(&mut h, at + 0x1000, 0x1_0000, RW).unwrap();
        assert_eq!(h.pages.len(), 0x10);
        // Reading makes nothing, and a touch makes the part.
        m.protect(&mut h, at + 0x2_0000, 0x2_0000, RW).unwrap();
        let mut byte = [1];
        m.read(&mut h, at + 0x2_0000, &mut byte).unwrap();
        assert_eq!((byte, h.pages.len()), ([0], 0x10));
        assert!(!m.is_loaded(at + 0x2_0000, Protection::readable));
        assert_eq!(m.load_part(&mut h, at + 0x2_0000), Ok(()));
        // Up to where the next part begins.
        assert_eq!(h.pages.len(), 0x20);
        assert_eq!(m.load_part(&mut h, at + 0x3_0000), Ok(()));
        assert_eq!(h.pages.len(), 0x30);
        m.write(&mut h, at + 0x2_0000, &[7]).unwrap();
        // Given back, and zeros again.
        m.discard(&mut h, at + 0x2_0000, 0x2_0000).unwrap();
        m.read(&mut h, at + 0x2_0000, &mut byte).unwrap();
        assert_eq!((byte, h.pages.len()), ([0], 0x10));
        // It grows, and moves, without what was not used.
        m.map(&mut h, Place::Replace(0x9_0000), 0x3_0000, RW)
            .unwrap();
        let grown = m.remap(&mut h, 0x9_0000, 0x3_0000, 0x5_0000, false);
        assert_eq!((grown, h.pages.len()), (Ok(0x9_0000), 0x10));
        m.map(&mut h, Place::Replace(0xE_0000), 0x1000, RW).unwrap();
        m.unmap(&mut h, at, 0x6_0000).unwrap();
        let moved = m.remap(&mut h, 0x9_0000, 0x5_0000, 0x6_0000, true).unwrap();
        assert_eq!((moved, h.pages.len()), (0x2_0000, 1));
        m.unmap(&mut h, 0xE_0000, 0x1000).unwrap();
        m.unmap(&mut h, moved, 0x6_0000).unwrap();
        assert!(h.pages.is_empty());
        // The library writes to all of these without asking again.
        let full = m.map_to_fill(&mut h, Place::Any(0), 0x3_0000).unwrap();
        assert_eq!(h.pages.len(), 0x30);
        m.unmap(&mut h, full, 0x3_0000).unwrap();
        // More than the machine has.
        assert_eq!(
            m.is_made_later(&mut h, 2 << 30, RW.into()),
            Err(Errno::ENOMEM)
        );
        assert_eq!(
            m.is_made_later(&mut h, 2 << 30, Protection::None.into()),
            Ok(true)
        );
        // Less than that, but more than is left: not for a program that means it.
        for (len, free, is_there) in [
            (MEANT, MEANT, true),
            (MEANT, MEANT - 1, false),
            (MEANT + PAGE, 0, true),
        ] {
            h.taken = (1 << 29) - free;
            let made = m.is_made_later(&mut h, len, RW.into());
            assert_eq!(
                made,
                if is_there {
                    Ok(true)
                } else {
                    Err(Errno::ENOMEM)
                }
            );
        }
    }

    #[test]
    fn a_part_that_cannot_be_loaded_changes_nothing() {
        let (mut m, mut h) = space();
        let node = file(&mut h, 100);
        m.map_later(&mut h, Place::Replace(LOW), 100 * PAGE, RW, whole(node))
            .unwrap();
        h.tree.broken = Some(HostError::Io);
        assert_eq!(m.load_part(&mut h, LOW), Err(Missing::Contents));
        assert!(m.read(&mut h, LOW, &mut [0]).is_err());
        assert_eq!(m.write(&mut h, LOW, &[1]), Err(Errno::EFAULT));
        h.tree.broken = None;
        h.full = true;
        assert_eq!(m.load_part(&mut h, LOW), Err(Missing::Memory));
        assert_eq!(m.write(&mut h, LOW, &[1]), Err(Errno::ENOMEM));
        assert!(h.pages.is_empty());
        h.full = false;
        assert_eq!(m.load_part(&mut h, LOW + 3 * PAGE), Ok(()));
        assert_eq!(h.pages[&(LOW + 3 * PAGE)].data[0], 3);

        // The file is shorter now.
        h.tree.set_size(node, 50 * PAGE + 1).unwrap();
        assert_eq!(m.load_part(&mut h, LOW + 60 * PAGE), Err(Missing::Contents));
        assert_eq!(m.load_part(&mut h, LOW + 51 * PAGE), Err(Missing::Contents));
        assert_eq!(m.load_part(&mut h, LOW + 50 * PAGE), Ok(()));
        assert!(!h.pages.contains_key(&(LOW + 51 * PAGE)));
    }

    #[derive(Clone, Debug)]
    enum Op {
        MapLater(u64, u64, u64, Protection),
        Touch(u64),
        Map(Place, u64, Access),
        Unmap(u64, u64),
        Protect(u64, u64, Access),
        Switch(u64, u64, Protection),
        Remap(u64, u64, u64),
        Brk(u64),
    }

    fn op() -> impl Strategy<Value = Op> {
        let addr = || (LOW / PAGE..HIGH / PAGE).prop_map(|p| p * PAGE);
        let len = || 1..0x6000u64;
        let prot = || {
            prop_oneof![
                Just(Protection::None.into()),
                Just(Protection::Read.into()),
                Just(RW.into()),
                Just(Protection::ReadExecute.into()),
                Just(Access::WRITE_AND_EXECUTE),
            ]
        };
        let long = LOAD_AT_ONCE + 1..LOAD_AT_ONCE * 2;
        prop_oneof![
            (addr(), long, 0..40u64, prot())
                .prop_map(|(a, l, p, access)| Op::MapLater(a, l, p, access.now)),
            addr().prop_map(Op::Touch),
            addr().prop_map(Op::Touch),
            (addr(), len(), prot()).prop_map(|(a, l, p)| Op::Map(Place::Any(a), l, p)),
            (addr(), len(), prot()).prop_map(|(a, l, p)| Op::Map(Place::Replace(a), l, p)),
            (addr(), len(), prot()).prop_map(|(a, l, p)| Op::Map(Place::Free(a), l, p)),
            (addr(), len()).prop_map(|(a, l)| Op::Unmap(a, l)),
            (addr(), len(), prot()).prop_map(|(a, l, p)| Op::Protect(a, l, p)),
            (addr(), len(), len()).prop_map(|(a, l, n)| Op::Remap(a, l, n)),
            (addr(), len()).prop_map(|(a, l)| Op::Switch(a, l, RW)),
            (addr(), len()).prop_map(|(a, l)| Op::Switch(a, l, Protection::ReadExecute)),
            (LOW..HIGH).prop_map(Op::Brk),
        ]
    }

    proptest! {
        /// The test host panics on a double map, on an unmap of nothing and so on. After every
        /// step the library's map says the same as the host's pages.
        #[test]
        fn the_map_always_agrees_with_the_host(
            ops in proptest::collection::vec(op(), 1..60),
            same in any::<bool>(),
        ) {
            let (mut m, mut h) = space();
            h.same = same.then_some(0);
            m.large = 0x4000;
            m.set_brk_start(0x3_0000);
            let node = file(&mut h, 100);
            let later = |m: &AddressSpace, page: u64| m
                .touching(&(page..page + 1))
                .next()
                .and_then(|(start, area)| Some((area.unloaded?.skip(page - start), area.usage)));
            for op in ops {
                match op {
                    Op::MapLater(addr, len, page, prot) => {
                        let part = Unloaded { offset: page * PAGE, ..whole(node) };
                        let _ = m.map_later(&mut h, Place::Replace(addr), len, prot, part);
                    }
                    Op::Touch(addr) => {
                        let before = later(&m, addr);
                        if m.load_part(&mut h, addr).is_ok() {
                            let page = before.unwrap().0.file().map_or(0, |file| file.offset / PAGE);
                            prop_assert_eq!(h.pages[&addr].data[0], page as u8);
                            prop_assert_eq!(later(&m, addr), None);
                        }
                    }
                    Op::Map(place, len, prot) => drop(m.map(&mut h, place, len, prot)),
                    Op::Unmap(addr, len) => drop(m.unmap(&mut h, addr, len)),
                    Op::Protect(addr, len, prot) => drop(m.protect(&mut h, addr, len, prot)),
                    Op::Switch(addr, len, now) => {
                        let both = |m: &AddressSpace| (LOW..HIGH)
                            .step_by(PAGE as usize)
                            .filter(|page| m.is_both(*page))
                            .collect::<Vec<_>>();
                        let before = both(&m);
                        m.switch(&mut h, addr..addr + len, now).unwrap();
                        prop_assert_eq!(&both(&m), &before);
                        let end = align_up(addr + len).unwrap();
                        for page in before.iter().filter(|page| (addr..end).contains(page) && later(&m, **page).is_none()) {
                            prop_assert_eq!(h.pages[page].prot, now);
                        }
                    }
                    Op::Remap(addr, old, new) => drop(m.remap(&mut h, addr, old, new, true)),
                    Op::Brk(addr) => drop(m.set_brk(&mut h, addr)),
                }
                for page in (LOW..HIGH).step_by(PAGE as usize) {
                    let mut prot = h.pages.get(&page).map(|p| p.prot);
                    if let Some((_, Use::Program(access))) = later(&m, page) {
                        prop_assert_eq!(prot, None);
                        prot = Some(access.now);
                    }
                    prop_assert_eq!(m.accessible(page, 1, false) == 1, prot.is_some_and(Protection::readable));
                    prop_assert_eq!(m.accessible(page, 1, true) == 1, m.is_both(page) || prot.is_some_and(Protection::writable));
                    prop_assert!(prot.is_none() || !(0x8_0000..0x9_0000).contains(&page));
                }
                let areas: Vec<_> = m.areas.iter().collect();
                prop_assert!(areas.windows(2).all(|w| w[0].1.end <= *w[1].0));
            }
        }
    }
}
