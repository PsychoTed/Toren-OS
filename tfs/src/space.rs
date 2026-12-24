// SPDX-License-Identifier: MIT OR Apache-2.0
//! Utrymmesallokering i dataområdet.
//!
//! Format v0 har ingen egen struktur för ledigt utrymme på disken. Vid montering byggs
//! allokatorn upp från det som går att nå från överblocken i ringen ([`Allocator::from_reachable`]):
//! allt annat är ledigt. Det kan inte bli inkonsekvent med träden, eftersom det *är* träden.
//! Kostnaden är en genomgång vid montering; beständiga utrymmeskartor kan läggas till senare som
//! en funktionsflagga när pooler blir stora.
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

/// Allokatorn för ett dataområde. Se modulens dokumentation.
#[derive(Debug, Clone)]
pub struct Allocator {
    region: Region,
    /// Lediga, allokerbara områden: start → längd. Sammanslagna, aldrig angränsande.
    free: BTreeMap<u64, u64>,
    /// Frigjorda områden per transaktion där de frigjordes.
    deferred: BTreeMap<u64, Vec<(u64, u64)>>,
    /// Släppta områden som väntar på TRIM innan de blir lediga.
    trim_queue: Vec<(u64, u64)>,
    trim: bool,
    cursor: u64,
    /// Separat markör för andra kopior av metadata, som börjar mitt i området så att de två
    /// kopiorna hamnar långt från varandra (en skadad del av disken tar inte båda).
    ditto_cursor: u64,
    free_blocks: u64,
    /// Senaste bekräftade transaktion som allokatorn känner till.
    committed_txg: u64,
    /// Extents allocated since the last commit, for [`discard_pending`](Self::discard_pending).
    uncommitted: Vec<(u64, u64)>,
}

