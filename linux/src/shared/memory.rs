// SPDX-License-Identifier: MIT OR Apache-2.0

//! Files that are only memory (`memfd_create`, and those in [`folders`](super::folders)). The group has them, so they never reach the host's disk,
//! and programs map the same pages.

use super::ring::Words;
use crate::{HostError, Kind, Metadata, Node};
use alloc::collections::BTreeMap;
use core::ops::Range;
use linux_raw_sys::general as raw;

/// In the number of every such file or folder, and in no other [`Node`].
pub(super) const MARK: Node = 1 << 63;
/// Pieces start at multiples of this.
const STEP: u64 = 64 << 10;
/// The longest piece. More makes the next one.
const LONGEST: u64 = 32 << 20;
const SEALS: u32 = raw::F_SEAL_SEAL
    | raw::F_SEAL_SHRINK
    | raw::F_SEAL_GROW
    | raw::F_SEAL_WRITE
    | raw::F_SEAL_FUTURE_WRITE
    | raw::F_SEAL_EXEC;
const EXECUTE: u16 = 0o111;

/// Whether the group has this file or folder in memory, and not the host.
pub fn is_in_memory(node: Node) -> bool {
    node & MARK != 0
}

/// Memory of the host's that programs can map. It is given back when this is dropped, also what they have
/// mapped of it.
pub trait Memory: Sized {
    /// Memory for a pipe between two processes.
    type Ring: Words;
    /// `None` without room.
    fn new_ring() -> Option<Self::Ring>;
    /// `len` zeros, a multiple of 64 KiB. `None` without room.
    fn new(len: u64) -> Option<Self>;
    /// `at` and what follows are inside, here and in `write`.
    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), HostError>;
    fn write(&self, at: u64, data: &[u8]) -> Result<(), HostError>;
    /// Programs that can write there cannot any more.
    fn take_writers(&mut self);
}

/// A part of a file that is there. What is between the pieces reads as zeros.
struct Piece<M> {
    len: u64,
    memory: M,
}

struct File<M> {
    /// The process that made it, which its pieces count for.
    maker: Option<u32>,
    /// How often programs hold it.
    holds: u32,
    /// How many names it has. It is there until it has none and nobody holds it.
    names: u32,
    size: u64,
    permissions: u16,
    modified: u64,
    /// Linux `F_SEAL_*`.
    seals: u32,
    /// It is for the graphics card: all of it is there, and it never gets another size.
    fixed: bool,
    /// By where they start. They do not overlap.
    pieces: BTreeMap<u64, Piece<M>>,
}

impl<M: Memory> File<M> {
    /// The piece that `at` is in, and where it starts.
    fn piece(&self, at: u64) -> Option<(u64, &Piece<M>)> {
        let (&start, piece) = self.pieces.range(..=at).next_back()?;
        (at.saturating_sub(start) < piece.len).then_some((start, piece))
    }

