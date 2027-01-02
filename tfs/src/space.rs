// SPDX-License-Identifier: MIT OR Apache-2.0
//! Utrymmesallokering i dataområdet.
//!
//! Format v0 har ingen egen struktur för ledigt utrymme på disken. Vid montering byggs
//! allokatorn upp från det som går att nå från överblocken i ringen ([`Allocator::from_reachable`]):
//! allt annat är ledigt. Det kan inte bli inkonsekvent med träden, eftersom det *är* träden.
//! Kostnaden är en genomgång vid montering; beständiga utrymmeskartor kan läggas till senare som
//! en funktionsflagga när pooler blir stora.
//!
//! **Memory.** All that the allocator remembers are sets of blocks (`blockset.rs`), whose size the disk's size
//! limits, not how much is stored or how it is spread. So a pool that can be mounted when it is empty can also be
//! mounted when it is full.
//!
//! **Fördröjd återanvändning.** Monteringen kan välja en äldre transaktion om den senaste är
//! skadad (pool.rs). Ett block som frigörs i transaktion `T` (den första vars träd inte längre
//! pekar på det) får därför inte skrivas över förrän transaktion `T + DEFER_TXGS` är bekräftad.
//! Då har varje överblock i ringen som kunde peka på blocket skrivits över i båda ringarna.
//!
//! **TRIM.** Ett block som släpps efter fördröjningen läggs först i en TRIM-kö (om TRIM är på)
//! och blir allokerbart först när anroparen har hämtat kön med [`Allocator::take_trim`]. Ett block
//! kan alltså aldrig kastas efter att det allokerats igen.
//!
//! **Lokalitet.** Allokeringen är "next-fit": nästa sökning börjar där den förra slutade. Block som
//! skrivs i samma transaktion hamnar därför i följd, vilket ger sekventiella skrivningar (bra för
//! både hårddiskar och flash) och håller ihop data som skrivs tillsammans.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;

use crate::blockset::BlockSet;
use crate::format::{RING_SLOTS, Region};

/// Antal transaktioner ett frigjort block väntar innan det kan återanvändas.
pub const DEFER_TXGS: u64 = RING_SLOTS as u64;

/// Ett allokerat område. Kan inte kopieras eller skapas utanför allokatorn, så samma allokering
/// kan inte frigöras två gånger av misstag. Block som läses från disken (pekare) frigörs med
/// [`Allocator::free_on_disk`], som kontrollerar mot allokatorns tillstånd.
#[derive(Debug, PartialEq, Eq)]
pub struct Extent {
    start: u64,
    len: u64,
}

impl Extent {
    /// Första blocket.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Antal block.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Alltid falskt: allokatorn lämnar aldrig ut tomma områden.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Fel från allokatorn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocError {
    /// Inget sammanhängande ledigt område är tillräckligt stort.
    NoSpace {
        /// Begärt antal block.
        wanted: u64,
        /// Största lediga område just nu.
        largest: u64,
    },
    /// Begäran om 0 block.
    ZeroLength,
    /// Området ligger (delvis) utanför dataområdet.
    OutOfRegion {
        /// Första blocket.
        start: u64,
        /// Antal block.
        len: u64,
    },
    /// Området är redan helt eller delvis ledigt eller väntar på att bli det.
    NotAllocated {
        /// Första blocket.
        start: u64,
        /// Antal block.
        len: u64,
    },
    /// Två nåbara områden överlappar (korrupt träd).
    Overlap {
        /// Första blocket i det senare området.
        start: u64,
    },
    /// En frigöring angav en transaktion före en tidigare frigöring eller bekräftelse.
    TxgOrder,
}

impl fmt::Display for AllocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for AllocError {}

/// Ett nåbart område vid montering: `[start, start + len)`, och den högsta transaktion vars träd
/// pekar på det.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reachable {
    /// Första blocket.
    pub start: u64,
    /// Antal block.
    pub len: u64,
    /// Högsta txg som pekar på området.
    pub last_ref_txg: u64,
}

