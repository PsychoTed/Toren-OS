// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copy-on-write B-träd med Merkle-checksummor och två kopior av varje nod.
//!
//! Nyckel `u64` → värde (högst [`MAX_VALUE`] byte). Träden ändras i minnet och skrivs i en följd
//! när transaktionen bekräftas ([`Tree::commit`]): varje ändrad nod skrivs **en gång per
//! transaktion**, oavsett hur många ändringar som gjorts i den. Det är motmedlet mot det
//! vandrande trädet (DFS.md, slitage): många små ändringar i samma transaktion delar på
//! omskrivningen av vägen till roten.
//!
//! - Varje nod är ett block med två kopior på skilda platser (den andra från en egen markör mitt
//!   i dataområdet). Pekaren i föräldern bär checksumman (Merkle-träd).
//! - Vid läsning används första kopian som stämmer med checksumman. Är en kopia trasig och den
//!   andra hel lagas den trasiga (samma innehåll skrivs tillbaka).
//! - En ändrad nod skrivs alltid till nya block (CoW). Den gamla frigörs i transaktionen och
//!   återanvänds tidigast efter fördröjningen i [`crate::space`].
//! - Vid montering verifieras hela trädet för det senaste överblocket. Går det inte (en nod
//!   trasig i båda kopiorna) går poolen tillbaka till den senaste äldre transaktion vars träd är
//!   helt, och nästa bekräftelse ersätter de nyare överblocken.
//!
//! Ingen ombalansering vid borttagning i v0: noder kan bli glesa men aldrig felaktiga. Tomma noder
//! tas bort, och en rot med ett enda barn ersätts av barnet.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::dev::{BlockDevice, IoError};
use crate::format::{
    BLKPTR_SIZE, BLOCK_SIZE, BlockAddr, BlockPtr, ChecksumAlg, CompressionAlg, EncryptionAlg,
    FormatError, ObjectType, Region, Uuid, sha384_trunc128,
};
use crate::pool::{OpenReport, Pool, PoolError};
use crate::space::{AllocError, Allocator, Reachable};

/// Största värde i byte.
pub const MAX_VALUE: usize = 1024;
/// Högsta nivå (0 = löv). Med minst två barn per inre nod räcker det långt.
pub const MAX_LEVEL: u8 = 16;

const NODE_MAGIC: [u8; 8] = *b"DFS-NODE";
const HDR: usize = 16;
const LEAF_ENTRY_HDR: usize = 10;
const INTERIOR_ENTRY: usize = 8 + BLKPTR_SIZE;
/// Största antal barn i en inre nod.
pub const MAX_CHILDREN: usize = (BLOCK_SIZE - HDR) / INTERIOR_ENTRY;

/// Fel från trädet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    /// Fel från poolen.
    Pool(PoolError),
    /// Fel från allokatorn (t.ex. fullt).
    Space(AllocError),
    /// Fel från enheten.
    Io(IoError),
    /// En nod gick inte att läsa i någon kopia, eller var ogiltig.
    Corrupt {
        /// Första kopians block.
        block: u64,
    },
    /// Inget överblock i ringen har ett helt träd.
    NoValidTree,
    /// En pekare till en trädnod bryter mot reglerna för trädnoder (typ, storlek, adresser
    /// utanför dataområdet). Upptäcks innan något läses (DFS-009).
    InvalidNodePointer {
        /// Första kopians block.
        block: u64,
    },
    /// Värdet är större än [`MAX_VALUE`].
    ValueTooLarge,
}

impl From<PoolError> for TreeError {
    fn from(e: PoolError) -> Self {
        Self::Pool(e)
    }
}
impl From<AllocError> for TreeError {
    fn from(e: AllocError) -> Self {
        Self::Space(e)
    }
}
impl From<IoError> for TreeError {
    fn from(e: IoError) -> Self {
        Self::Io(e)
    }
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for TreeError {}

/// Räknare för diagnostik.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TreeStats {
    /// Kopior som lagats vid läsning och vars lagning är beständig (enheten har flushats efter
    /// skrivningen, DFS-012). En lagning räknas först när den nått disken.
    pub repaired: u64,
    /// Kopior som visade sig trasiga (fel vid läsning eller fel checksumma), lagade eller inte.
    pub bad_copies: u64,
    /// Noder som skrivits (varje nod räknas en gång, två block).
    pub nodes_written: u64,
    /// Block som kastats med TRIM.
    pub trimmed_blocks: u64,
    /// TRIM-anrop som misslyckades (påverkar inte data).
    pub trim_errors: u64,
}

/// Vad monteringen gjorde.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TreeOpenReport {
    /// Poolens rapport.
    pub pool: OpenReport,
    /// Antal nyare överblock som hoppades över för att deras träd var skadat.
    pub rewound: u32,
}