    /// The same, made if it is not there. A new one goes on to `end` if it can, and to `wish` if there is
    /// room for that. `may` is how many more the file may get.
    fn make(
        &mut self,
        at: u64,
        end: u64,
        wish: u64,
        may: &mut usize,
    ) -> Result<(u64, &mut Piece<M>), HostError> {
        let start = match self.piece(at) {
            Some((start, _)) => start,
            None => {
                *may = may.checked_sub(1).ok_or(HostError::NoMemory)?;
                let start = at.saturating_sub(at % STEP);
                let next = self.pieces.range(at..).next().map_or(u64::MAX, |(s, _)| *s);
                // The next one starts at a multiple of `STEP` too.
                let until = |end: u64| {
                    let len = end.saturating_sub(start).clamp(1, LONGEST);
                    len.next_multiple_of(STEP).min(next.saturating_sub(start))
                };
                let piece = |len| M::new(len).map(|memory| Piece { len, memory });
                let made = piece(until(wish)).or_else(|| piece(until(end)));
                self.pieces.insert(start, made.ok_or(HostError::NoMemory)?);
                start
            }
        };
        let piece = self.pieces.get_mut(&start).ok_or(HostError::Io)?;
        Ok((start, piece))
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<usize, HostError> {
        let len = self.size.saturating_sub(offset).min(out.len() as u64) as usize;
        let mut out = out.get_mut(..len).unwrap_or_default();
        let mut at = offset;
        while !out.is_empty() {
            let (end, piece) = match self.piece(at) {
                Some((start, piece)) => (start.saturating_add(piece.len), Some((start, piece))),
                None => {
                    let next = self.pieces.range(at..).next();
                    (next.map_or(u64::MAX, |(start, _)| *start), None)
                }
            };
            let n = end.saturating_sub(at).min(out.len() as u64) as usize;
            let (now, rest) = out.split_at_mut_checked(n).ok_or(HostError::Io)?;
            match piece {
                Some((start, piece)) => piece.memory.read(at.saturating_sub(start), now)?,
                None => now.fill(0),
            }
            (at, out) = (at.saturating_add(n as u64), rest);
        }
        Ok(len)
    }

    /// Whether all of it is in pieces.
    fn has(&self, mut at: u64, end: u64) -> bool {
        while at < end {
            match self.piece(at) {
                Some((start, piece)) => at = start.saturating_add(piece.len),
                None => return false,
            }
        }
        true
    }

    fn write(&mut self, offset: u64, data: &[u8], mut may: usize) -> Result<usize, HostError> {
        let end = offset.saturating_add(data.len() as u64);
        if end > i64::MAX as u64 {
            return Err(HostError::TooLarge);
        }
        if self.seals & (raw::F_SEAL_WRITE | raw::F_SEAL_FUTURE_WRITE) != 0
            || end > self.size && self.seals & raw::F_SEAL_GROW != 0
        {
            return Err(HostError::Sealed);
        }
        // A file that is written little by little gets larger and larger pieces, not many small ones.
        let half = self.pieces.values().map(|piece| piece.len / 2).sum();
        let wish = end.max(offset.saturating_add(half));
        let (mut at, mut rest) = (offset, data);
        while !rest.is_empty() {
            let (start, piece) = match self.make(at, end, wish, &mut may) {
                Ok(made) => made,
                Err(_) if at > offset => break,
                Err(e) => return Err(e),
            };
            let within = at.saturating_sub(start);
            let n = piece.len.saturating_sub(within).min(rest.len() as u64) as usize;
            let (now, later) = rest.split_at_checked(n).ok_or(HostError::Io)?;
            piece.memory.write(within, now)?;
            (at, rest) = (at.saturating_add(n as u64), later);
            self.size = self.size.max(at);
        }
        Ok(at.saturating_sub(offset) as usize)
    }

    fn set_size(&mut self, size: u64) -> Result<(), HostError> {
        let sealed = match size {
            _ if size < self.size => raw::F_SEAL_SHRINK,
            _ if size > self.size => raw::F_SEAL_GROW,
            _ => 0,
        };
        if self.seals & sealed != 0 {
            return Err(HostError::Sealed);
        }
        // What is cut off is zeros if the file grows again. The pieces stay: programs may have mapped them.
        // Also behind the end, where a program can have written to its pages.
        for (&start, piece) in &self.pieces {
            let from = size.saturating_sub(start);
            zero(&piece.memory, from..piece.len)?;
        }
        self.size = size;
        Ok(())
    }

    fn add_seals(&mut self, seals: u32) -> Result<(), HostError> {
        if seals & !SEALS != 0 {
            return Err(HostError::BadName);
        }
        if self.seals & raw::F_SEAL_SEAL != 0 {
            return Err(HostError::Sealed);
        }
        self.seals |= seals;
        if seals & raw::F_SEAL_WRITE != 0 {
            let pieces = self.pieces.values_mut();
            pieces.for_each(|piece| piece.memory.take_writers());
        }
        Ok(())
    }
}

fn zero(memory: &impl Memory, range: Range<u64>) -> Result<(), HostError> {
    const ZEROS: [u8; 4096] = [0; 4096];
    let mut at = range.start;
    while at < range.end {
        let len = range.end.saturating_sub(at).min(ZEROS.len() as u64);
        memory.write(at, ZEROS.get(..len as usize).unwrap_or_default())?;
        at = at.saturating_add(len);
    }
    Ok(())
}

pub struct Memories<M> {
    files: BTreeMap<Node, File<M>>,
    made: u64,
    /// How many pieces there can be in all files together.
    most: usize,
}

impl<M> Default for Memories<M> {
    fn default() -> Self {
        Memories {
            files: BTreeMap::new(),
            made: 0,
            most: usize::MAX,
        }
    }
}

impl<M: Memory> Memories<M> {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// From now on. Those that are there stay.
    pub fn set_most(&mut self, pieces: usize) {
        self.most = pieces;
    }

