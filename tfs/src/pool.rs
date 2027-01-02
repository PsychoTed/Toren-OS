// SPDX-License-Identifier: MIT OR Apache-2.0
//! Poolen på en enhet: skapa, montera och bekräfta transaktioner.
//!
//! En transaktion (txg) är bekräftad när dess överblock ligger beständigt på disken.
//! Skrivordningen (TFS.md) är: data och metadata → flush → överblock i båda ringarna → flush.
//! Därför pekar varje överblock som någonsin når disken på data som redan är beständig, och efter
//! ett strömavbrott hittar [`Pool::open`] den senast bekräftade transaktionen (eller den som
//! pågick, om dess överblock hann bli beständigt).
//!
//! Den här modulen vet inget om träd eller allokering. Den som anropar [`Pool::commit`] har
//! redan skrivit blocken som roten pekar på.
//!
//! **Krav på allokeringen (nästa steg):** om det senaste överblocket är skadat i båda ringarna
//! väljer monteringen en äldre transaktion. Den är bara säker om blocken den pekar på inte har
//! återanvänts. Block som frigörs får därför inte skrivas över förrän ringen inte längre kan ge
//! tillbaka en transaktion som använder dem, eller så måste monteringen verifiera trädet och gå
//! vidare bakåt. Det byggs och testas tillsammans med allokatorn.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::fmt;

use crate::dev::{BlockDevice, IoError};
use crate::format::{
    BLOCK_SIZE, Block, BlockPtr, Features, FormatError, Geometry, Label, LabelCopy, MountMode,
    RING_SLOTS, SlotContent, Uberblock, Uuid,
};

/// Fel från poolen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolError {
    /// Fel från enheten.
    Io(IoError),
    /// Ett fel i en struktur som skulle skrivas (programfel, aldrig från disken).
    Format(FormatError),
    /// Ingen giltig etikett i någon av kopiorna: enheten har ingen TFS-pool.
    NoLabel {
        /// Felet för kopia A.
        a: PoolReadError,
        /// Felet för kopia B.
        b: PoolReadError,
    },
    /// Båda etiketterna är giltiga men beskriver olika pooler eller enheter.
    LabelMismatch,
    /// Etiketten beskriver en annan storlek än enheten har.
    DeviceSizeMismatch {
        /// Storlek enligt etiketten.
        label: u64,
        /// Enhetens storlek.
        device: u64,
    },
    /// Inget giltigt överblock för poolen i någon ring.
    NoUberblock,
    /// Poolen använder funktioner som den här koden inte kan skriva.
    ReadOnly,
    /// En tidigare skrivning misslyckades. Vad som finns på disken är okänt, så poolen vägrar
    /// fler skrivningar tills den monteras om (då väljs det senaste giltiga tillståndet).
    Failed,
    /// Transaktionsnumret skulle slå runt (u64). Kan inte hända i praktiken.
    TxgOverflow,
    /// Återgång till en transaktion som inte finns i ringen, eller efter en bekräftelse.
    BadRewind,
}

/// Varför en kopia (etikett eller överblock) inte kunde användas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolReadError {
    /// Läsningen misslyckades.
    Io(IoError),
    /// Innehållet var ogiltigt.
    Format(FormatError),
}

impl From<IoError> for PoolError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

impl fmt::Display for PoolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Format(e) => write!(f, "invalid structure: {e}"),
            Self::NoLabel { a, b } => write!(f, "no valid TFS label (A: {a:?}, B: {b:?})"),
            Self::LabelMismatch => f.write_str("labels A and B disagree"),
            Self::DeviceSizeMismatch { label, device } => {
                write!(f, "label says {label} blocks, device has {device}")
            }
            Self::NoUberblock => f.write_str("no valid uberblock"),
            Self::ReadOnly => f.write_str("pool can only be opened read-only"),
            Self::Failed => f.write_str("pool failed after a write error; reopen it"),
            Self::TxgOverflow => f.write_str("transaction number overflow"),
            Self::BadRewind => f.write_str("invalid rewind"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for PoolError {}

/// Vad monteringen hittade, för diagnostik och för skrubbning senare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenReport {
    /// Etikettkopior som inte gick att använda (0 till 1; 2 ger fel).
    pub bad_labels: u32,
    /// Ringplatser som var skadade (varken tomma eller giltiga överblock).
    pub bad_slots: u32,
    /// Ringplatser med giltiga överblock från en annan pool (t.ex. ett gammalt format på samma
    /// disk). Ignoreras.
    pub foreign_slots: u32,
    /// Om den valda transaktionens överblock bara fanns i en av ringarna.
    pub single_copy: bool,
    /// Transaktioner med två giltiga men olika överblock (DFS-005). De väljs aldrig, men deras
    /// nummer återanvänds inte heller.
    pub conflicting_txgs: u32,
    /// Äldre transaktioner skrivna med `incompat`-funktioner som koden inte känner till. Finns
    /// det någon monteras poolen bara för läsning (DFS-004).
    pub unsupported_txgs: u32,
}