/// Vad en skrubbning hittade ([`Tree::scrub`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrubReport {
    /// Noder som kontrollerades.
    pub nodes: u64,
    /// Trasiga kopior som hittades (läsfel eller fel checksumma).
    pub bad_copies: u64,
    /// Av dem: lagade och beständiga (bara när poolen får skrivas). Skrubbningen flushar enheten
    /// innan den rapporterar (DFS-012).
    pub repaired: u64,
    /// Noder där ingen kopia gick att läsa. Deras delträd kunde inte kontrolleras.
    pub unreadable: u64,
}

/// Räknare plus om läsningar får laga trasiga kopior. Lagning är en skrivning, så den görs bara
/// när poolen får skrivas (DFS-006).
#[derive(Debug)]
struct Reads {
    stats: TreeStats,
    repair: bool,
    /// Läs alla kopior, inte bara fram till första hela (skrubbning, DFS-010).
    check_all: bool,
    /// Lagningar som skrivits men ännu inte flushats. De räknas i `stats.repaired` först efter
    /// en lyckad flush (DFS-012): ett avbrott före den kan lämna kopian trasig.
    unflushed: u64,
    /// Poolens dataområde. Trädnoder får bara ligga här, så en pekare utanför det (t.ex. in i
    /// etiketten eller ringen) avvisas innan något läses eller lagas (DFS-009).
    data: Region,
}

#[derive(Debug)]
enum Child {
    Clean(BlockPtr),
    Dirty(Box<Node>),
}

#[derive(Debug)]
struct Node {
    level: u8,
    entries: Entries,
}

#[derive(Debug)]
enum Entries {
    Leaf(Vec<(u64, Vec<u8>)>),
    Interior(Vec<(u64, Child)>),
}

impl Node {
    fn len(&self) -> usize {
        match &self.entries {
            Entries::Leaf(v) => v.len(),
            Entries::Interior(v) => v.len(),
        }
    }

    fn encoded_size(&self) -> usize {
        HDR + match &self.entries {
            Entries::Leaf(v) => v.iter().map(|(_, val)| LEAF_ENTRY_HDR + val.len()).sum(),
            Entries::Interior(v) => v.len() * INTERIOR_ENTRY,
        }
    }

    fn min_key(&self) -> Option<u64> {
        match &self.entries {
            Entries::Leaf(v) => v.first().map(|e| e.0),
            Entries::Interior(v) => v.first().map(|e| e.0),
        }
    }

    /// Kodar en nod vars barn alla är skrivna.
    fn encode(&self) -> [u8; BLOCK_SIZE] {
        let mut b = [0u8; BLOCK_SIZE];
        b[0..8].copy_from_slice(&NODE_MAGIC);
        b[8] = self.level;
        b[9] = matches!(self.entries, Entries::Interior(_)) as u8;
        b[10..12].copy_from_slice(&(self.len() as u16).to_le_bytes());
        let mut off = HDR;
        match &self.entries {
            Entries::Leaf(v) => {
                for (k, val) in v {
                    b[off..off + 8].copy_from_slice(&k.to_le_bytes());
                    b[off + 8..off + 10].copy_from_slice(&(val.len() as u16).to_le_bytes());
                    b[off + 10..off + 10 + val.len()].copy_from_slice(val);
                    off += LEAF_ENTRY_HDR + val.len();
                }
            }
            Entries::Interior(v) => {
                for (k, c) in v {
                    let Child::Clean(p) = c else {
                        unreachable!("barn skrivs före föräldern")
                    };
                    b[off..off + 8].copy_from_slice(&k.to_le_bytes());
                    b[off + 8..off + INTERIOR_ENTRY].copy_from_slice(&BlockPtr::encode(Some(p)));
                    off += INTERIOR_ENTRY;
                }
            }
        }
        b
    }