    /// How many pieces there are.
    pub fn pieces(&self) -> usize {
        self.files.values().map(|file| file.pieces.len()).sum()
    }

    /// How many more the files of `maker` may get. Nobody gets more than three times what is left for the others, so
    /// one that takes all it can never takes everything.
    fn may_make(&self, maker: Option<u32>) -> usize {
        let own = self.files.values().filter(|file| file.maker == maker);
        let own: usize = own.map(|file| file.pieces.len()).sum();
        let left = self.most.saturating_sub(self.pieces());
        left.saturating_mul(3).saturating_sub(own).div_ceil(4)
    }

    /// The same for the maker of this file, or 0 if it has everything from `at` to `end`.
    fn may_grow(&self, node: Node, at: u64, end: u64) -> Result<usize, HostError> {
        let file = self.files.get(&node).ok_or(HostError::NotFound)?;
        let has_all = file.has(at, end);
        Ok(if has_all {
            0
        } else {
            self.may_make(file.maker)
        })
    }

    /// An empty file, held once. `maker` is the process that it is for, `None` for the group itself.
    pub fn create(&mut self, maker: Option<u32>, permissions: u16, seals: u32, now: u64) -> Node {
        self.add(maker, permissions, seals, now, [1, 0])
    }

    /// An empty file with one name that nobody holds. As on Linux, it cannot be sealed.
    pub fn create_named(&mut self, maker: u32, permissions: u16, now: u64) -> Node {
        self.add(Some(maker), permissions, raw::F_SEAL_SEAL, now, [0, 1])
    }

    /// A file of `size` zeros, a multiple of 64 KiB, held once. All its memory is there from the start, piece after piece, and it
    /// never gets another size.
    pub fn create_fixed(&mut self, maker: u32, size: u64) -> Result<Node, HostError> {
        if size == 0 || !size.is_multiple_of(STEP) {
            return Err(HostError::BadName);
        }
        let mut may = self.may_make(Some(maker));
        let node = self.create(Some(maker), 0o600, 0, 0);
        let made = self.file(node).and_then(|file| {
            let mut at = 0;
            while at < size {
                let (start, piece) = file.make(at, size, size, &mut may)?;
                at = start.saturating_add(piece.len);
            }
            (file.size, file.fixed) = (size, true);
            file.seals = raw::F_SEAL_SEAL | raw::F_SEAL_SHRINK | raw::F_SEAL_GROW;
            Ok(())
        });
        if let Err(e) = made {
            self.release(node);
            return Err(e);
        }
        Ok(node)
    }

    /// Whether it is from [`Memories::create_fixed`].
    pub fn is_fixed(&self, node: Node) -> bool {
        self.files.get(&node).is_some_and(|file| file.fixed)
    }

    fn add(
        &mut self,
        maker: Option<u32>,
        permissions: u16,
        seals: u32,
        now: u64,
        [holds, names]: [u32; 2],
    ) -> Node {
        let node = MARK | self.made;
        self.made = self.made.wrapping_add(1);
        let file = File {
            maker,
            holds,
            names,
            size: 0,
            permissions,
            modified: now,
            seals: seals & SEALS,
            fixed: false,
            pieces: BTreeMap::new(),
        };
        self.files.insert(node, file);
        node
    }

    fn file(&mut self, node: Node) -> Result<&mut File<M>, HostError> {
        self.files.get_mut(&node).ok_or(HostError::NotFound)
    }

    pub fn hold(&mut self, node: Node) {
        if let Ok(file) = self.file(node) {
            file.holds = file.holds.saturating_add(1);
        }
    }