/// What waits may always take this much memory, and more on a large disk
/// (`limit`).
const DEFERRED_BYTES: usize = 256 * 1024;
/// The most ranges that one [`Allocator::take_trim`] hands out.
const TRIM_BATCH: usize = 4096;

/// What the trees of the ring reach, collected at mount, newest tree first.
#[derive(Debug, Clone)]
pub(crate) struct Reached {
    region: Region,
    all: BlockSet,
    /// The first block of every extent: two different extents that share a block are damage, one
    /// extent that several trees reach is not.
    starts: BlockSet,
    /// What only trees older than the chosen one reach, by the transaction that freed it.
    freed: BTreeMap<u64, BlockSet>,
}

#[expect(
    clippy::arithmetic_side_effects,
    reason = "check_region comes first, and a txg that was written is far from the largest number"
)]
impl Reached {
    pub(crate) fn new(region: Region) -> Self {
        Self {
            region,
            all: BlockSet::default(),
            starts: BlockSet::default(),
            freed: BTreeMap::new(),
        }
    }

    /// Notes an extent that a tree points to. `older` is that tree's transaction if a newer tree
    /// is the one that the pool goes on from: what only it reaches was freed in the one after.
    pub(crate) fn note(
        &mut self,
        start: u64,
        len: u64,
        older: Option<u64>,
    ) -> Result<(), AllocError> {
        check_region(self.region, start, len)?;
        if self.starts.has(start) {
            return Ok(());
        }
        if self.all.overlaps(start, len) {
            return Err(AllocError::Overlap { start });
        }
        if len == 0 {
            return Ok(());
        }
        self.starts.insert(start, 1);
        self.all.insert(start, len);
        if let Some(txg) = older {
            self.freed.entry(txg + 1).or_default().insert(start, len);
        }
        Ok(())
    }

    /// Call it after each tree, so that what was freed takes little memory (`limit`).
    pub(crate) fn end_tree(&mut self) {
        limit(&mut self.freed, self.region);
    }

    /// The allocator for a pool whose newest transaction is `committed_txg`.
    pub(crate) fn allocator(self, committed_txg: u64, trim: bool) -> Allocator {
        drop(self.starts);
        let mut a = Allocator::new(self.region, committed_txg, trim);
        for (start, len) in self.all.runs() {
            a.free.remove(start, len);
        }
        a.deferred = self.freed;
        a.release_due();
        a.limit_deferred();
        a
    }
}

/// Keeps the blocks that wait in few sets when they take much memory: then all become one,
/// which waits as long as the latest of them. Later than needed is always safe. All of them must
/// be from committed transactions, since the others can still be dropped.
#[expect(
    clippy::arithmetic_side_effects,
    reason = "far below the size of the memory"
)]
fn limit(freed: &mut BTreeMap<u64, BlockSet>, region: Region) {
    let limit = DEFERRED_BYTES + (region.len / 32_768) as usize * 4096;
    if freed.values().map(BlockSet::bytes).sum::<usize>() > limit {
        join(freed);
    }
}

fn join(freed: &mut BTreeMap<u64, BlockSet>) {
    let Some((latest, mut joined)) = freed.pop_last() else {
        return;
    };
    for set in core::mem::take(freed).into_values() {
        joined.absorb(&set);
    }
    freed.insert(latest, joined);
}

fn check_region(region: Region, start: u64, len: u64) -> Result<(), AllocError> {
    match start.checked_add(len) {
        Some(end) if start >= region.start && end <= region.end() => Ok(()),
        _ => Err(AllocError::OutOfRegion { start, len }),
    }
}