    /// Avkodar och validerar en nod som lästs via en pekare på nivå `level`.
    fn decode(b: &[u8; BLOCK_SIZE], level: u8) -> Option<Self> {
        if b[0..8] != NODE_MAGIC || b[8] != level || level > MAX_LEVEL {
            return None;
        }
        let interior = match b[9] {
            0 => false,
            1 => true,
            _ => return None,
        };
        if interior != (level > 0) || b[12..16] != [0; 4] {
            return None;
        }
        let n = u16::from_le_bytes([b[10], b[11]]) as usize;
        if n == 0 {
            return None;
        }
        let mut off = HDR;
        let mut prev: Option<u64> = None;
        let mut key_at = |off: usize| -> Option<u64> {
            let k = u64::from_le_bytes(b[off..off + 8].try_into().ok()?);
            if prev.is_some_and(|p| p >= k) {
                return None;
            }
            prev = Some(k);
            Some(k)
        };
        let entries = if interior {
            if n > MAX_CHILDREN {
                return None;
            }
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let k = key_at(off)?;
                let raw: [u8; BLKPTR_SIZE] = b[off + 8..off + INTERIOR_ENTRY].try_into().ok()?;
                let p = BlockPtr::decode(&raw).ok()??;
                if p.obj_type != ObjectType::TreeNode
                    || p.level.checked_add(1) != Some(level)
                    || p.lsize as usize != BLOCK_SIZE
                {
                    return None;
                }
                v.push((k, Child::Clean(p)));
                off += INTERIOR_ENTRY;
            }
            Entries::Interior(v)
        } else {
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                if off + LEAF_ENTRY_HDR > BLOCK_SIZE {
                    return None;
                }
                let k = key_at(off)?;
                let len = u16::from_le_bytes([b[off + 8], b[off + 9]]) as usize;
                if len > MAX_VALUE || off + LEAF_ENTRY_HDR + len > BLOCK_SIZE {
                    return None;
                }
                v.push((k, b[off + 10..off + 10 + len].to_vec()));
                off += LEAF_ENTRY_HDR + len;
            }
            Entries::Leaf(v)
        };
        // Resten måste vara nollor: kanonisk kodning.
        if b[off..].iter().any(|&x| x != 0) {
            return None;
        }
        Some(Self { level, entries })
    }
}

/// Bara för fuzzning (`cargo fuzz` bygger med `--cfg fuzzing`): avkodar ett block som en nod på
/// nivå `level`, och kontrollerar att det som godtas kodar tillbaka till exakt samma byte
/// (kanonisk kodning). Panik betyder fel. Finns inte i vanliga byggen.
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_node_roundtrip(b: &[u8; BLOCK_SIZE], level: u8) {
    if let Some(n) = Node::decode(b, level) {
        assert_eq!(&n.encode(), b, "noden inte kanonisk");
    }
}

/// Reglerna för en pekare till en trädnod, utöver blockpekarens allmänna regler: rätt typ, ett
/// helt block, ingen komprimering eller kryptering (finns inte än), och båda kopiorna på enhet 0
/// inom dataområdet. Kontrolleras innan något läses eller lagas (DFS-009), så att en manipulerad
/// pekare varken kan ge panik (`psize` större än ett block) eller få lagningen att skriva över
/// etiketten eller ringen.
fn check_node_ptr(p: &BlockPtr, data: &Region) -> Result<(), TreeError> {
    let bad = TreeError::InvalidNodePointer {
        block: p.addr0.block,
    };
    if p.validate().is_err()
        || p.obj_type != ObjectType::TreeNode
        || p.lsize as usize != BLOCK_SIZE
        || p.psize as usize != BLOCK_SIZE
        || p.comp != CompressionAlg::None
        || p.enc != EncryptionAlg::None
        || p.level > MAX_LEVEL
    {
        return Err(bad);
    }
    for a in [p.addr0, p.addr1] {
        if a.device != 0 || !data.contains(a.block) {
            return Err(bad);
        }
    }
    Ok(())
}

/// Läser ett block via en pekare och verifierar checksumman. Lagar en trasig kopia om den
/// andra är hel.
fn read_verified<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
) -> Result<[u8; BLOCK_SIZE], TreeError> {
    check_node_ptr(p, &stats.data)?;
    let mut good: Option<[u8; BLOCK_SIZE]> = None;
    let mut bad: Vec<BlockAddr> = Vec::new();
    for a in [p.addr0, p.addr1] {
        if a.is_none() {
            continue;
        }
        // Vanliga läsningar slutar vid första hela kopian. En trasig reservkopia hittas därför
        // bara av skrubbning (`check_all`), som läser båda (DFS-010).
        if good.is_some() && !stats.check_all {
            break;
        }
        let mut buf = [0u8; BLOCK_SIZE];
        let ok = a.device == 0
            && dev.read(a.block, &mut buf).is_ok()
            && sha384_trunc128(&buf[..p.psize as usize]) == p.cksum;
        if ok {
            good.get_or_insert(buf);
        } else {
            bad.push(a);
        }
    }
    stats.stats.bad_copies += bad.len() as u64;
    let buf = good.ok_or(TreeError::Corrupt {
        block: p.addr0.block,
    })?;
    for a in bad {
        if stats.repair && a.device == 0 && dev.write(a.block, &buf).is_ok() {
            stats.unflushed += 1;
        }
    }
    Ok(buf)
}