const _: () = assert!(RING_SLOTS <= u64::BITS);

/// The bit of ring slot `slot` in `Pool::doubtful`.
const fn slot_bit(slot: u32) -> u64 {
    1u64.wrapping_shl(slot)
}

/// En monterad pool. Äger enheten.
#[derive(Debug)]
pub struct Pool<D> {
    dev: D,
    label: Label,
    /// Senaste bekräftade (eller funna) transaktion.
    current: Uberblock,
    /// Alla giltiga överblock för poolen som fanns i ringen vid montering, högst txg först.
    ring: Vec<Uberblock>,
    /// The valid uberblocks in the ring on disk now, highest txg first: the mount-time ring,
    /// minus each one a later commit overwrote, plus every commit since.
    on_disk: Vec<Uberblock>,
    /// Ring slots, one bit each, where a copy was damaged, unreadable or contradicted another at
    /// the mount and no commit has written since: they may hold a transaction not in `on_disk`.
    doubtful: u64,
    /// Högsta txg som någonsin setts eller skrivits. Nästa transaktion får ett högre nummer,
    /// även efter en återgång, så att numren alltid ökar.
    max_txg: u64,
    /// Om något bekräftats sedan monteringen (då är återgång inte längre tillåten).
    committed_since_open: bool,
    /// Monteringsläget för det nyaste entydiga överblocket. En återgång kan aldrig ge mer
    /// skrivrätt än det (DFS-004).
    newest_mode: MountMode,
    mode: MountMode,
    failed: bool,
    /// A superblock write failed: the disk may hold that transaction or not, so only a mount
    /// can tell which state is durable ([`recover`](Self::recover) refuses).
    unsure: bool,
    /// Incompat features the next transaction starts to use ([`require`](Self::require)).
    required: u64,
    /// See [`begin`](Self::begin).
    started: Option<Started>,
}

/// A transaction on its way to the disk: first a flush of what it points to, then its superblocks and a flush of them.
#[derive(Debug)]
struct Started {
    next: Uberblock,
    /// The superblocks are written.
    is_written: bool,
}

impl<D: BlockDevice> Pool<D> {
    /// Skapar en ny pool på `dev` och bekräftar transaktion 1 med tomt rotträd. UUID:erna ska
    /// komma från en kryptografisk slumpkälla.
    ///
    /// Ordningen skyddar mot att något som tidigare låg på enheten blandas ihop med den nya
    /// poolen vid ett avbrott, även en gammal pool med samma UUID:
    /// 1. Båda etiketterna nollställs → flush. Efter det finns ingen pool alls på enheten.
    /// 2. Båda ringarna nollställs → flush. Gamla överblock är borta innan någon etikett finns.
    /// 3. Nya etiketter skrivs, och transaktion 1 bekräftas som vanligt ([`commit`](Self::commit)).
    ///
    /// Vid avbrott ger [`Pool::open`] därför antingen den gamla poolen orörd (avbrott före steg 1:s
    /// flush), ingen pool, eller den nya poolen. Aldrig en äldre transaktion i den gamla poolen,
    /// vars block kan ha återanvänts.
    pub fn create(dev: D, pool_uuid: Uuid, device_uuid: Uuid) -> Result<Self, PoolError> {
        Self::create_with(dev, pool_uuid, device_uuid, Features::default())
    }