#[expect(
    clippy::arithmetic_side_effects,
    reason = "every range is inside the region: check_region came first, or it was taken from the free ranges"
)]
impl Allocator {
    /// Allokator där hela `region` är ledig. `committed_txg` är poolens senaste bekräftade
    /// transaktion. `trim` avgör om släppta block ska gå via TRIM-kön.
    pub fn new(region: Region, committed_txg: u64, trim: bool) -> Self {
        let mut free = BTreeMap::new();
        if region.len > 0 {
            free.insert(region.start, region.len);
        }
        Self {
            region,
            free,
            deferred: BTreeMap::new(),
            trim_queue: Vec::new(),
            trim,
            cursor: region.start,
            ditto_cursor: region.start + region.len / 2,
            free_blocks: region.len,
            committed_txg,
            uncommitted: Vec::new(),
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
        let mut items: Vec<Reachable> = reachable.into_iter().collect();
        items.sort_unstable_by_key(|r| r.start);
        let mut a = Self::new(region, committed_txg, trim);
        let mut prev_end = region.start;
        for r in &items {
            a.check_region(r.start, r.len)?;
            if r.start < prev_end {
                return Err(AllocError::Overlap { start: r.start });
            }
            prev_end = r.start + r.len;
            a.take_free(r.start, r.len);
            if r.last_ref_txg < committed_txg {
                a.deferred
                    .entry(r.last_ref_txg + 1)
                    .or_default()
                    .push((r.start, r.len));
            }
        }
        a.release_due();
        Ok(a)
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
        let found = self
            .free
            .range(cursor..)
            .chain(self.free.range(..cursor))
            .find(|&(_, &l)| l >= len)
            .map(|(&s, _)| s);
        let Some(start) = found else {
            let largest = self.free.values().copied().max().unwrap_or(0);
            return Err(AllocError::NoSpace {
                wanted: len,
                largest,
            });
        };
        self.take_free(start, len);
        self.uncommitted.push((start, len));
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
        self.check_region(start, len)?;
        if len == 0 {
            return Err(AllocError::ZeroLength);
        }
        if self.overlaps_free(start, len) || self.overlaps_pending(start, len) {
            return Err(AllocError::NotAllocated { start, len });
        }
        self.defer(start, len, freed_in_txg)
    }

    /// Talar om att `txg` är bekräftad. Släpper frigjorda områden vars fördröjning gått ut.
    pub fn txg_committed(&mut self, txg: u64) -> Result<(), AllocError> {
        if txg < self.committed_txg {
            return Err(AllocError::TxgOrder);
        }
        self.committed_txg = txg;
        self.uncommitted.clear();
        self.release_due();
        Ok(())
    }

    /// Undoes everything since the last [`txg_committed`](Self::txg_committed): extents
    /// allocated since then are free again and frees in transactions not yet committed are
    /// dropped (their blocks stay allocated). For a transaction that failed before its
    /// superblock was written: nothing it wrote is reachable from the disk's superblocks.
    pub fn discard_pending(&mut self) {
        let committed = self.committed_txg;
        self.deferred.retain(|&t, _| t <= committed);
        for (s, l) in core::mem::take(&mut self.uncommitted) {
            self.insert_free(s, l);
        }
    }

    /// Hämtar områden som ska kastas (TRIM). De blir allokerbara i och med detta anrop, så
    /// anroparen ska kasta dem innan något nytt skrivs till dem (i praktiken direkt).
    pub fn take_trim(&mut self) -> Vec<(u64, u64)> {
        let q = core::mem::take(&mut self.trim_queue);
        for &(s, l) in &q {
            self.insert_free(s, l);
        }
        q
    }

    /// The region the allocator hands out blocks from.
    pub fn region(&self) -> Region {
        self.region
    }

    /// Antal lediga, allokerbara block.
    pub fn free_blocks(&self) -> u64 {
        self.free_blocks
    }

    /// Antal block som väntar (fördröjning eller TRIM).
    pub fn pending_blocks(&self) -> u64 {
        let d: u64 = self.deferred.values().flatten().map(|&(_, l)| l).sum();
        d + self.trim_queue.iter().map(|&(_, l)| l).sum::<u64>()
    }

    /// Största lediga sammanhängande område.
    pub fn largest_free(&self) -> u64 {
        self.free.values().copied().max().unwrap_or(0)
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
        for &l in self.free.values() {
            places += l / len;
            if places >= n {
                return true;
            }
        }
        false
    }

    /// Lediga områden i ordning (för tester och diagnostik).
    pub fn free_extents(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.free.iter().map(|(&s, &l)| (s, l))
    }

    fn defer(&mut self, start: u64, len: u64, txg: u64) -> Result<(), AllocError> {
        // En frigöring hör till en transaktion som ännu inte är bekräftad.
        if txg <= self.committed_txg {
            return Err(AllocError::TxgOrder);
        }
        self.deferred.entry(txg).or_default().push((start, len));
        Ok(())
    }

    fn release_due(&mut self) {
        // Frigjort i T, släpps när T + DEFER_TXGS är bekräftad.
        let limit = self.committed_txg.saturating_sub(DEFER_TXGS);
        let due: Vec<u64> = self.deferred.range(..=limit).map(|(&t, _)| t).collect();
        for t in due {
            for (s, l) in self.deferred.remove(&t).unwrap_or_default() {
                if self.trim {
                    self.trim_queue.push((s, l));
                } else {
                    self.insert_free(s, l);
                }
            }
        }
    }

    fn check_region(&self, start: u64, len: u64) -> Result<(), AllocError> {
        match start.checked_add(len) {
            Some(end) if start >= self.region.start && end <= self.region.end() => Ok(()),
            _ => Err(AllocError::OutOfRegion { start, len }),
        }
    }

    fn overlaps_free(&self, start: u64, len: u64) -> bool {
        // Lediga områden är disjunkta och sorterade: bara det sista som börjar före slutet kan
        // överlappa.
        self.free
            .range(..start + len)
            .next_back()
            .is_some_and(|(&s, &l)| s + l > start)
    }

    fn overlaps_pending(&self, start: u64, len: u64) -> bool {
        let end = start + len;
        self.deferred
            .values()
            .flatten()
            .chain(self.trim_queue.iter())
            .any(|&(s, l)| s < end && start < s + l)
    }

    /// Tar `[start, start + len)` ur de lediga områdena. Området måste vara ledigt.
    fn take_free(&mut self, start: u64, len: u64) {
        let (&s, &l) = self
            .free
            .range(..=start)
            .next_back()
            .filter(|&(&s, &l)| s + l >= start + len)
            .expect("take_free: området är inte ledigt");
        self.free.remove(&s);
        if start > s {
            self.free.insert(s, start - s);
        }
        let end = start + len;
        if s + l > end {
            self.free.insert(end, s + l - end);
        }
        self.free_blocks -= len;
    }

    /// Lägger tillbaka ett område och slår ihop det med grannarna.
    fn insert_free(&mut self, mut start: u64, mut len: u64) {
        self.free_blocks += len;
        if let Some((&ps, &pl)) = self.free.range(..start).next_back() {
            debug_assert!(ps + pl <= start, "dubbel frigöring");
            if ps + pl == start {
                self.free.remove(&ps);
                start = ps;
                len += pl;
            }
        }
        if let Some(&nl) = self.free.get(&(start + len)) {
            self.free.remove(&(start + len));
            len += nl;
        }
        self.free.insert(start, len);
    }
}