/// Allokatorn för ett dataområde. Se modulens dokumentation.
#[derive(Debug, Clone)]
pub struct Allocator {
    region: Region,
    /// Lediga, allokerbara block.
    free: BlockSet,
    /// Frigjorda områden per transaktion där de frigjordes.
    deferred: BTreeMap<u64, BlockSet>,
    /// Släppta områden som väntar på TRIM innan de blir lediga.
    trim_queue: BlockSet,
    trim: bool,
    cursor: u64,
    /// Separat markör för andra kopior av metadata, som börjar mitt i området så att de två
    /// kopiorna hamnar långt från varandra (en skadad del av disken tar inte båda).
    ditto_cursor: u64,
    /// Senaste bekräftade transaktion som allokatorn känner till.
    committed_txg: u64,
    /// Extents allocated since the last commit began, for [`discard_pending`](Self::discard_pending).
    uncommitted: BlockSet,
    /// Those of the transaction that is on its way to the disk, if there is one.
    started: Option<BlockSet>,
}

#[expect(
    clippy::arithmetic_side_effects,
    reason = "every range is inside the region: check_region came first, or it was taken from the free ranges"
)]
impl Allocator {
    /// Allokator där hela `region` är ledig. `committed_txg` är poolens senaste bekräftade
    /// transaktion. `trim` avgör om släppta block ska gå via TRIM-kön.
    pub fn new(region: Region, committed_txg: u64, trim: bool) -> Self {
        let mut free = BlockSet::default();
        if region.len > 0 {
            free.insert(region.start, region.len);
        }
        Self {
            region,
            free,
            deferred: BTreeMap::new(),
            trim_queue: BlockSet::default(),
            trim,
            cursor: region.start,
            ditto_cursor: region.start + region.len / 2,
            committed_txg,
            uncommitted: BlockSet::default(),
            started: None,
        }
    }

    /// Bygger upp allokatorn vid montering. `reachable` är allt som går att nå från överblocken i
    /// ringen, utan dubbletter. Område som bara äldre transaktioner pekar på
    /// (`last_ref_txg < committed_txg`) räknas som frigjort i `last_ref_txg + 1` och väntar sin
    /// fördröjning.
    pub fn from_reachable(
        region: Region,
        committed_txg: u64,
        trim: bool,
        reachable: impl IntoIterator<Item = Reachable>,
    ) -> Result<Self, AllocError> {
        let mut reached = Reached::new(region);
        for r in reachable {
            let older = (r.last_ref_txg < committed_txg).then_some(r.last_ref_txg);
            reached.note(r.start, r.len, older)?;
        }
        Ok(reached.allocator(committed_txg, trim))
    }

    /// Allokerar `len` sammanhängande block (next-fit).
    pub fn alloc(&mut self, len: u64) -> Result<Extent, AllocError> {
        let e = self.alloc_from(self.cursor, len)?;
        self.cursor = e.start + e.len;
        Ok(e)
    }

    /// Allokerar den andra kopian av metadata, med en egen markör som börjar mitt i området.
    pub fn alloc_ditto(&mut self, len: u64) -> Result<Extent, AllocError> {
        let e = self.alloc_from(self.ditto_cursor, len)?;
        self.ditto_cursor = e.start + e.len;
        Ok(e)
    }

    fn alloc_from(&mut self, cursor: u64, len: u64) -> Result<Extent, AllocError> {
        if len == 0 {
            return Err(AllocError::ZeroLength);
        }
        // The ranges that begin before the cursor come last. All of them are looked through again
        // then, which happens only when nothing after the cursor is large enough.
        let found = self
            .free
            .runs_until(cursor, len)
            .chain(self.free.runs_until(0, len))
            .find(|&(_, l)| l >= len)
            .map(|(s, _)| s);
        let Some(start) = found else {
            return Err(AllocError::NoSpace {
                wanted: len,
                largest: self.largest_free(),
            });
        };
        self.free.remove(start, len);
        self.uncommitted.insert(start, len);
        Ok(Extent { start, len })
    }

    /// Frigör en allokering som aldrig nått disken eller som frigörs i `freed_in_txg`.
    pub fn free(&mut self, ext: Extent, freed_in_txg: u64) -> Result<(), AllocError> {
        self.defer(ext.start, ext.len, freed_in_txg)
    }