    /// Like [`create`](Self::create), with `features` set from the first transaction on (for
    /// example [`INCOMPAT_ENCRYPTION`](crate::format::INCOMPAT_ENCRYPTION)), so no transaction
    /// of the pool ever lacks them. Unknown feature bits are refused before anything is written.
    pub fn create_with(
        mut dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        features: Features,
    ) -> Result<Self, PoolError> {
        if features.mount_mode() != Ok(MountMode::ReadWrite)
            || features.compat & !crate::format::KNOWN_COMPAT != 0
        {
            return Err(PoolError::Format(FormatError::InvalidField {
                field: "features",
            }));
        }
        let label =
            Label::new(pool_uuid, device_uuid, dev.block_count()).map_err(PoolError::Format)?;
        let g = label.geometry;
        let zero_block = [0u8; BLOCK_SIZE];
        dev.write(g.label_a.start, &zero_block)?;
        dev.write(g.label_b.start, &zero_block)?;
        dev.flush()?;
        let zero_ring = [0u8; RING_SLOTS as usize * BLOCK_SIZE];
        dev.write(g.ring_a.start, &zero_ring)?;
        dev.write(g.ring_b.start, &zero_ring)?;
        // An unencrypted pool also clears both key areas: one left by an earlier encrypted pool
        // on the same blocks would make this pool look encrypted (`keys::area_present`) so it
        // refuses to mount, and its wrapped keys must not outlive that pool. An encrypted pool
        // keeps them: `Tree::create_sealed` writes its own key area before calling this.
        if features.incompat & crate::format::INCOMPAT_ENCRYPTION == 0 {
            let zero_keys = alloc::vec![0u8; crate::format::KEYSLOT_BLOCKS as usize * BLOCK_SIZE];
            dev.write(g.keyslots_a.start, &zero_keys)?;
            dev.write(g.keyslots_b.start, &zero_keys)?;
        }
        dev.flush()?;
        dev.write(g.label_a.start, &label.encode(LabelCopy::A))?;
        dev.write(g.label_b.start, &label.encode(LabelCopy::B))?;
        let mut pool = Self {
            dev,
            label,
            current: Uberblock {
                pool_uuid,
                txg: 0,
                features,
                root: None,
                mac_alg: crate::format::MacAlg::None,
            },
            ring: Vec::new(),
            on_disk: Vec::new(),
            doubtful: 0,
            max_txg: 0,
            committed_since_open: false,
            newest_mode: MountMode::ReadWrite,
            mode: MountMode::ReadWrite,
            failed: false,
            unsure: false,
            required: 0,
            started: None,
        };
        pool.commit(None)?;
        Ok(pool)
    }