/// Gör skrivna lagningar beständiga (DFS-012): flushar enheten och räknar dem först därefter.
/// Misslyckas flushen vet vi inte vad som nådde disken, så de räknas inte alls.
fn persist_repairs<D: BlockDevice>(dev: &mut D, stats: &mut Reads) -> Result<(), IoError> {
    let n = core::mem::take(&mut stats.unflushed);
    if n > 0 {
        dev.flush()?;
        stats.stats.repaired += n;
    }
    Ok(())
}

fn load<D: BlockDevice>(dev: &mut D, p: &BlockPtr, stats: &mut Reads) -> Result<Node, TreeError> {
    let b = read_verified(dev, p, stats)?;
    Node::decode(&b, p.level).ok_or(TreeError::Corrupt {
        block: p.addr0.block,
    })
}

/// Index för barnet som täcker `k`: sista nyckeln ≤ `k`, eller 0.
fn child_index<T>(v: &[(u64, T)], k: u64) -> usize {
    match v.binary_search_by_key(&k, |e| e.0) {
        Ok(i) => i,
        Err(0) => 0,
        Err(i) => i - 1,
    }
}

/// Resultat av en inläggning: gammalt värde och eventuell ny högersyskon (minsta nyckel, nod).
type InsertResult = Result<(Option<Vec<u8>>, Option<(u64, Node)>), TreeError>;

struct Ctx<'a, D> {
    dev: &'a mut D,
    to_free: &'a mut Vec<BlockPtr>,
    stats: &'a mut Reads,
}

impl<D: BlockDevice> Ctx<'_, D> {
    /// Gör ett barn ändringsbart. En ren nod läses, och dess block frigörs vid bekräftelsen.
    fn dirty<'c>(&mut self, c: &'c mut Child) -> Result<&'c mut Node, TreeError> {
        if let Child::Clean(p) = c {
            let p = *p;
            let node = load(self.dev, &p, self.stats)?;
            self.to_free.push(p);
            *c = Child::Dirty(Box::new(node));
        }
        match c {
            Child::Dirty(n) => Ok(n),
            Child::Clean(_) => unreachable!(),
        }
    }

    /// Lägger in i `node`. Returnerar en ny högersyskon om noden delades.
    fn insert(&mut self, node: &mut Node, k: u64, v: Vec<u8>) -> InsertResult {
        let old = match &mut node.entries {
            Entries::Leaf(e) => match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) => Some(core::mem::replace(&mut e[i].1, v)),
                Err(i) => {
                    e.insert(i, (k, v));
                    None
                }
            },
            Entries::Interior(e) => {
                let i = child_index(e, k);
                let child = self.dirty(&mut e[i].1)?;
                let (old, split) = self.insert(child, k, v)?;
                if k < e[i].0 {
                    e[i].0 = k;
                }
                if let Some((sk, right)) = split {
                    e.insert(i + 1, (sk, Child::Dirty(Box::new(right))));
                }
                old
            }
        };
        Ok((old, split_if_needed(node)))
    }

    /// Tar bort ur `node`. Tomma barn tas bort.
    fn remove(&mut self, node: &mut Node, k: u64) -> Result<Option<Vec<u8>>, TreeError> {
        match &mut node.entries {
            Entries::Leaf(e) => Ok(match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) => Some(e.remove(i).1),
                Err(_) => None,
            }),
            Entries::Interior(e) => {
                if k < e[0].0 {
                    return Ok(None);
                }
                let i = child_index(e, k);
                // Gå inte ner i (och skriv om) ett barn i onödan: bara om nyckeln kan finnas där.
                if !self.contains(&mut e[i].1, k)? {
                    return Ok(None);
                }
                let child = self.dirty(&mut e[i].1)?;
                let old = self.remove(child, k)?;
                if child.len() == 0 {
                    e.remove(i);
                }
                Ok(old)
            }
        }
    }

    fn contains(&mut self, c: &mut Child, k: u64) -> Result<bool, TreeError> {
        Ok(get_in(self.dev, c, k, self.stats)?.is_some())
    }
}

fn get_in<D: BlockDevice>(
    dev: &mut D,
    c: &Child,
    k: u64,
    stats: &mut Reads,
) -> Result<Option<Vec<u8>>, TreeError> {
    let loaded;
    let node: &Node = match c {
        Child::Dirty(n) => n,
        Child::Clean(p) => {
            loaded = load(dev, p, stats)?;
            &loaded
        }
    };
    match &node.entries {
        Entries::Leaf(e) => Ok(e
            .binary_search_by_key(&k, |x| x.0)
            .ok()
            .map(|i| e[i].1.clone())),
        Entries::Interior(e) => {
            if k < e[0].0 {
                return Ok(None);
            }
            get_in(dev, &e[child_index(e, k)].1, k, stats)
        }
    }
}