    pub fn release(&mut self, node: Node) {
        if let Ok(file) = self.file(node) {
            file.holds = file.holds.saturating_sub(1);
            self.drop_unused(node);
        }
    }

    pub fn add_name(&mut self, node: Node) -> Result<(), HostError> {
        let file = self.file(node)?;
        // One that has lost its last name does not get another.
        if file.names == 0 {
            return Err(HostError::NotFound);
        }
        file.names = file.names.saturating_add(1);
        Ok(())
    }

    pub fn lose_name(&mut self, node: Node) {
        if let Ok(file) = self.file(node) {
            file.names = file.names.saturating_sub(1);
            self.drop_unused(node);
        }
    }

    fn drop_unused(&mut self, node: Node) {
        let file = self.files.get(&node);
        if file.is_some_and(|file| file.holds == 0 && file.names == 0) {
            self.files.remove(&node);
        }
    }

    pub fn metadata(&mut self, node: Node) -> Result<Metadata, HostError> {
        let file = self.file(node)?;
        Ok(Metadata {
            kind: Kind::File,
            size: file.size,
            permissions: file.permissions,
            links: file.names,
            modified: file.modified,
            to_read: false,
        })
    }

    pub fn read(&mut self, node: Node, offset: u64, out: &mut [u8]) -> Result<usize, HostError> {
        self.file(node)?.read(offset, out)
    }

    pub fn write(&mut self, node: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        let end = offset.saturating_add(data.len() as u64);
        let may = self.may_grow(node, offset, end)?;
        self.file(node)?.write(offset, data, may)
    }

    pub fn set_size(&mut self, node: Node, size: u64) -> Result<(), HostError> {
        self.file(node)?.set_size(size)
    }

    pub fn set_permissions(&mut self, node: Node, permissions: u16) -> Result<(), HostError> {
        let file = self.file(node)?;
        if file.seals & raw::F_SEAL_EXEC != 0 && (file.permissions ^ permissions) & EXECUTE != 0 {
            return Err(HostError::Sealed);
        }
        file.permissions = permissions;
        Ok(())
    }

    pub fn set_modified(&mut self, node: Node, time: u64) -> Result<(), HostError> {
        self.file(node)?.modified = time;
        Ok(())
    }

    pub fn seals(&mut self, node: Node) -> Result<u32, HostError> {
        self.file(node).map(|file| file.seals)
    }

    pub fn add_seals(&mut self, node: Node, seals: u32) -> Result<(), HostError> {
        self.file(node)?.add_seals(seals)
    }