    /// Frigör ett område som en pekare på disken angav. Kontrollerar att hela området är
    /// allokerat (inte ledigt, inte redan frigjort och inte i TRIM-kön).
    pub fn free_on_disk(
        &mut self,
        start: u64,
        len: u64,
        freed_in_txg: u64,
    ) -> Result<(), AllocError> {
        check_region(self.region, start, len)?;
        if len == 0 {
            return Err(AllocError::ZeroLength);
        }
        if self.free.overlaps(start, len) || self.overlaps_pending(start, len) {
            return Err(AllocError::NotAllocated { start, len });
        }
        self.defer(start, len, freed_in_txg)
    }

    /// The transaction is complete and on its way to the disk. What is allocated from now on belongs to the next one.
    pub(crate) fn txg_started(&mut self) {
        self.started = Some(core::mem::take(&mut self.uncommitted));
    }

    /// Talar om att `txg` är bekräftad. Släpper frigjorda områden vars fördröjning gått ut.
    pub fn txg_committed(&mut self, txg: u64) -> Result<(), AllocError> {
        if txg < self.committed_txg {
            return Err(AllocError::TxgOrder);
        }
        self.committed_txg = txg;
        if self.started.take().is_none() {
            self.uncommitted = BlockSet::default();
        }
        self.release_due();
        self.limit_deferred();
        Ok(())
    }

    /// Undoes everything since the last [`txg_committed`](Self::txg_committed): extents
    /// allocated since then are free again and frees in transactions not yet committed are
    /// dropped (their blocks stay allocated). For a transaction that failed before its
    /// superblock was written: nothing it wrote is reachable from the disk's superblocks.
    pub fn discard_pending(&mut self) {
        let committed = self.committed_txg;
        self.deferred.retain(|&t, _| t <= committed);
        self.free.absorb(&core::mem::take(&mut self.uncommitted));
        if let Some(started) = self.started.take() {
            self.free.absorb(&started);
        }
    }

    /// Hämtar områden som ska kastas (TRIM). De blir allokerbara i och med detta anrop, så
    /// anroparen ska kasta dem innan något nytt skrivs till dem (i praktiken direkt).
    /// At most 4096 at a time: ask again until there are none.
    pub fn take_trim(&mut self) -> Vec<(u64, u64)> {
        let taken: Vec<_> = self.trim_queue.runs().take(TRIM_BATCH).collect();
        for &(s, l) in &taken {
            self.trim_queue.remove(s, l);
            self.free.insert(s, l);
        }
        taken
    }

    /// The region the allocator hands out blocks from.
    pub fn region(&self) -> Region {
        self.region
    }

    /// Antal lediga, allokerbara block.
    pub fn free_blocks(&self) -> u64 {
        self.free.blocks()
    }

    /// Antal block som väntar (fördröjning eller TRIM).
    pub fn pending_blocks(&self) -> u64 {
        self.deferred.values().map(BlockSet::blocks).sum::<u64>() + self.trim_queue.blocks()
    }

    /// Största lediga sammanhängande område.
    pub fn largest_free(&self) -> u64 {
        self.free.runs().map(|(_, l)| l).max().unwrap_or(0)
    }

    /// Whether the free extents have `n` separate places of `len` contiguous blocks
    /// (`l / len` in an extent of length `l`). Allocations take blocks from the start of an
    /// extent, so each allocation of at most `len` blocks uses up at most one place: `n`
    /// allocations of up to `len` blocks then all find an extent, as long as nothing else is
    /// allocated in between. Walks the free extents only until enough are found (on a pool that
    /// is not nearly full, the first one).
    pub fn has_places(&self, n: u64, len: u64) -> bool {
        if n == 0 || len == 0 {
            return true;
        }
        let mut places = 0u64;
        for (_, l) in self.free.runs_until(0, n.saturating_mul(len)) {
            places += l / len;
            if places >= n {
                return true;
            }
        }
        false
    }