/// Delar en nod som inte ryms i ett block. Returnerar högerhalvan och dess minsta nyckel.
fn split_if_needed(node: &mut Node) -> Option<(u64, Node)> {
    let fits = match &node.entries {
        Entries::Leaf(_) => node.encoded_size() <= BLOCK_SIZE,
        Entries::Interior(e) => e.len() <= MAX_CHILDREN,
    };
    if fits {
        return None;
    }
    let right = match &mut node.entries {
        Entries::Leaf(e) => {
            // Dela efter storlek så att båda halvorna ryms.
            let total: usize = e.iter().map(|x| LEAF_ENTRY_HDR + x.1.len()).sum();
            let mut acc = 0;
            let mut at = e.len() - 1;
            for (i, x) in e.iter().enumerate() {
                acc += LEAF_ENTRY_HDR + x.1.len();
                if acc * 2 >= total {
                    at = (i + 1).min(e.len() - 1);
                    break;
                }
            }
            Entries::Leaf(e.split_off(at.max(1)))
        }
        Entries::Interior(e) => {
            let at = e.len() / 2;
            Entries::Interior(e.split_off(at))
        }
    };
    let right = Node {
        level: node.level,
        entries: right,
    };
    let k = right.min_key().expect("högerhalvan är aldrig tom");
    Some((k, right))
}

/// Ett B-träd i en pool. Äger poolen och allokatorn.
#[derive(Debug)]
pub struct Tree<D> {
    pool: Pool<D>,
    space: Allocator,
    root: Option<Child>,
    to_free: Vec<BlockPtr>,
    stats: Reads,
}

impl<D: BlockDevice> Tree<D> {
    /// Skapar en pool med ett tomt träd. `trim` slår på TRIM av frigjorda block.
    pub fn create(
        dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
    ) -> Result<Self, TreeError> {
        let pool = Pool::create(dev, pool_uuid, device_uuid)?;
        let pool_data = pool.label().geometry.data;
        let space = Allocator::new(pool.label().geometry.data, pool.txg(), trim);
        Ok(Self {
            pool,
            space,
            root: None,
            to_free: Vec::new(),
            stats: Reads {
                stats: TreeStats::default(),
                repair: true,
                check_all: false,
                unflushed: 0,
                data: pool_data,
            },
        })
    }

    /// Monterar poolen och trädet. Verifierar hela trädet för det senaste överblocket (varje nod
    /// läses och kontrolleras, trasiga kopior lagas). Är det trasigt används det senaste äldre
    /// överblocket vars träd är helt. Allokatorn byggs från allt som går att nå från ringen.
    pub fn open(dev: D, trim: bool) -> Result<(Self, TreeOpenReport), TreeError> {
        let (mut pool, pool_report) = Pool::open(dev)?;
        // Lagning vid läsning bara om det nyaste överblocket får skrivas, och för varje träd
        // bara om dess eget överblock också får det (samma regel som Pool::rewind, DFS-004).
        let newest_rw = pool.check_writable().is_ok();
        let mut stats = Reads {
            stats: TreeStats::default(),
            repair: false,
            check_all: false,
            unflushed: 0,
            data: pool.label().geometry.data,
        };
        let ring: Vec<_> = pool.ring().to_vec();
        // block → (längd, högsta txg som pekar på det)
        let mut reach: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        let mut verified = BTreeMap::new();
        let mut chosen = None;
        let mut rewound = 0;
        for ub in &ring {
            stats.repair =
                newest_rw && ub.features.mount_mode() == Ok(crate::format::MountMode::ReadWrite);
            let complete = match &ub.root {
                None => true,
                Some(r) => walk(
                    pool.device_unchecked(),
                    r,
                    ub.txg,
                    &mut reach,
                    &mut verified,
                    &mut stats,
                )?,
            };
            if chosen.is_none() {
                if complete {
                    chosen = Some(*ub);
                } else {
                    rewound += 1;
                }
            }
        }
        // Lagningar under monteringen räknas bara om de blev beständiga (DFS-012). Lagningen är
        // ett tillägg: misslyckas flushen går det ändå att läsa från den hela kopian, så
        // monteringen fortsätter.
        let _ = persist_repairs(pool.device_unchecked(), &mut stats);
        let chosen = chosen.ok_or(TreeError::NoValidTree)?;
        if chosen.txg != pool.txg() {
            pool.rewind(chosen.txg)?;
        }
        let items = reach
            .into_iter()
            .map(|(start, (len, last_ref_txg))| Reachable {
                start,
                len,
                last_ref_txg,
            });
        let space = Allocator::from_reachable(pool.label().geometry.data, chosen.txg, trim, items)?;
        let root = chosen.root.map(Child::Clean);
        stats.repair = pool.check_writable().is_ok();
        let tree = Self {
            pool,
            space,
            root,
            to_free: Vec::new(),
            stats,
        };
        Ok((
            tree,
            TreeOpenReport {
                pool: pool_report,
                rewound,
            },
        ))
    }

