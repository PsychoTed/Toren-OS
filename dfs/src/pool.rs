// SPDX-License-Identifier: MIT OR Apache-2.0
//! Poolen på en enhet: skapa, montera och bekräfta transaktioner.
//!
//! En transaktion (txg) är bekräftad när dess överblock ligger beständigt på disken.
//! Skrivordningen (DFS.md) är: data och metadata → flush → överblock i båda ringarna → flush.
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
    /// Ingen giltig etikett i någon av kopiorna: enheten har ingen DFS-pool.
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
            Self::NoLabel { a, b } => write!(f, "no valid DFS label (A: {a:?}, B: {b:?})"),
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
    /// Högsta txg som någonsin setts eller skrivits. Nästa transaktion får ett högre nummer,
    /// även efter en återgång, så att numren alltid ökar.
    max_txg: u64,
    /// Om något bekräftats sedan monteringen (då är återgång inte längre tillåten).
    committed_since_open: bool,
    mode: MountMode,
    failed: bool,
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
    pub fn create(mut dev: D, pool_uuid: Uuid, device_uuid: Uuid) -> Result<Self, PoolError> {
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
        dev.flush()?;
        dev.write(g.label_a.start, &label.encode(LabelCopy::A))?;
        dev.write(g.label_b.start, &label.encode(LabelCopy::B))?;
        let mut pool = Self {
            dev,
            label,
            current: Uberblock {
                pool_uuid,
                txg: 0,
                features: Features::default(),
                root: None,
                mac_alg: crate::format::MacAlg::None,
            },
            ring: Vec::new(),
            max_txg: 0,
            committed_since_open: false,
            mode: MountMode::ReadWrite,
            failed: false,
        };
        pool.commit(None)?;
        Ok(pool)
    }

    /// Monterar poolen på `dev`: läser båda etiketterna och alla överblock och väljer det giltiga
    /// överblocket med högst txg. Läsfel och skadade kopior tolereras så länge en giltig kopia
    /// finns; [`OpenReport`] säger vad som var trasigt.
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
        // txg → (överblock, antal kopior).
        let mut found: BTreeMap<u64, (Uberblock, u32)> = BTreeMap::new();
        let mut buf: Block = [0; BLOCK_SIZE];
        for ring in [g.ring_a, g.ring_b] {
            for slot in 0..RING_SLOTS {
                if dev.read(ring.start + slot as u64, &mut buf).is_err() {
                    report.bad_slots += 1;
                    continue;
                }
                match Uberblock::decode(&buf, slot) {
                    Ok(SlotContent::Empty) => {}
                    Ok(SlotContent::Valid(u)) if u.pool_uuid != label.pool_uuid => {
                        report.foreign_slots += 1;
                    }
                    Ok(SlotContent::Valid(u)) => match found.get_mut(&u.txg) {
                        Some((b, n)) if *b == u => *n += 1,
                        // Två olika överblock för samma txg kan inte skrivas av den här koden.
                        // Räknas som skadat; det första behålls.
                        Some(_) => report.bad_slots += 1,
                        None => {
                            found.insert(u.txg, (u, 1));
                        }
                    },
                    Err(_) => report.bad_slots += 1,
                }
            }
        }
        let (&max_txg, &(best, copies_of_best)) =
            found.iter().next_back().ok_or(PoolError::NoUberblock)?;
        let ring: Vec<Uberblock> = found.values().rev().map(|(u, _)| *u).collect();
        let current = best;
        report.single_copy = copies_of_best < 2;
        let mode = current.features.mount_mode().map_err(PoolError::Format)?;
        Ok((
            Self {
                dev,
                label,
                current,
                ring,
                max_txg,
                committed_since_open: false,
                mode,
                failed: false,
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
        if self.failed {
            return Err(PoolError::Failed);
        }
        if self.mode != MountMode::ReadWrite {
            return Err(PoolError::ReadOnly);
        }
        let txg = self.max_txg.checked_add(1).ok_or(PoolError::TxgOverflow)?;
        let next = Uberblock {
            txg,
            root,
            ..self.current
        };
        // Validera före första skrivningen: ett fel här är ett programfel och lämnar disken orörd.
        let block = next.encode().map_err(PoolError::Format)?;
        let slot = Uberblock::slot_for(txg) as u64;
        let g = self.label.geometry;
        let result = (|| {
            self.dev.flush()?;
            self.dev.write(g.ring_a.start + slot, &block)?;
            self.dev.write(g.ring_b.start + slot, &block)?;
            self.dev.flush()
        })();
        match result {
            Ok(()) => {
                self.current = next;
                self.max_txg = txg;
                self.committed_since_open = true;
                Ok(txg)
            }
            Err(e) => {
                self.failed = true;
                Err(PoolError::Io(e))
            }
        }
    }

    /// Alla giltiga överblock för poolen som fanns i ringen vid montering, högst txg först.
    pub fn ring(&self) -> &[Uberblock] {
        &self.ring
    }

    /// Går tillbaka till en äldre transaktion i ringen, t.ex. för att den senastes träd är
    /// skadat. Bara direkt efter montering. Nästa bekräftelse får ändå ett högre txg-nummer än
    /// alla som setts, så de nyare (skadade) överblocken ersätts och aldrig väljs igen.
    pub fn rewind(&mut self, txg: u64) -> Result<(), PoolError> {
        if self.committed_since_open {
            return Err(PoolError::BadRewind);
        }
        let u = self
            .ring
            .iter()
            .find(|u| u.txg == txg)
            .ok_or(PoolError::BadRewind)?;
        self.current = *u;
        Ok(())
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

    /// Enheten, för att läsa och skriva block utanför de fasta områdena (träd och data).
    pub fn device(&mut self) -> &mut D {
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