    /// Lediga områden i ordning (för tester och diagnostik).
    pub fn free_extents(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.free.runs()
    }

    fn defer(&mut self, start: u64, len: u64, txg: u64) -> Result<(), AllocError> {
        // En frigöring hör till en transaktion som ännu inte är bekräftad.
        if txg <= self.committed_txg {
            return Err(AllocError::TxgOrder);
        }
        self.deferred.entry(txg).or_default().insert(start, len);
        Ok(())
    }

    fn release_due(&mut self) {
        // Frigjort i T, släpps när T + DEFER_TXGS är bekräftad.
        let limit = self.committed_txg.saturating_sub(DEFER_TXGS);
        let due: Vec<u64> = self.deferred.range(..=limit).map(|(&t, _)| t).collect();
        for t in due {
            let set = self.deferred.remove(&t).unwrap_or_default();
            if self.trim {
                self.trim_queue.absorb(&set);
            } else {
                self.free.absorb(&set);
            }
        }
    }

    fn limit_deferred(&mut self) {
        let later = self.deferred.split_off(&(self.committed_txg + 1));
        limit(&mut self.deferred, self.region);
        self.deferred.extend(later);
    }

    fn overlaps_pending(&self, start: u64, len: u64) -> bool {
        self.deferred
            .values()
            .chain([&self.trim_queue])
            .any(|set| set.overlaps(start, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGION: Region = Region {
        start: 49,
        len: 1000,
    };

    /// What waits may wait longer when the sets are joined, but never shorter, and what is
    /// freed in a transaction that is not committed can still be dropped.
    #[test]
    fn joined_sets_wait_for_the_latest() {
        let mut a = Allocator::new(REGION, 1, false);
        let mut extents: Vec<_> = (0..10).map(|_| a.alloc(3).unwrap()).collect();
        let used = a.free_blocks();
        for txg in 2..10 {
            a.free(extents.remove(0), txg).unwrap();
            a.txg_committed(txg).unwrap();
        }
        a.free(extents.remove(0), 10).unwrap();
        let later = a.deferred.split_off(&10);
        join(&mut a.deferred);
        a.deferred.extend(later);
        assert_eq!(a.deferred.len(), 2);
        assert_eq!((a.pending_blocks(), a.free_blocks()), (27, used));
        a.discard_pending();
        assert_eq!(a.pending_blocks(), 24);
        a.txg_committed(9 + DEFER_TXGS - 1).unwrap();
        assert_eq!(a.free_blocks(), used);
        a.txg_committed(9 + DEFER_TXGS).unwrap();
        assert_eq!((a.pending_blocks(), a.free_blocks()), (0, used + 24));
    }

    /// The worst that a mount can meet: every other block of a disk is a file of its own. The
    /// memory then depends on the disk alone.
    #[test]
    fn a_mount_has_a_limit() {
        // 4 GiB.
        let region = Region {
            start: 0,
            len: 1 << 20,
        };
        let mut reached = Reached::new(region);
        // Half of them in the newest tree and the others in the older ones.
        for b in (0..region.len).step_by(4) {
            reached.note(b, 1, None).unwrap();
        }
        for txg in (0..DEFER_TXGS).rev() {
            for b in (4 * txg + 2..region.len).step_by(4 * DEFER_TXGS as usize) {
                reached.note(b, 1, Some(txg)).unwrap();
            }
            reached.end_tree();
        }
        let bytes = reached.all.bytes()
            + reached.starts.bytes()
            + reached.freed.values().map(BlockSet::bytes).sum::<usize>();
        // Four sets at 32 MiB for each TiB, and what does not depend on the disk.
        let set = (region.len / 32_768) as usize * (4096 + 48);
        assert!(bytes <= 4 * set + 2 * DEFERRED_BYTES, "{bytes} bytes");
        let a = reached.allocator(DEFER_TXGS, false);
        assert_eq!(a.free_blocks(), region.len / 2);
        assert_eq!(a.pending_blocks(), region.len / 4);
    }
}