    /// Värdet för `k`.
    pub fn get(&mut self, k: u64) -> Result<Option<Vec<u8>>, TreeError> {
        match &self.root {
            None => Ok(None),
            Some(c) => get_in(self.pool.device_unchecked(), c, k, &mut self.stats),
        }
    }

    /// Lägger in eller ersätter. Returnerar det gamla värdet. Beständigt först efter
    /// [`commit`](Self::commit).
    pub fn insert(&mut self, k: u64, v: &[u8]) -> Result<Option<Vec<u8>>, TreeError> {
        if v.len() > MAX_VALUE {
            return Err(TreeError::ValueTooLarge);
        }
        let mut root = match self.root.take() {
            None => Child::Dirty(Box::new(Node {
                level: 0,
                entries: Entries::Leaf(Vec::new()),
            })),
            Some(c) => c,
        };
        let r = self.with_ctx(|ctx| {
            let node = ctx.dirty(&mut root)?;
            let (old, split) = ctx.insert(node, k, v.to_vec())?;
            if let Some((sk, right)) = split {
                let left_key = node.min_key().unwrap_or(0).min(k);
                let level = node.level + 1;
                let left = core::mem::replace(&mut root, Child::Clean(dummy_ptr()));
                root = Child::Dirty(Box::new(Node {
                    level,
                    entries: Entries::Interior(vec![
                        (left_key, left),
                        (sk, Child::Dirty(Box::new(right))),
                    ]),
                }));
            }
            Ok(old)
        });
        self.root = Some(root);
        r
    }

    /// Tar bort `k`. Returnerar det gamla värdet.
    pub fn remove(&mut self, k: u64) -> Result<Option<Vec<u8>>, TreeError> {
        let Some(mut root) = self.root.take() else {
            return Ok(None);
        };
        let r = self.with_ctx(|ctx| {
            if !ctx.contains(&mut root, k)? {
                return Ok(None);
            }
            let node = ctx.dirty(&mut root)?;
            ctx.remove(node, k)
        });
        // Krymp roten: tom rot → inget träd, inre rot med ett barn → barnet.
        loop {
            match &mut root {
                Child::Dirty(n) if n.len() == 0 => {
                    self.root = None;
                    return r;
                }
                Child::Dirty(n) if n.len() == 1 && n.level > 0 => {
                    let Entries::Interior(e) = &mut n.entries else {
                        unreachable!()
                    };
                    root = e.pop().expect("ett barn").1;
                }
                _ => break,
            }
        }
        self.root = Some(root);
        r
    }

    /// Alla nycklar och värden i ordning (för tester och `dfs-recovery`).
    pub fn scan(&mut self) -> Result<Vec<(u64, Vec<u8>)>, TreeError> {
        let mut out = Vec::new();
        if let Some(c) = &self.root {
            scan_in(self.pool.device_unchecked(), c, &mut out, &mut self.stats)?;
        }
        Ok(out)
    }

    /// Skriver alla ändrade noder (barn före föräldrar, varje nod en gång, två kopior),
    /// frigör de gamla och bekräftar transaktionen. Efter `Ok` är allt beständigt.
    ///
    /// Skrivrätten prövas innan något skrivs (DFS-006): en skrivskyddad eller trasig pool ger
    /// fel utan en enda skrivning. Ett fel efter att skrivningarna börjat gör poolen trasig
    /// ([`PoolError::Failed`]) tills den monteras om, eftersom det inte går att veta vad som
    /// nådde disken och allokatorns tillstånd inte längre stämmer.
    pub fn commit(&mut self) -> Result<u64, TreeError> {
        self.pool.check_writable()?;
        let txg = self.pool.next_txg();
        let r = self.commit_inner(txg);
        if r.is_err() {
            self.pool.mark_failed();
            self.stats.repair = false;
        }
        r
    }