    /// Monterar poolen på `dev`: läser båda etiketterna och alla överblock och väljer det giltiga
    /// överblocket med högst txg. Läsfel och skadade kopior tolereras så länge en giltig kopia
    /// finns; [`OpenReport`] säger vad som var trasigt.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "the rings lie inside the device, and the counters count ring slots"
    )]
    pub fn open(mut dev: D) -> Result<(Self, OpenReport), PoolError> {
        let mut report = OpenReport::default();
        let a = read_label(&mut dev, 0, LabelCopy::A);
        let b = match dev.block_count().checked_sub(1) {
            Some(last) => read_label(&mut dev, last, LabelCopy::B),
            None => Err(PoolReadError::Format(FormatError::DeviceTooSmall {
                blocks: 0,
                min: Geometry::MIN_DEVICE_BLOCKS,
            })),
        };
        let label = match (a, b) {
            (Ok(a), Ok(b)) if a == b => a,
            (Ok(_), Ok(_)) => return Err(PoolError::LabelMismatch),
            (Ok(l), Err(_)) | (Err(_), Ok(l)) => {
                report.bad_labels = 1;
                l
            }
            (Err(a), Err(b)) => return Err(PoolError::NoLabel { a, b }),
        };
        if label.geometry.device_blocks != dev.block_count() {
            return Err(PoolError::DeviceSizeMismatch {
                label: label.geometry.device_blocks,
                device: dev.block_count(),
            });
        }

        let g = label.geometry;
        // txg → (överblock, antal kopior), eller None om txg:n har motstridiga överblock.
        let mut found: BTreeMap<u64, Option<(Uberblock, u32)>> = BTreeMap::new();
        let mut buf: Block = [0; BLOCK_SIZE];
        let mut doubtful = 0;
        for ring in [g.ring_a, g.ring_b] {
            for slot in 0..RING_SLOTS {
                if dev.read(ring.start + slot as u64, &mut buf).is_err() {
                    report.bad_slots += 1;
                    doubtful |= slot_bit(slot);
                    continue;
                }
                match Uberblock::decode(&buf, slot) {
                    Ok(SlotContent::Empty) => {}
                    Ok(SlotContent::Valid(u) | SlotContent::Unsupported(u))
                        if u.pool_uuid != label.pool_uuid =>
                    {
                        report.foreign_slots += 1;
                    }
                    // Överblock med okända incompat-funktioner tas med här och sorteras ut nedan:
                    // de räknas för numreringen och för konflikter som alla andra.
                    Ok(SlotContent::Valid(u) | SlotContent::Unsupported(u)) => {
                        match found.get_mut(&u.txg) {
                            Some(Some((b, n))) if *b == u => *n += 1,
                            // DFS-005: två giltiga men olika överblock för samma txg. Det går inte att
                            // avgöra vilket som är rätt (läsordningen säger ingenting), så ingetdera
                            // används. Kan uppstå efter ett skrivfel mitt i en bekräftelse följt av
                            // en ny montering som återanvände numret, eller på en manipulerad disk.
                            Some(e @ Some(_)) => *e = None,
                            Some(None) => {}
                            None => {
                                found.insert(u.txg, Some((u, 1)));
                            }
                        }
                    }
                    Err(_) => {
                        report.bad_slots += 1;
                        doubtful |= slot_bit(slot);
                    }
                }
            }
        }
        // Högsta nummer som setts, även motstridiga: nästa transaktion får ett högre.
        let max_txg = *found.keys().next_back().ok_or(PoolError::NoUberblock)?;
        for (txg, _) in found.iter().filter(|(_, e)| e.is_none()) {
            doubtful |= slot_bit(Uberblock::slot_for(*txg));
        }
        report.conflicting_txgs = found.values().filter(|e| e.is_none()).count() as u32;
        let (best, copies_of_best) = found
            .values()
            .rev()
            .flatten()
            .next()
            .copied()
            .ok_or(PoolError::NoUberblock)?;
        let current = best;
        report.single_copy = copies_of_best < 2;
        // Nyaste entydiga överblocket använder funktioner som koden inte kan: montera inte alls.
        let mut mode = current.features.mount_mode().map_err(PoolError::Format)?;
        // Ett äldre sådant överblock går inte att följa (dess träd kan ha ett annat format), så
        // det går inte att veta vilka block det använder. Att skriva skulle kunna förstöra dem:
        // bara läsning (DFS-004).
        let supported = |u: &Uberblock| u.features.mount_mode().is_ok();
        if found.values().flatten().any(|(u, _)| !supported(u)) {
            report.unsupported_txgs = found
                .values()
                .flatten()
                .filter(|(u, _)| !supported(u))
                .count() as u32;
            mode = MountMode::ReadOnly;
        }
        let ring: Vec<Uberblock> = found
            .values()
            .rev()
            .flatten()
            .map(|(u, _)| *u)
            .filter(supported)
            .collect();
        Ok((
            Self {
                dev,
                label,
                current,
                on_disk: ring.clone(),
                doubtful,
                ring,
                max_txg,
                committed_since_open: false,
                newest_mode: mode,
                mode,
                failed: false,
                unsure: false,
                required: 0,
                started: None,
            },
            report,
        ))
    }

    /// Bekräftar en ny transaktion med roten `root`. Blocken som roten pekar på ska redan vara
    /// skrivna. Ordning: flush (data och metadata beständiga) → överblock till plats
    /// `txg mod 32` i ring A och B → flush. När `Ok` returneras är transaktionen beständig.
    ///
    /// Vid fel blir poolen obrukbar ([`PoolError::Failed`] för alla senare skrivningar): det går
    /// inte att veta vad som nådde disken. Montera om för att fortsätta från det som är beständigt.
    pub fn commit(&mut self, root: Option<BlockPtr>) -> Result<u64, PoolError> {
        self.advance(true)?;
        self.begin(root)?;
        self.advance(true)?;
        Ok(self.current.txg)
    }

    /// The first part of a [`commit`](Self::commit). Until [`advance`](Self::advance) has said that it is done the
    /// transaction is not durable, and [`root`](Self::root) is the one before it. What is written to the device
    /// meanwhile belongs to the next transaction.
    pub(crate) fn begin(&mut self, root: Option<BlockPtr>) -> Result<(), PoolError> {
        self.check_writable()?;
        debug_assert!(self.started.is_none(), "one transaction at a time");
        let txg = self.max_txg.checked_add(1).ok_or(PoolError::TxgOverflow)?;
        let mut next = Uberblock {
            txg,
            root,
            ..self.current
        };
        next.features.incompat |= self.required;
        // Validera före första skrivningen: ett fel här är ett programfel och lämnar disken orörd.
        next.encode().map_err(PoolError::Format)?;
        if let Err(e) = self.dev.start_flush() {
            return Err(self.give_up(e));
        }
        self.max_txg = txg;
        self.required = 0;
        self.started = Some(Started {
            next,
            is_written: false,
        });
        Ok(())
    }

    /// Goes on with what [`begin`](Self::begin) began, and waits for the device only if `wait`. True when the transaction
    /// is durable, or when there is none on its way.
    #[expect(
        clippy::arithmetic_side_effects,
        reason = "the rings lie inside the device"
    )]
    pub(crate) fn advance(&mut self, wait: bool) -> Result<bool, PoolError> {
        while let Some(started) = &self.started {
            if !wait && !self.dev.flush_is_done() {
                return Ok(false);
            }
            let (next, is_written) = (started.next, started.is_written);
            let result = self.dev.finish_flush().and_then(|()| {
                if is_written {
                    return Ok(());
                }
                // What it points to is durable now.
                let block = next.encode().map_err(|_| IoError::Medium { block: 0 })?;
                let slot = Uberblock::slot_for(next.txg) as u64;
                let g = self.label.geometry;
                self.dev.write(g.ring_a.start + slot, &block)?;
                self.dev.write(g.ring_b.start + slot, &block)?;
                self.dev.start_flush()
            });
            if let Err(e) = result {
                return Err(self.give_up(e));
            }
            if !is_written {
                self.started = Some(Started {
                    next,
                    is_written: true,
                });
                continue;
            }
            let slot = Uberblock::slot_for(next.txg);
            self.started = None;
            self.current = next;
            self.on_disk.retain(|u| Uberblock::slot_for(u.txg) != slot);
            self.on_disk.insert(0, next);
            self.doubtful &= !slot_bit(slot);
            self.committed_since_open = true;
        }
        Ok(true)
    }

    /// A write or flush of a commit failed.
    fn give_up(&mut self, e: IoError) -> PoolError {
        self.started = None;
        self.failed = true;
        self.unsure = true;
        PoolError::Io(e)
    }

    /// Alla giltiga överblock för poolen som fanns i ringen vid montering, högst txg först.
    pub fn ring(&self) -> &[Uberblock] {
        &self.ring
    }

    /// The valid uberblocks in the ring on disk now, highest txg first: what a mount would
    /// find, so every tree they point at must stay readable.
    pub fn on_disk(&self) -> &[Uberblock] {
        &self.on_disk
    }

    /// Whether [`on_disk`](Self::on_disk) may miss a transaction: a copy of a superblock was
    /// damaged or unreadable at the mount, and no commit has replaced it.
    pub fn has_doubtful_slots(&self) -> bool {
        self.doubtful != 0
    }

    /// Går tillbaka till en äldre transaktion i ringen, t.ex. för att den senastes träd är
    /// skadat. Bara direkt efter montering. Nästa bekräftelse får ändå ett högre txg-nummer än
    /// alla som setts, så de nyare (skadade) överblocken ersätts och aldrig väljs igen.
    ///
    /// Monteringsläget räknas om (DFS-004, TFS_FORMAT.md "Återgång"): målets funktioner prövas
    /// innan något ändras, okända incompat-funktioner ger fel och ingen ändring, och läget blir
    /// det striktaste av målets och det nyaste överblockets. En återgång får alltså aldrig ge
    /// skrivrätt till en pool som nyare kod har skrivit med funktioner den här koden inte kan
    /// skriva: nästa bekräftelse skulle annars ersätta den kodens transaktioner.
    pub fn rewind(&mut self, txg: u64) -> Result<(), PoolError> {
        if self.committed_since_open {
            return Err(PoolError::BadRewind);
        }
        let u = *self
            .ring
            .iter()
            .find(|u| u.txg == txg)
            .ok_or(PoolError::BadRewind)?;
        let target_mode = u.features.mount_mode().map_err(PoolError::Format)?;
        let mode =
            if target_mode == MountMode::ReadWrite && self.newest_mode == MountMode::ReadWrite {
                MountMode::ReadWrite
            } else {
                MountMode::ReadOnly
            };
        self.current = u;
        self.mode = mode;
        Ok(())
    }

    /// `Ok` om poolen får skrivas just nu: monterad skrivbar och inget tidigare skrivfel. Allt
    /// som skriver till enheten ska fråga först (DFS-006).
    pub fn check_writable(&self) -> Result<(), PoolError> {
        if self.failed {
            return Err(PoolError::Failed);
        }
        if self.mode != MountMode::ReadWrite {
            return Err(PoolError::ReadOnly);
        }
        Ok(())
    }

    /// Markerar poolen som trasig efter ett skrivfel utanför [`commit`](Self::commit), t.ex.
    /// när trädets noder inte kunde skrivas. Inga fler skrivningar förrän ommontering.
    pub(crate) fn mark_failed(&mut self) {
        self.failed = true;
    }

    /// Allows writes again after a failure that happened before any superblock write: the
    /// superblocks on disk still name the last commit, and nothing written since is reachable
    /// from them. Refused with [`PoolError::Failed`] after a failed superblock write (mount
    /// again then).
    pub(crate) fn recover(&mut self) -> Result<(), PoolError> {
        if self.unsure {
            return Err(PoolError::Failed);
        }
        self.failed = false;
        self.required = 0;
        Ok(())
    }

    /// The next committed transaction, and every one after it, has the `incompat` features in
    /// `bits`: it is the first that uses them. [`recover`](Self::recover) drops this again.
    pub(crate) fn require(&mut self, bits: u64) {
        self.required |= bits;
    }

    /// Whether [`recover`](Self::recover) would change anything.
    pub(crate) fn needs_recovery(&self) -> bool {
        self.failed || self.unsure || self.required != 0
    }

    /// Numret som nästa bekräftade transaktion får.
    pub fn next_txg(&self) -> u64 {
        self.max_txg.saturating_add(1)
    }

    /// Senaste bekräftade transaktion.
    pub fn txg(&self) -> u64 {
        self.current.txg
    }

    /// Roten för senaste bekräftade transaktion.
    pub fn root(&self) -> Option<BlockPtr> {
        self.current.root
    }

    /// Poolens etikett.
    pub fn label(&self) -> &Label {
        &self.label
    }

    /// Om poolen får skrivas.
    pub fn mode(&self) -> MountMode {
        self.mode
    }

    /// Läser block från enheten. Alltid tillåtet.
    pub fn read(&mut self, block: u64, buf: &mut [u8]) -> Result<(), IoError> {
        self.dev.read(block, buf)
    }

    /// Enheten för skrivning (träd och data utanför de fasta områdena). Bara när poolen får
    /// skrivas ([`check_writable`](Self::check_writable)), så att en skrivskyddad eller trasig
    /// pool inte kan ändras den vägen (DFS-006).
    pub fn device_mut(&mut self) -> Result<&mut D, PoolError> {
        self.check_writable()?;
        Ok(&mut self.dev)
    }

    /// Enheten, bara för att titta (t.ex. räknare i tester).
    pub fn device_ref(&self) -> &D {
        &self.dev
    }

    /// Whether the pool has key slots, i.e. is encrypted and must be opened with a secret
    /// ([`crate::tree::Tree::open_sealed`]). Reads two blocks, writes nothing. Lets a caller
    /// decide how to mount without handing over its device first.
    pub fn has_key_area(&mut self) -> Result<bool, crate::keys::KeysError> {
        let g = self.label.geometry;
        crate::keys::area_present(&mut self.dev, &g)
    }

    /// Enheten utan kontroll, för läsvägar i biblioteket som själva avgör om de får laga.
    pub(crate) fn device_unchecked(&mut self) -> &mut D {
        &mut self.dev
    }

    /// Avmonterar och lämnar tillbaka enheten. Oflushade skrivningar efter senaste
    /// [`commit`](Self::commit) är inte en del av poolen.
    pub fn into_device(self) -> D {
        self.dev
    }
}

fn read_label<D: BlockDevice>(
    dev: &mut D,
    block: u64,
    copy: LabelCopy,
) -> Result<Label, PoolReadError> {
    let mut buf: Block = [0; BLOCK_SIZE];
    dev.read(block, &mut buf).map_err(PoolReadError::Io)?;
    Label::decode(&buf, copy).map_err(PoolReadError::Format)
}