    /// The memory of the file at `at`, for a program that maps `len` bytes from there: where in the file
    /// it starts, how long it is, and the memory. It can end before the program's pages do. It can also be
    /// behind the end of the file, which may grow later.
    pub fn map(
        &mut self,
        node: Node,
        at: u64,
        len: u64,
        writable: bool,
    ) -> Result<(u64, u64, &mut M), HostError> {
        let end = at.saturating_add(len);
        // Only the first piece is wanted.
        let mut may = self.may_grow(node, at, at.saturating_add(1))?;
        let file = self.file(node)?;
        // A program that had its pages before `F_SEAL_FUTURE_WRITE` keeps them, also in its children. The
        // library lets nobody map new ones.
        if writable && file.seals & raw::F_SEAL_WRITE != 0 {
            return Err(HostError::Sealed);
        }
        let (start, piece) = file.make(at, end, end, &mut may)?;
        Ok((start, piece.len, &mut piece.memory))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::shared::ring::WORDS;
    use core::sync::atomic::AtomicU64;
    use proptest::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::vec::Vec;

    thread_local! {
        /// The bytes that there is room for.
        pub static ROOM: Cell<u64> = const { Cell::new(u64::MAX) };
    }

    pub struct Bytes(RefCell<Vec<u8>>, bool);

    /// In the tests all processes are in one thread.
    #[derive(Clone)]
    pub struct RingWords(pub Rc<[AtomicU64; WORDS]>);

    impl Words for RingWords {
        fn words(&self) -> &[AtomicU64; WORDS] {
            &self.0
        }
    }

    impl Memory for Bytes {
        type Ring = RingWords;

        fn new_ring() -> Option<RingWords> {
            Some(RingWords(Rc::new([const { AtomicU64::new(0) }; WORDS])))
        }

        fn new(len: u64) -> Option<Bytes> {
            assert!(len > 0 && len <= LONGEST && len.is_multiple_of(STEP));
            ROOM.set(ROOM.get().checked_sub(len)?);
            Some(Bytes(vec![0; len as usize].into(), false))
        }

        fn read(&self, at: u64, out: &mut [u8]) -> Result<(), HostError> {
            out.copy_from_slice(&self.0.borrow()[at as usize..][..out.len()]);
            Ok(())
        }

        fn write(&self, at: u64, data: &[u8]) -> Result<(), HostError> {
            self.0.borrow_mut()[at as usize..][..data.len()].copy_from_slice(data);
            Ok(())
        }

        fn take_writers(&mut self) {
            self.1 = true;
        }
    }

    fn one() -> (Memories<Bytes>, Node) {
        let mut files = Memories::default();
        let node = files.create(None, 0o777, 0, 5);
        (files, node)
    }

    #[test]
    fn pieces() {
        let (mut files, node) = one();
        assert!(is_in_memory(node) && !is_in_memory(1));
        // A window's pixels are one piece, and what is added to them another.
        files.set_size(node, 1_000_000).unwrap();
        let (start, len, _) = files.map(node, 0, 1_000_000, true).unwrap();
        assert_eq!((start, len), (0, 16 * STEP));
        let (start, len, _) = files.map(node, 999_424, 4096, true).unwrap();
        assert_eq!((start, len), (0, 16 * STEP));
        let (start, len, _) = files.map(node, 16 * STEP + 4096, 2 * STEP, true).unwrap();
        assert_eq!((start, len), (16 * STEP, 3 * STEP));
        // One in front of another ends there.
        let (mut files, node) = one();
        files.map(node, 3 * STEP, 1, false).unwrap();
        let (start, len, _) = files.map(node, STEP, 10 * STEP, false).unwrap();
        assert_eq!((start, len), (STEP, 2 * STEP));
        let (_, len, _) = files.map(node, 1 << 40, u64::MAX, false).unwrap();
        assert_eq!(len, LONGEST);
        // Many small writes do not make many pieces.
        let (mut files, node) = one();
        for i in 0..4096 {
            assert_eq!(files.write(node, i * 4096, &[1; 4096]), Ok(4096));
        }
        let pieces = files.files[&node].pieces.len();
        assert!(pieces < 20, "{pieces} pieces");
    }

    #[test]
    fn without_room() {
        let (mut files, node) = one();
        ROOM.set(5 * STEP);
        assert_eq!(files.write(node, 0, &[1; 4 * STEP as usize]), Ok(4 << 16));
        // Less than it wants, but enough.
        assert_eq!(files.write(node, 4 * STEP, b"x"), Ok(1));
        assert_eq!(files.write(node, 5 * STEP - 1, b"xyz"), Ok(1));
        assert_eq!(files.write(node, 5 * STEP, b"yz"), Err(HostError::NoMemory));
        assert_eq!(files.metadata(node).unwrap().size, 5 * STEP);
        assert!(files.map(node, 5 * STEP, 1, true).is_err());
        ROOM.set(u64::MAX);
        let end = i64::MAX as u64;
        assert_eq!(files.write(node, end, b"x"), Err(HostError::TooLarge));
    }

    #[test]
    fn nobody_takes_every_piece() {
        let mut files = Memories::<Bytes>::default();
        files.set_most(40);
        let take_all = |maker, files: &mut Memories<Bytes>| {
            let mut got = 0;
            loop {
                let node = files.create(Some(maker), 0, 0, 0);
                match files.write(node, 0, b"x") {
                    Ok(_) => got += 1,
                    Err(e) => {
                        assert_eq!(e, HostError::NoMemory);
                        files.release(node);
                        return got;
                    }
                }
            }
        };
        assert_eq!(take_all(1, &mut files), 30);
        // What it has goes on working.
        let first = MARK;
        assert_eq!(files.write(first, 1, b"y"), Ok(1));
        assert!(files.map(first, 0, 1, true).is_ok());
        assert_eq!(files.write(first, STEP, b"y"), Err(HostError::NoMemory));
        assert_eq!(
            files.map(first, STEP, 1, true).err(),
            Some(HostError::NoMemory)
        );
        // The next ones get something too, and it none of that.
        assert_eq!(take_all(2, &mut files), 8);
        assert_eq!(take_all(3, &mut files), 2);
        assert_eq!(take_all(1, &mut files), 0);
        assert_eq!(files.pieces(), 40);
        // What one gives back is for the others.
        files.release(first);
        assert_eq!(take_all(1, &mut files), 0);
        assert_eq!(take_all(4, &mut files), 1);
    }

    #[test]
    fn seals() {
        let (mut files, node) = one();
        files.write(node, 0, b"text").unwrap();
        files.add_seals(node, raw::F_SEAL_GROW).unwrap();
        assert_eq!(files.write(node, 3, b"xy"), Err(HostError::Sealed));
        assert_eq!(files.write(node, 3, b"x"), Ok(1));
        assert_eq!(files.set_size(node, 5), Err(HostError::Sealed));
        assert_eq!(files.add_seals(node, 64), Err(HostError::BadName));
        files.map(node, 0, 1, true).unwrap();
        files.add_seals(node, raw::F_SEAL_WRITE).unwrap();
        assert!(files.files[&node].pieces[&0].memory.1);
        assert_eq!(files.write(node, 0, b"x"), Err(HostError::Sealed));
        assert!(files.map(node, 0, 1, true).is_err());
        assert!(files.map(node, 0, 1, false).is_ok());
        files.set_size(node, 2).unwrap();
        files
            .add_seals(node, raw::F_SEAL_SHRINK | raw::F_SEAL_SEAL)
            .unwrap();
        assert_eq!(files.set_size(node, 1), Err(HostError::Sealed));
        assert_eq!(files.set_size(node, 2), Ok(()));
        assert_eq!(files.add_seals(node, 0), Err(HostError::Sealed));
        assert_eq!(files.seals(node), Ok(0b1111));
        let node = files.create(None, 0o666, raw::F_SEAL_EXEC, 0);
        assert_eq!(files.set_permissions(node, 0o700), Err(HostError::Sealed));
        assert_eq!(files.set_permissions(node, 0o600), Ok(()));
    }

    #[test]
    fn a_file_goes_with_its_last_holder() {
        let (mut files, node) = one();
        files.hold(node);
        files.release(node);
        assert!(files.metadata(node).is_ok());
        files.release(node);
        assert_eq!(files.metadata(node), Err(HostError::NotFound));
        // Somebody guesses numbers.
        files.hold(node);
        files.release(node);
        assert_ne!(files.create(None, 0, 0, 0), node);
    }

    proptest! {
        /// The same as in one long vector.
        #[test]
        fn contents(changes in prop::collection::vec((0u8..4, 0..9 * STEP, 1..3 * STEP), 1..30)) {
            let (mut files, node) = one();
            let mut wanted: Vec<u8> = Vec::new();
            for (i, (what, at, len)) in changes.into_iter().enumerate() {
                match what {
                    0 => {
                        files.set_size(node, at).unwrap();
                        wanted.resize(at as usize, 0);
                    }
                    1 => {
                        files.map(node, at, len, true).unwrap();
                    }
                    _ => {
                        let data = vec![i as u8 + 1; len as usize];
                        prop_assert_eq!(files.write(node, at, &data), Ok(data.len()));
                        let end = data.len() + at as usize;
                        wanted.resize(wanted.len().max(end), 0);
                        wanted[at as usize..end].copy_from_slice(&data);
                    }
                }
                let mut found = vec![7; wanted.len() + 1];
                prop_assert_eq!(files.read(node, 0, &mut found), Ok(wanted.len()));
                prop_assert!(found[..wanted.len()] == wanted[..]);
                let from = (at as usize).min(wanted.len());
                let n = files.read(node, at, &mut found).unwrap();
                prop_assert!(found[..n] == wanted[from..]);
            }
        }
    }
}