    fn commit_inner(&mut self, txg: u64) -> Result<u64, TreeError> {
        let root_ptr = match &mut self.root {
            None => None,
            Some(c) => Some(write_child(
                self.pool.device_mut()?,
                &mut self.space,
                c,
                txg,
                &mut self.stats,
            )?),
        };
        for p in core::mem::take(&mut self.to_free) {
            for a in [p.addr0, p.addr1] {
                if !a.is_none() {
                    self.space.free_on_disk(a.block, p.blocks(), txg)?;
                }
            }
        }
        let committed = self.pool.commit(root_ptr)?;
        debug_assert_eq!(committed, txg);
        // Bekräftelsen flushar efter alla tidigare skrivningar, också lagningar (DFS-012).
        self.stats.stats.repaired += core::mem::take(&mut self.stats.unflushed);
        self.space.txg_committed(txg)?;
        for (s, l) in self.space.take_trim() {
            if self.pool.device_mut()?.discard(s, l).is_err() {
                self.stats.stats.trim_errors += 1;
            } else {
                self.stats.stats.trimmed_blocks += l;
            }
        }
        Ok(txg)
    }

    /// Skrubbning (DFS-010): läser **båda** kopiorna av varje nod i det senast bekräftade trädet,
    /// kontrollerar checksummorna och lagar en trasig kopia från den hela (bara när poolen får
    /// skrivas). Vanliga läsningar och monteringen läser bara tills en kopia stämmer, så en trasig
    /// reservkopia märks först här. Ändringar som inte bekräftats berörs inte.
    ///
    /// Kostnaden är en läsning av två block per nod i trädet, så skrubbning körs när systemet
    /// väljer (t.ex. schemalagt), inte vid varje montering.
    pub fn scrub(&mut self) -> Result<ScrubReport, TreeError> {
        let before = self.stats.stats;
        let mut report = ScrubReport::default();
        if let Some(root) = self.pool.root() {
            self.stats.repair = self.pool.check_writable().is_ok();
            self.stats.check_all = true;
            let r = scrub_in(
                self.pool.device_unchecked(),
                &root,
                &mut self.stats,
                &mut report,
            );
            self.stats.check_all = false;
            r?;
        }
        // DFS-012: en lagning är klar först när den är beständig. Flusha innan den rapporteras;
        // misslyckas flushen returneras felet och inget räknas som lagat.
        if self.stats.unflushed > 0 {
            let dev = match self.pool.device_mut() {
                Ok(d) => d,
                Err(e) => {
                    self.stats.unflushed = 0;
                    return Err(e.into());
                }
            };
            persist_repairs(dev, &mut self.stats)?;
        }
        report.bad_copies = self.stats.stats.bad_copies - before.bad_copies;
        report.repaired = self.stats.stats.repaired - before.repaired;
        Ok(report)
    }

    /// Räknare.
    pub fn stats(&self) -> TreeStats {
        self.stats.stats
    }

    /// Poolen (för diagnostik). Skrivning till enheten går bara via
    /// [`Pool::device_mut`], som kontrollerar skrivrätten.
    pub fn pool(&mut self) -> &mut Pool<D> {
        &mut self.pool
    }

    /// Allokatorn (för diagnostik).
    pub fn space(&self) -> &Allocator {
        &self.space
    }

    /// Avmonterar och lämnar tillbaka enheten. Ändringar efter senaste `commit` försvinner.
    pub fn into_device(self) -> D {
        self.pool.into_device()
    }

    fn with_ctx<T>(
        &mut self,
        f: impl FnOnce(&mut Ctx<'_, D>) -> Result<T, TreeError>,
    ) -> Result<T, TreeError> {
        let mut ctx = Ctx {
            dev: self.pool.device_unchecked(),
            to_free: &mut self.to_free,
            stats: &mut self.stats,
        };
        f(&mut ctx)
    }
}

/// Platshållare som bara finns ett ögonblick medan roten byts ut. Skrivs aldrig.
fn dummy_ptr() -> BlockPtr {
    BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: 1,
        },
        addr1: BlockAddr::default(),
        lsize: 1,
        psize: 1,
        birth_txg: 1,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type: ObjectType::Data,
        level: 0,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0; 16],
        tag: [0; 16],
    }
}

fn scan_in<D: BlockDevice>(
    dev: &mut D,
    c: &Child,
    out: &mut Vec<(u64, Vec<u8>)>,
    stats: &mut Reads,
) -> Result<(), TreeError> {
    let loaded;
    let node: &Node = match c {
        Child::Dirty(n) => n,
        Child::Clean(p) => {
            loaded = load(dev, p, stats)?;
            &loaded
        }
    };
    match &node.entries {
        Entries::Leaf(e) => out.extend(e.iter().cloned()),
        Entries::Interior(e) => {
            for (_, c) in e {
                scan_in(dev, c, out, stats)?;
            }
        }
    }
    Ok(())
}

fn scrub_in<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
    report: &mut ScrubReport,
) -> Result<(), TreeError> {
    report.nodes += 1;
    let node = match load(dev, p, stats) {
        Ok(n) => n,
        Err(TreeError::Corrupt { .. } | TreeError::InvalidNodePointer { .. }) => {
            report.unreadable += 1;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if let Entries::Interior(e) = &node.entries {
        for (_, c) in e {
            if let Child::Clean(cp) = c {
                scrub_in(dev, cp, stats, report)?;
            }
        }
    }
    Ok(())
}

/// Skriver ett ändrat barn (och dess ändrade barn) och gör det rent.
fn write_child<D: BlockDevice>(
    dev: &mut D,
    space: &mut Allocator,
    c: &mut Child,
    txg: u64,
    stats: &mut Reads,
) -> Result<BlockPtr, TreeError> {
    let node = match c {
        Child::Clean(p) => return Ok(*p),
        Child::Dirty(n) => n,
    };
    if let Entries::Interior(e) = &mut node.entries {
        for (_, child) in e.iter_mut() {
            write_child(dev, space, child, txg, stats)?;
        }
    }
    let block = node.encode();
    let a0 = space.alloc(1)?;
    let a1 = space.alloc_ditto(1)?;
    dev.write(a0.start(), &block)?;
    dev.write(a1.start(), &block)?;
    let p = BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: a0.start(),
        },
        addr1: BlockAddr {
            device: 0,
            block: a1.start(),
        },
        lsize: BLOCK_SIZE as u32,
        psize: BLOCK_SIZE as u32,
        birth_txg: txg,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::Sha384Trunc128,
        obj_type: ObjectType::TreeNode,
        level: node.level,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: sha384_trunc128(&block),
        tag: [0; 16],
    };
    p.validate()
        .map_err(|_: FormatError| TreeError::Corrupt { block: a0.start() })?;
    stats.stats.nodes_written += 1;
    *c = Child::Clean(p);
    Ok(p)
}

/// Går igenom ett träd vid montering och noterar alla block. Returnerar om trädet var helt.
/// Delade delträd som redan gåtts igenom (från ett nyare överblock) läses inte igen, men deras
/// resultat (helt eller inte) gäller också här.
fn walk<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    txg: u64,
    reach: &mut BTreeMap<u64, (u64, u64)>,
    verified: &mut BTreeMap<[u8; BLKPTR_SIZE], Visit>,
    stats: &mut Reads,
) -> Result<bool, TreeError> {
    // DFS-008: att ett block är nåbart och att delträdet under det är helt är två olika saker.
    // Resultatet för delträdet sparas per pekare, så att ett äldre träd som delar en nod med ett
    // trasigt barn också räknas som trasigt. Tidigare räckte det att noden redan var besökt.
    // Nyckeln är hela pekaren: en annan pekare till samma block (t.ex. en ogiltig) får inte ärva
    // eller förstöra resultatet. Ett delat delträd nås alltid via samma pekare.
    let key = BlockPtr::encode(Some(p));
    // DFS-011: bara en nod som faktiskt lästs och godkänts får läggas in bland de nåbara blocken,
    // också när samma pekare dyker upp igen i ett annat överblock. En ogiltig eller oläsbar pekare
    // (t.ex. in i ringen) skulle annars hamna i allokatorn och stoppa monteringen, trots att ett
    // äldre helt träd hittats.
    match verified.get(&key) {
        Some(Visit::Rejected) => return Ok(false),
        Some(&Visit::Loaded { complete }) => {
            record(reach, p, txg);
            return Ok(complete);
        }
        None => {}
    }
    let node = match load(dev, p, stats) {
        Ok(n) => n,
        Err(TreeError::Corrupt { .. } | TreeError::InvalidNodePointer { .. }) => {
            verified.insert(key, Visit::Rejected);
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    record(reach, p, txg);
    let mut complete = true;
    if let Entries::Interior(e) = &node.entries {
        for (_, c) in e {
            if let Child::Clean(cp) = c {
                complete &= walk(dev, cp, txg, reach, verified, stats)?;
            }
        }
    }
    verified.insert(key, Visit::Loaded { complete });
    Ok(complete)
}

/// Resultatet av att gå igenom ett delträd vid montering, sparat per pekare.
#[derive(Debug, Clone, Copy)]
enum Visit {
    /// Pekaren var ogiltig eller noden oläsbar. Dess block är inte nåbara.
    Rejected,
    /// Noden lästes; `complete` säger om hela delträdet under den var helt.
    Loaded { complete: bool },
}

/// Noterar en nods block som nåbara (båda kopiorna), med högsta txg som pekar på dem.
fn record(reach: &mut BTreeMap<u64, (u64, u64)>, p: &BlockPtr, txg: u64) {
    for a in [p.addr0, p.addr1] {
        if !a.is_none() {
            reach.entry(a.block).or_insert((p.blocks(), txg));
        }
    }
}
