// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copy-on-write B-träd med Merkle-checksummor och två kopior av varje nod.
//!
//! Nyckel ([`Key`]: objekt, sort, position) → värde. Ett värde ligger antingen direkt i lövet
//! (högst [`MAX_VALUE`] byte) eller i egna datablock som lövet pekar på (högst [`MAX_DATA`] byte,
//! [`Tree::insert_data`]). Träden ändras i minnet och skrivs i en följd när transaktionen
//! bekräftas ([`Tree::commit`]): varje ändrad nod och varje ändrat datavärde skrivs **en gång per
//! transaktion**, oavsett hur många ändringar som gjorts i den. Det är motmedlet mot det
//! vandrande trädet (TFS.md, slitage): många små ändringar i samma transaktion delar på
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
//! Datablock har en kopia (fildata, inte metadata) och läses inte vid monteringen: pekaren
//! kontrolleras och blocken räknas som använda, men innehållet verifieras först när det läses
//! eller skrubbas. Att läsa all data vid varje montering vore att läsa hela disken.
//!
//! Ingen ombalansering vid borttagning i v0: noder kan bli glesa men aldrig felaktiga. Tomma noder
//! tas bort, och en rot med ett enda barn ersätts av barnet.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;

use crate::cache::NodeCache;
use crate::crypto::{Crypt, CryptError, Entropy, KeyRing};
use crate::dev::{BlockDevice, IoError};
use crate::format::{
    BLKPTR_SIZE, BLOCK_SIZE, BlockAddr, BlockPtr, ChecksumAlg, CompressionAlg, EncryptionAlg,
    Features, FormatError, INCOMPAT_ENCRYPTION, ObjectType, Region, Uuid,
};
use crate::keys::{self, Argon2Params, KeysError, Keystore, Secret, UnlockLimits};
use crate::pool::{OpenReport, Pool, PoolError};
use crate::space::{AllocError, Allocator, Reached};

/// Största värde i byte som ligger direkt i lövet.
pub const MAX_VALUE: usize = 1024;
/// Största värde i byte som ligger i egna datablock ([`Tree::insert_data`]): 32 block.
pub const MAX_DATA: usize = 128 * 1024;
/// Storlek på en kodad nyckel.
pub const KEY_SIZE: usize = 17;
/// Högsta nivå (0 = löv). Med minst två barn per inre nod räcker det långt.
pub const MAX_LEVEL: u8 = 16;

const NODE_MAGIC: [u8; 8] = *b"TFS-NODE";
const HDR: usize = 16;
/// Nyckel, värdets sort (0 = i lövet, 1 = pekare till datablock) och längd.
const LEAF_ENTRY_HDR: usize = KEY_SIZE + 1 + 2;
const INTERIOR_ENTRY: usize = KEY_SIZE + BLKPTR_SIZE;
const VAL_INLINE: u8 = 0;
const VAL_DATA: u8 = 1;
/// Leaf value: root pointer of a subtree (only in the pool's own tree).
const VAL_TREE: u8 = 2;
/// Största antal barn i en inre nod.
pub const MAX_CHILDREN: usize = (BLOCK_SIZE - HDR) / INTERIOR_ENTRY;

/// Nyckel i trädet. Ordnas efter objekt, sort och position i den ordningen, så att allt som hör
/// till ett objekt ligger intill varandra och kan läsas med [`Tree::range`]. Trädet tolkar inte
/// fälten; det gör lagret ovanpå (filer och kataloger).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Key {
    /// Objekt (t.ex. en fil).
    pub obj: u64,
    /// Sort av post för objektet.
    pub kind: u8,
    /// Position inom sorten (t.ex. byteposition i en fil).
    pub off: u64,
}

impl Key {
    /// Minsta nyckeln.
    pub const MIN: Self = Self::new(0, 0, 0);
    /// Största nyckeln.
    pub const MAX: Self = Self::new(u64::MAX, u8::MAX, u64::MAX);

    /// Ny nyckel.
    pub const fn new(obj: u64, kind: u8, off: u64) -> Self {
        Self { obj, kind, off }
    }

    fn encode(&self, b: &mut [u8]) {
        b[0..8].copy_from_slice(&self.obj.to_le_bytes());
        b[8] = self.kind;
        b[9..17].copy_from_slice(&self.off.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Self {
        let u = |r: core::ops::Range<usize>| {
            let mut x = [0u8; 8];
            x.copy_from_slice(&b[r]);
            u64::from_le_bytes(x)
        };
        Self::new(u(0..8), b[8], u(9..17))
    }
}

/// En `u64` som nyckel: objekt 0, sort 0, position `off`. För tester och enkla användare av
/// trädet som bara behöver ett tal som nyckel.
impl From<u64> for Key {
    fn from(off: u64) -> Self {
        Self::new(0, 0, off)
    }
}

/// Det tidigare värdet vid [`Tree::insert`], [`Tree::insert_data`] och [`Tree::remove`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prev {
    /// Värdet låg i lövet.
    Inline(Vec<u8>),
    /// Värdet låg i datablock (läses inte i onödan; blocken frigörs vid bekräftelsen).
    Data {
        /// Längd i byte.
        len: u32,
    },
}

impl Prev {
    /// Värdet om det låg i lövet.
    pub fn into_inline(self) -> Option<Vec<u8>> {
        match self {
            Self::Inline(v) => Some(v),
            Self::Data { .. } => None,
        }
    }
}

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
    /// Värdet är större än [`MAX_VALUE`] (i lövet) eller [`MAX_DATA`] (i datablock), eller ett
    /// datavärde är tomt.
    ValueTooLarge,
    /// En pekare till datablock bryter mot reglerna (typ, storlek, adresser utanför
    /// dataområdet). Upptäcks innan något läses.
    InvalidDataPointer {
        /// Första kopians block.
        block: u64,
    },
    /// The key holds a subtree. Use [`Tree::sub`] and [`Tree::remove_subtree`].
    IsSubtree,
    /// There is no subtree at the key (it is missing or holds a plain value).
    NoSubtree,
    /// [`Tree::create_subtree`]: the key already exists.
    KeyExists,
    /// [`Tree::rollback_subtree`]: the source has changes that are not committed, or blocks
    /// newer than the destination keeps, so it is not a clone the destination may take over.
    NotAClone,
    /// Encryption error (see [`CryptError`]). [`CryptError::Auth`]: a block with a correct
    /// checksum failed authentication (wrong key, or forged).
    Crypt(CryptError),
    /// The pool is encrypted: open it with [`Tree::open_sealed`] or [`Tree::open_encrypted`].
    Locked,
    /// Key area error (see [`KeysError`]). [`KeysError::WrongSecret`]: no slot opened.
    Keys(KeysError),
    /// [`Tree::open_encrypted`]: no transaction in the pool is encrypted.
    NotEncrypted,
    /// The tree has changes that must be committed before editing the key area.
    Uncommitted,
}

impl From<KeysError> for TreeError {
    fn from(e: KeysError) -> Self {
        Self::Keys(e)
    }
}

impl From<CryptError> for TreeError {
    fn from(e: CryptError) -> Self {
        Self::Crypt(e)
    }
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
    /// Datavärden som skrivits till datablock.
    pub data_written: u64,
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
    /// Datavärden (pekare till datablock) som kontrollerades.
    pub data: u64,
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
    /// Keys of an encrypted pool. `Some` means every block must be encrypted, `None` that none
    /// may be: a pointer that says otherwise is rejected before anything is read.
    crypt: Option<Crypt>,
    /// Off until [`Tree::cache_nodes`].
    nodes: NodeCache,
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
    Leaf(Vec<(Key, Val)>),
    Interior(Vec<(Key, Child)>),
}

/// Where an encrypted mount gets its keys.
enum KeySource<'a> {
    /// The caller's key ring ([`Tree::open_encrypted`]).
    Ring(KeyRing),
    /// A secret for the key area ([`Tree::open_sealed`]).
    Secret(Secret<'a>, UnlockLimits),
    /// A key area already unlocked from the same device ([`Tree::try_unlock`]).
    Unlocked(Box<Keystore>),
}

/// Adds the key generation of every block reachable from `p` to `used`, and the owner of every
/// subtree, empty ones too, to `owners`. Blocks already in `seen` (shared between transactions or
/// with snapshots) are walked once.
fn used_gens<D: BlockDevice>(
    dev: &mut D,
    stats: &mut Reads,
    p: &BlockPtr,
    seen: &mut BTreeSet<u64>,
    used: &mut BTreeSet<u32>,
    owners: &mut BTreeSet<u64>,
) -> Result<(), TreeError> {
    used.insert(p.key_gen);
    if !seen.insert(p.addr0.block) {
        return Ok(());
    }
    let node = load(dev, p, stats)?;
    match &node.entries {
        Entries::Interior(e) => {
            for (_, c) in e {
                if let Child::Clean(q) = c {
                    used_gens(dev, stats, q, seen, used, owners)?;
                }
            }
        }
        Entries::Leaf(e) => {
            for (k, v) in e {
                if matches!(v, Val::Tree(_)) {
                    owners.insert(k.obj);
                }
                match v {
                    Val::Data(Data::Clean(q)) => {
                        used.insert(q.key_gen);
                    }
                    Val::Tree(Some(Child::Clean(q))) => {
                        used_gens(dev, stats, q, seen, used, owners)?;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// Ett värde i ett löv.
#[derive(Debug)]
enum Val {
    /// Ligger direkt i lövet.
    Inline(Vec<u8>),
    /// Ligger i egna datablock.
    Data(Data),
    /// Root of a subtree (`None` = empty subtree). Only in the pool's own tree: a subtree node
    /// never holds one, so trees nest exactly one level.
    Tree(Option<Child>),
}

#[derive(Debug, Clone)]
enum Data {
    /// Skrivet; pekaren ligger i lövet.
    Clean(BlockPtr),
    /// Ändrat i den här transaktionen; skrivs vid bekräftelsen (en gång, hur många gånger värdet
    /// än ändrats).
    Dirty(Vec<u8>),
}

impl Val {
    /// Byte som värdet tar i lövet.
    fn disk_len(&self) -> usize {
        match self {
            Self::Inline(v) => v.len(),
            Self::Data(_) | Self::Tree(_) => BLKPTR_SIZE,
        }
    }

    fn prev(self) -> Prev {
        match self {
            Self::Inline(v) => Prev::Inline(v),
            Self::Data(Data::Clean(p)) => Prev::Data { len: p.lsize },
            Self::Data(Data::Dirty(v)) => Prev::Data {
                len: v.len() as u32,
            },
            // The plain-value paths refuse subtrees (`IsSubtree`) before replacing or removing.
            Self::Tree(_) => unreachable!("subtrees are removed with remove_subtree"),
        }
    }

    /// The value of kind `kind` in a leaf of type `ty`, from its bytes.
    fn decode(kind: u8, d: &[u8], ty: ObjectType) -> Option<Self> {
        Some(match kind {
            VAL_INLINE => Self::Inline(d.to_vec()),
            VAL_DATA => {
                let raw: [u8; BLKPTR_SIZE] = d.try_into().ok()?;
                let p = BlockPtr::decode(&raw).ok()??;
                if p.obj_type != ObjectType::Data {
                    return None;
                }
                Self::Data(Data::Clean(p))
            }
            VAL_TREE if ty == ObjectType::TreeNode => {
                let raw: [u8; BLKPTR_SIZE] = d.try_into().ok()?;
                match BlockPtr::decode(&raw).ok()? {
                    None => Self::Tree(None),
                    Some(p) => {
                        if p.obj_type != ObjectType::SubtreeNode || p.lsize as usize != BLOCK_SIZE {
                            return None;
                        }
                        Self::Tree(Some(Child::Clean(p)))
                    }
                }
            }
            _ => return None,
        })
    }

    /// Pekaren till datablock som inte längre används när värdet ersätts eller tas bort.
    fn freed(&self) -> Option<BlockPtr> {
        match self {
            Self::Data(Data::Clean(p)) => Some(*p),
            _ => None,
        }
    }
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
            Entries::Leaf(v) => v
                .iter()
                .map(|(_, val)| LEAF_ENTRY_HDR + val.disk_len())
                .sum(),
            Entries::Interior(v) => v.len() * INTERIOR_ENTRY,
        }
    }

    fn min_key(&self) -> Option<Key> {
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
                    k.encode(&mut b[off..off + KEY_SIZE]);
                    let len = val.disk_len();
                    let h = off + KEY_SIZE;
                    b[h + 1..h + 3].copy_from_slice(&(len as u16).to_le_bytes());
                    let d = h + 3..h + 3 + len;
                    match val {
                        Val::Inline(x) => {
                            b[h] = VAL_INLINE;
                            b[d].copy_from_slice(x);
                        }
                        Val::Data(Data::Clean(p)) => {
                            b[h] = VAL_DATA;
                            b[d].copy_from_slice(&BlockPtr::encode(Some(p)));
                        }
                        Val::Data(Data::Dirty(_)) => unreachable!("data skrivs före lövet"),
                        Val::Tree(t) => {
                            b[h] = VAL_TREE;
                            let p = match t {
                                None => None,
                                Some(Child::Clean(p)) => Some(p),
                                Some(Child::Dirty(_)) => {
                                    unreachable!("subtrees are written before the leaf")
                                }
                            };
                            b[d].copy_from_slice(&BlockPtr::encode(p));
                        }
                    }
                    off += LEAF_ENTRY_HDR + len;
                }
            }
            Entries::Interior(v) => {
                for (k, c) in v {
                    let Child::Clean(p) = c else {
                        unreachable!("barn skrivs före föräldern")
                    };
                    k.encode(&mut b[off..off + KEY_SIZE]);
                    b[off + KEY_SIZE..off + INTERIOR_ENTRY]
                        .copy_from_slice(&BlockPtr::encode(Some(p)));
                    off += INTERIOR_ENTRY;
                }
            }
        }
        b
    }

    /// Avkodar och validerar en nod som lästs via en pekare på nivå `level` och av typen `ty`
    /// (`TreeNode` for the pool's tree, `SubtreeNode` for a subtree).
    fn decode(b: &[u8; BLOCK_SIZE], level: u8, ty: ObjectType) -> Option<Self> {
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
        let mut prev: Option<Key> = None;
        let mut key_at = |off: usize| -> Option<Key> {
            let k = Key::decode(&b[off..off + KEY_SIZE]);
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
                let raw: [u8; BLKPTR_SIZE] =
                    b[off + KEY_SIZE..off + INTERIOR_ENTRY].try_into().ok()?;
                let p = BlockPtr::decode(&raw).ok()??;
                if p.obj_type != ty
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
                let h = off + KEY_SIZE;
                let len = u16::from_le_bytes([b[h + 1], b[h + 2]]) as usize;
                if len > MAX_VALUE || off + LEAF_ENTRY_HDR + len > BLOCK_SIZE {
                    return None;
                }
                let val = Val::decode(b[h], &b[h + 3..h + 3 + len], ty)?;
                v.push((k, val));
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

/// What [`find`] found in a node.
#[derive(Debug)]
enum Found {
    /// The value, in a leaf.
    Val(Val),
    /// The child that has the key, if any does.
    Child(BlockPtr),
    /// No such key in the whole tree below.
    Nothing,
}

/// Looks for `k` in the bytes of a node that was read through a pointer of type `ty`, and decodes only
/// the entry that it finds. The same answer as [`Node::decode`] and a search in its entries, but only for bytes
/// that [`load`] has accepted: this does not check the rest of them. `None`: `load` has to say what is wrong.
fn find(b: &[u8; BLOCK_SIZE], ty: ObjectType, k: Key) -> Option<Found> {
    let n = usize::from(u16::from_le_bytes([b[10], b[11]]));
    let entry = |at: usize, len: usize| b.get(at..at.checked_add(len)?);
    if b[9] == 0 {
        let mut off = HDR;
        for _ in 0..n {
            let h = entry(off, LEAF_ENTRY_HDR)?;
            let len = usize::from(u16::from_le_bytes([h[KEY_SIZE + 1], h[KEY_SIZE + 2]]));
            match Key::decode(h).cmp(&k) {
                Ordering::Less => off += LEAF_ENTRY_HDR + len,
                Ordering::Equal => {
                    let d = entry(off + LEAF_ENTRY_HDR, len)?;
                    return Val::decode(h[KEY_SIZE], d, ty).map(Found::Val);
                }
                Ordering::Greater => break,
            }
        }
        return Some(Found::Nothing);
    }
    let nodes = entry(HDR, n.checked_mul(INTERIOR_ENTRY)?)?;
    let (nodes, _) = nodes.as_chunks::<INTERIOR_ENTRY>();
    // The last child whose first key is not after `k`.
    let after = nodes.partition_point(|e| Key::decode(e) <= k);
    let Some(e) = after.checked_sub(1).and_then(|i| nodes.get(i)) else {
        return Some(Found::Nothing);
    };
    let raw = e[KEY_SIZE..].try_into().ok()?;
    BlockPtr::decode(raw).ok()?.map(Found::Child)
}

/// Bara för fuzzning (`cargo fuzz` bygger med `--cfg fuzzing`): avkodar ett block som en nod på
/// nivå `level`, och kontrollerar att det som godtas kodar tillbaka till exakt samma byte
/// (kanonisk kodning). Panik betyder fel. Finns inte i vanliga byggen.
#[cfg(fuzzing)]
#[doc(hidden)]
pub fn fuzz_node_roundtrip(b: &[u8; BLOCK_SIZE], level: u8, subtree: bool) {
    let ty = if subtree {
        ObjectType::SubtreeNode
    } else {
        ObjectType::TreeNode
    };
    if let Some(n) = Node::decode(b, level, ty) {
        assert_eq!(&n.encode(), b, "noden inte kanonisk");
        same_as_decoded(b, ty, &n);
    } else {
        // Never asked for such a block, but it must not panic either.
        let _ = find(b, ty, Key::new(1, 1, 1));
    }
}

/// Checks that [`find`] answers as a search in the decoded node: for each key in it, and those just before and after.
#[cfg(any(test, fuzzing))]
fn same_as_decoded(b: &[u8; BLOCK_SIZE], ty: ObjectType, node: &Node) {
    let keys: Vec<Key> = match &node.entries {
        Entries::Leaf(e) => e.iter().map(|x| x.0).collect(),
        Entries::Interior(e) => e.iter().map(|x| x.0).collect(),
    };
    let near = |k: Key| {
        let (before, after) = (k.off.wrapping_sub(1), k.off.wrapping_add(1));
        [
            k,
            Key { off: before, ..k },
            Key { off: after, ..k },
            Key {
                obj: k.obj.wrapping_add(1),
                ..k
            },
            Key {
                obj: k.obj.wrapping_sub(1),
                ..k
            },
        ]
    };
    for k in keys.into_iter().flat_map(near).chain([Key::MIN, Key::MAX]) {
        let expected = match &node.entries {
            Entries::Leaf(e) => match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) => alloc::format!("{:?}", Some(("value", &e[i].1))),
                Err(_) => "nothing".into(),
            },
            Entries::Interior(e) if k < e[0].0 => "nothing".into(),
            Entries::Interior(e) => match &e[child_index(e, k)].1 {
                Child::Clean(p) => alloc::format!("{:?}", Some(("child", p))),
                Child::Dirty(_) => unreachable!("a decoded node has only written children"),
            },
        };
        let found = match find(b, ty, k) {
            Some(Found::Val(v)) => alloc::format!("{:?}", Some(("value", &v))),
            Some(Found::Child(p)) => alloc::format!("{:?}", Some(("child", &p))),
            Some(Found::Nothing) => "nothing".into(),
            None => "cannot".into(),
        };
        assert_eq!(found, expected, "{k:?}");
    }
}

/// Reglerna för en pekare till en trädnod, utöver blockpekarens allmänna regler: rätt typ, ett
/// helt block, ingen komprimering eller kryptering (finns inte än), och båda kopiorna på enhet 0
/// inom dataområdet. Kontrolleras innan något läses eller lagas (DFS-009), så att en manipulerad
/// pekare varken kan ge panik (`psize` större än ett block) eller få lagningen att skriva över
/// etiketten eller ringen.
///
/// `keys`: whether the pool has keys. Without them an encrypted pointer cannot be read. Which
/// pointers must be encrypted is decided by the parent (see [`load`]).
fn check_node_ptr(p: &BlockPtr, data: &Region, keys: bool) -> Result<(), TreeError> {
    let bad = TreeError::InvalidNodePointer {
        block: p.addr0.block,
    };
    if p.validate().is_err()
        || !matches!(p.obj_type, ObjectType::TreeNode | ObjectType::SubtreeNode)
        || p.lsize as usize != BLOCK_SIZE
        || p.psize as usize != BLOCK_SIZE
        || p.comp != CompressionAlg::None
        || (p.enc != EncryptionAlg::None && !keys)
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

/// Reglerna för en pekare till datablock: rätt typ, högst [`MAX_DATA`] byte, ingen komprimering
/// eller kryptering (finns inte än), och varje kopia på enhet 0 helt inom dataområdet.
/// Kontrolleras när lövet läses, innan något datablock läses, räknas som använt eller lagas.
fn check_data_ptr(p: &BlockPtr, data: &Region, keys: bool) -> Result<(), TreeError> {
    let bad = TreeError::InvalidDataPointer {
        block: p.addr0.block,
    };
    if p.validate().is_err()
        || p.obj_type != ObjectType::Data
        || p.lsize as usize > MAX_DATA
        || p.comp != CompressionAlg::None
        || (p.enc != EncryptionAlg::None && !keys)
    {
        return Err(bad);
    }
    let n = p.blocks();
    for a in [p.addr0, p.addr1] {
        if a.is_none() {
            continue;
        }
        // `validate` har kontrollerat att a.block + n inte slår runt.
        if a.device != 0 || !data.contains(a.block) || !data.contains(a.block + n - 1) {
            return Err(bad);
        }
    }
    Ok(())
}

/// Läser en trädnod via en pekare och verifierar checksumman. Lagar en trasig kopia om den
/// andra är hel.
fn read_verified<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
) -> Result<([u8; BLOCK_SIZE], bool), TreeError> {
    if let Some(b) = checked(p, stats)? {
        return Ok((*b, true));
    }
    let v = read_copies(dev, p, stats)?;
    let mut b = [0u8; BLOCK_SIZE];
    b.copy_from_slice(&v);
    Ok((b, false))
}

/// The bytes of the node at `p`, if they are in memory. [`load`] has accepted these very bytes, through the same
/// pointer.
fn checked<'a>(
    p: &BlockPtr,
    stats: &'a mut Reads,
) -> Result<Option<&'a [u8; BLOCK_SIZE]>, TreeError> {
    check_node_ptr(p, &stats.data, stats.crypt.is_some())?;
    // A scrub is about what the disk has.
    Ok(if stats.check_all {
        None
    } else {
        stats.nodes.get(p)
    })
}

/// Läser ett datavärde via en pekare och verifierar checksumman. Returnerar `lsize` byte.
fn read_data<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
) -> Result<Vec<u8>, TreeError> {
    check_data_ptr(p, &stats.data, stats.crypt.is_some())?;
    let mut v = read_copies(dev, p, stats)?;
    v.truncate(p.lsize as usize);
    Ok(v)
}

/// Läser kopiorna som en redan kontrollerad pekare anger (hela block, `p.blocks()` per kopia)
/// och returnerar innehållet i den första som stämmer, opened when the pool is encrypted. Lagar
/// trasiga kopior när det är tillåtet.
///
/// A copy is whole when its checksum matches and, in an encrypted pool, its tag authenticates.
/// Damage (bit rot, a torn write) fails the checksum; a copy whose checksum is right but whose
/// tag is not was sealed with another key or forged by someone who can compute checksums but
/// not tags. Either way the other copy is tried and the bad one repaired from it. Only when no
/// copy is whole does the kind matter: damage gives [`TreeError::Corrupt`] (the mount may fall
/// back to an older transaction), an authentication failure [`CryptError::Auth`], which stops
/// the mount, so a wrong key can never make the pool fall back to an old or empty transaction
/// and treat the newer blocks as free.
fn read_copies<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
) -> Result<Vec<u8>, TreeError> {
    let size = p.blocks() as usize * BLOCK_SIZE;
    let psize = p.psize as usize;
    // (stored bytes for repairs, contents)
    let mut good: Option<(Vec<u8>, Vec<u8>)> = None;
    let mut bad: Vec<BlockAddr> = Vec::new();
    let mut auth_failed = false;
    for a in [p.addr0, p.addr1] {
        if a.is_none() {
            continue;
        }
        // Vanliga läsningar slutar vid första hela kopian. En trasig reservkopia hittas därför
        // bara av skrubbning (`check_all`), som läser båda (DFS-010).
        if good.is_some() && !stats.check_all {
            break;
        }
        let mut buf = vec![0u8; size];
        let ok = a.device == 0
            && dev.read(a.block, &mut buf).is_ok()
            && p.checksum_matches(&buf[..psize]);
        if !ok {
            bad.push(a);
            continue;
        }
        // Plain blocks (an unencrypted pool, or a volume with encryption off) have nothing to open.
        let Some(c) = stats
            .crypt
            .as_mut()
            .filter(|_| p.enc != EncryptionAlg::None)
        else {
            good.get_or_insert_with(|| (buf.clone(), buf));
            continue;
        };
        let mut plain = buf.clone();
        match c.open(p, &mut plain[..psize]) {
            Ok(()) => {
                good.get_or_insert((buf, plain));
            }
            Err(CryptError::Auth) => {
                auth_failed = true;
                bad.push(a);
            }
            Err(e) => return Err(e.into()),
        }
    }
    stats.stats.bad_copies += bad.len() as u64;
    let Some((stored, contents)) = good else {
        return Err(if auth_failed {
            CryptError::Auth.into()
        } else {
            TreeError::Corrupt {
                block: p.addr0.block,
            }
        });
    };
    for a in bad {
        if stats.repair && a.device == 0 && dev.write(a.block, &stored).is_ok() {
            stats.unflushed += 1;
        }
    }
    Ok(contents)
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

/// Läser och avkodar en nod. Ett löv med en ogiltig pekare till datablock räknas som en trasig
/// nod: checksumman stämmer, men innehållet bryter mot formatet.
///
/// Encryption follows the parent: every child node and data block is encrypted exactly when the
/// node is. The one exception is a subtree root held by an encrypted leaf, which follows its
/// owner's choice (a volume with encryption off, format v0.12); the leaf is authenticated, so
/// only the writer decides it. A plain subtree can therefore never point at sealed blocks of
/// another volume, and an encrypted one never at plain blocks.
fn load<D: BlockDevice>(dev: &mut D, p: &BlockPtr, stats: &mut Reads) -> Result<Node, TreeError> {
    let corrupt = TreeError::Corrupt {
        block: p.addr0.block,
    };
    let (b, known) = read_verified(dev, p, stats)?;
    let node = Node::decode(&b, p.level, p.obj_type).ok_or(corrupt)?;
    let sealed = p.enc != EncryptionAlg::None;
    let same = |c: &BlockPtr| (c.enc != EncryptionAlg::None) == sealed;
    match &node.entries {
        Entries::Interior(e) => {
            for (_, c) in e {
                if let Child::Clean(cp) = c
                    && !same(cp)
                {
                    return Err(corrupt);
                }
            }
        }
        Entries::Leaf(e) => {
            for (_, v) in e {
                match v {
                    Val::Data(Data::Clean(d)) => {
                        check_data_ptr(d, &stats.data, stats.crypt.is_some())
                            .map_err(|_| corrupt)?;
                        if !same(d) {
                            return Err(corrupt);
                        }
                    }
                    // A plain leaf holds plain subtrees only.
                    Val::Tree(Some(Child::Clean(sp))) if !sealed && !same(sp) => {
                        return Err(corrupt);
                    }
                    _ => {}
                }
            }
        }
    }
    // Only now, and only these bytes: `checked` relies on it.
    if !known && !stats.check_all {
        stats.nodes.put(p, &b);
    }
    Ok(node)
}

/// Värdets innehåll: läser datablock vid behov.
fn materialize<D: BlockDevice>(
    dev: &mut D,
    v: &Val,
    stats: &mut Reads,
) -> Result<Vec<u8>, TreeError> {
    match v {
        Val::Inline(x) | Val::Data(Data::Dirty(x)) => Ok(x.clone()),
        Val::Data(Data::Clean(p)) => read_data(dev, p, stats),
        Val::Tree(_) => Err(TreeError::IsSubtree),
    }
}

/// Index för barnet som täcker `k`: sista nyckeln ≤ `k`, eller 0.
fn child_index<T>(v: &[(Key, T)], k: Key) -> usize {
    match v.binary_search_by_key(&k, |e| e.0) {
        Ok(i) => i,
        Err(0) => 0,
        Err(i) => i - 1,
    }
}

/// A block to free at commit, with the owner it is charged to (see [`Tree::pending_space`]).
type Freed = (Option<u64>, BlockPtr);

/// Blocks a pointer holds on disk: its size times its copies.
fn disk_blocks(p: &BlockPtr) -> u64 {
    let copies = [p.addr0, p.addr1].iter().filter(|a| !a.is_none()).count() as u64;
    p.blocks() * copies
}

/// What the next commit allocates, in the pool's own tree and every subtree (see
/// [`Tree::pending_writes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PendingWrites {
    /// Nodes: two one-block copies each.
    pub nodes: u64,
    /// Data values: one allocation of contiguous blocks each.
    pub values: u64,
    /// Blocks in all, both node copies included.
    pub blocks: u64,
    /// The largest data value, in blocks (0 when there is none).
    pub largest: u64,
}

impl PendingWrites {
    /// Adds a data value of `len` blocks.
    pub fn add_value(&mut self, len: u64) {
        self.values = self.values.saturating_add(1);
        self.blocks = self.blocks.saturating_add(len);
        self.largest = self.largest.max(len);
    }

    /// Adds `n` nodes.
    pub fn add_nodes(&mut self, n: u64) {
        self.nodes = self.nodes.saturating_add(n);
        self.blocks = self.blocks.saturating_add(n.saturating_mul(2));
    }

    /// Both together.
    pub fn plus(self, o: PendingWrites) -> PendingWrites {
        PendingWrites {
            nodes: self.nodes.saturating_add(o.nodes),
            values: self.values.saturating_add(o.values),
            blocks: self.blocks.saturating_add(o.blocks),
            largest: self.largest.max(o.largest),
        }
    }
}

/// What a commit writes for the dirty nodes and data under `node`, which is in the pool's own tree if `owners` is given: then the
/// blocks of every dirty subtree are added to its owner there (the object number of its key). Clean children write nothing.
fn pending_in(
    node: &Node,
    out: &mut PendingWrites,
    mut owners: Option<&mut BTreeMap<u64, (u64, u64)>>,
) {
    out.add_nodes(1);
    match &node.entries {
        Entries::Interior(e) => {
            for (_, c) in e {
                if let Child::Dirty(d) = c {
                    pending_in(d, out, owners.as_deref_mut());
                }
            }
        }
        Entries::Leaf(e) => {
            for (k, v) in e {
                match v {
                    Val::Data(Data::Dirty(b)) => out.add_value(b.len().div_ceil(BLOCK_SIZE) as u64),
                    Val::Tree(Some(Child::Dirty(d))) => {
                        let mut subtree = PendingWrites::default();
                        pending_in(d, &mut subtree, None);
                        if let Some(owners) = owners.as_deref_mut() {
                            owners.entry(k.obj).or_default().0 += subtree.blocks;
                        }
                        *out = out.plus(subtree);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Resultat av en inläggning: gammalt värde och eventuell ny högersyskon (minsta nyckel, nod).
type InsertResult = Result<(Option<Val>, Option<(Key, Node)>), TreeError>;

struct Ctx<'a, D> {
    dev: &'a mut D,
    to_free: &'a mut Vec<Freed>,
    stats: &'a mut Reads,
    /// Owner charged for blocks this context frees (see [`Tree::pending_space`]): the object
    /// number of the subtree's key, `None` in the pool's own tree.
    owner: Option<u64>,
    /// Blocks born at or before this txg may be shared with a clone (see [`Tree::set_keep`]):
    /// a change that replaces one does not free it. 0 in the pool's own tree.
    keep: u64,
}

impl<D: BlockDevice> Ctx<'_, D> {
    /// Gör ett barn ändringsbart. En ren nod läses, och dess block frigörs vid bekräftelsen.
    fn dirty<'c>(&mut self, c: &'c mut Child) -> Result<&'c mut Node, TreeError> {
        if let Child::Clean(p) = c {
            let p = *p;
            let node = load(self.dev, &p, self.stats)?;
            if p.birth_txg > self.keep {
                self.to_free.push((self.owner, p));
            }
            *c = Child::Dirty(Box::new(node));
        }
        match c {
            Child::Dirty(n) => Ok(n),
            Child::Clean(_) => unreachable!(),
        }
    }

    /// Lägger in i `node`. Returnerar en ny högersyskon om noden delades.
    fn insert(&mut self, node: &mut Node, k: Key, v: Val) -> InsertResult {
        let old = match &mut node.entries {
            Entries::Leaf(e) => match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) if matches!(e[i].1, Val::Tree(_)) => return Err(TreeError::IsSubtree),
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

    /// Tar bort ur `node`. Tomma barn tas bort. A subtree value is removed only when
    /// `subtree` is set, and only a subtree value then.
    fn remove(&mut self, node: &mut Node, k: Key, subtree: bool) -> Result<Option<Val>, TreeError> {
        match &mut node.entries {
            Entries::Leaf(e) => Ok(match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) if matches!(e[i].1, Val::Tree(_)) != subtree => {
                    return Err(if subtree {
                        TreeError::NoSubtree
                    } else {
                        TreeError::IsSubtree
                    });
                }
                Ok(i) => Some(e.remove(i).1),
                Err(_) => None,
            }),
            Entries::Interior(e) => {
                if k < e[0].0 {
                    return Ok(None);
                }
                let i = child_index(e, k);
                // Gå inte ner i (och skriv om) ett barn i onödan: bara om nyckeln kan finnas där.
                if !self.contains(&e[i].1, k)? {
                    return Ok(None);
                }
                let child = self.dirty(&mut e[i].1)?;
                let old = self.remove(child, k, subtree)?;
                if child.len() == 0 {
                    e.remove(i);
                }
                Ok(old)
            }
        }
    }

    /// Rewrites the tree under `c` from key `from` on (see [`Tree::reseal`]): every node is made
    /// dirty and every data value is read back into memory, so the commit writes them anew with
    /// the owner's current key generation. Subtree values are left alone. Stops once about
    /// `budget` bytes of nodes and data are held and returns the key to resume from; `None` when done.
    /// At least one value is taken per call, so repeated calls always finish.
    fn reseal(
        &mut self,
        c: &mut Child,
        from: Key,
        budget: &mut u64,
        took: &mut bool,
    ) -> Result<Option<Key>, TreeError> {
        let node = self.dirty(c)?;
        // Every dirty node is a block held until the commit, so it counts too; only values
        // count as progress (`took`), so a budget smaller than a path still finishes.
        *budget = budget.saturating_sub(BLOCK_SIZE as u64);
        match &mut node.entries {
            Entries::Interior(e) => {
                let n = e.len();
                for i in 0..n {
                    if i + 1 < n && e[i + 1].0 <= from {
                        continue;
                    }
                    // Only a later child can be reached with `took` set, and a later child's
                    // first key lies past `from`.
                    if *took && *budget == 0 {
                        return Ok(Some(e[i].0));
                    }
                    if let Some(k) = self.reseal(&mut e[i].1, from, budget, took)? {
                        return Ok(Some(k));
                    }
                }
            }
            Entries::Leaf(e) => {
                for (k, v) in e.iter_mut().filter(|(k, _)| *k >= from) {
                    if *took && *budget == 0 {
                        return Ok(Some(*k));
                    }
                    *took = true;
                    if let Val::Data(Data::Clean(p)) = v {
                        let p = *p;
                        let bytes = read_data(self.dev, &p, self.stats)?;
                        if p.birth_txg > self.keep {
                            self.to_free.push((self.owner, p));
                        }
                        *budget = budget.saturating_sub(p.lsize as u64);
                        *v = Val::Data(Data::Dirty(bytes));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Makes the path from `c` to the leaf for `k` writable (see [`Tree::touch`]).
    fn touch(&mut self, c: &mut Child, k: Key) -> Result<(), TreeError> {
        let node = self.dirty(c)?;
        if let Entries::Interior(e) = &mut node.entries {
            let i = child_index(e, k);
            self.touch(&mut e[i].1, k)?;
        }
        Ok(())
    }

    fn contains(&mut self, c: &Child, k: Key) -> Result<bool, TreeError> {
        Ok(get_in(self.dev, c, k, self.stats, |_, _, _| Ok(()))?.is_some())
    }

    fn is_subtree(&mut self, c: &Child, k: Key) -> Result<bool, TreeError> {
        let r = get_in(self.dev, c, k, self.stats, |_, _, v| {
            Ok(matches!(v, Val::Tree(_)))
        })?;
        Ok(r == Some(true))
    }

    /// Every block of the subtree at `k` born after `after` (see [`collect_blocks`]). Error
    /// `NoSubtree` if `k` holds none.
    fn subtree_blocks(
        &mut self,
        top: &Child,
        k: Key,
        after: u64,
    ) -> Result<Vec<BlockPtr>, TreeError> {
        let mut out = Vec::new();
        get_in(
            &mut *self.dev,
            top,
            k,
            &mut *self.stats,
            |dev, stats, v| match v {
                Val::Tree(Some(t)) => collect_blocks(dev, stats, t, after, &mut out),
                Val::Tree(None) => Ok(()),
                _ => Err(TreeError::NoSubtree),
            },
        )?
        .ok_or(TreeError::NoSubtree)?;
        Ok(out)
    }

    /// Takes the subtree at `k` out of the pool's tree without freeing any of its blocks.
    fn detach(&mut self, root: &mut Option<Child>, k: Key) -> Result<(), TreeError> {
        match self.remove_root(root, k, true)? {
            Some(Val::Tree(_)) => Ok(()),
            _ => Err(TreeError::NoSubtree),
        }
    }

    /// The root slot of the subtree at `k`, making the path to it writable. The caller has
    /// checked with [`is_subtree`](Self::is_subtree) that it exists, so no node is rewritten in
    /// vain.
    fn subtree_slot<'c>(
        &mut self,
        c: &'c mut Child,
        k: Key,
    ) -> Result<&'c mut Option<Child>, TreeError> {
        let node = self.dirty(c)?;
        match &mut node.entries {
            Entries::Leaf(e) => match e.binary_search_by_key(&k, |x| x.0) {
                Ok(i) => match &mut e[i].1 {
                    Val::Tree(t) => Ok(t),
                    _ => Err(TreeError::NoSubtree),
                },
                Err(_) => Err(TreeError::NoSubtree),
            },
            Entries::Interior(e) => {
                if k < e[0].0 {
                    return Err(TreeError::NoSubtree);
                }
                let i = child_index(e, k);
                self.subtree_slot(&mut e[i].1, k)
            }
        }
    }

    /// Inserts at the root level: creates the root leaf, and a new root when the old one
    /// splits. Returns the replaced value.
    fn put_root(
        &mut self,
        slot: &mut Option<Child>,
        k: Key,
        v: Val,
    ) -> Result<Option<Val>, TreeError> {
        let mut root = slot.take().unwrap_or_else(|| {
            Child::Dirty(Box::new(Node {
                level: 0,
                entries: Entries::Leaf(Vec::new()),
            }))
        });
        let r = (|| {
            let node = self.dirty(&mut root)?;
            let (old, split) = self.insert(node, k, v)?;
            if let Some((sk, right)) = split {
                let left_key = node.min_key().unwrap_or(Key::MIN).min(k);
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
        })();
        // An empty leaf created above for a failed insert is not kept.
        if !matches!(&root, Child::Dirty(n) if n.len() == 0) {
            *slot = Some(root);
        }
        r
    }

    /// Removes at the root level and shrinks the root: an empty root means no tree, an interior
    /// root with one child is replaced by the child.
    fn remove_root(
        &mut self,
        slot: &mut Option<Child>,
        k: Key,
        subtree: bool,
    ) -> Result<Option<Val>, TreeError> {
        let Some(mut root) = slot.take() else {
            return Ok(None);
        };
        let r = (|| {
            if !self.contains(&root, k)? {
                return Ok(None);
            }
            let node = self.dirty(&mut root)?;
            self.remove(node, k, subtree)
        })();
        loop {
            match &mut root {
                Child::Dirty(n) if n.len() == 0 => return r,
                Child::Dirty(n) if n.len() == 1 && n.level > 0 => {
                    let Entries::Interior(e) = &mut n.entries else {
                        unreachable!()
                    };
                    root = e.pop().expect("ett barn").1;
                }
                _ => break,
            }
        }
        *slot = Some(root);
        r
    }
}

/// Collects every block of a subtree (nodes and data) so that it can be freed. Clean nodes are
/// read; dirty ones are in memory, and the blocks they replaced are already queued.
///
/// Blocks born at or before `after` are left out, and so is everything under such a node: a
/// node is written after its children, so nothing under it is newer (copy-on-write).
fn collect_blocks<D: BlockDevice>(
    dev: &mut D,
    stats: &mut Reads,
    c: &Child,
    after: u64,
    out: &mut Vec<BlockPtr>,
) -> Result<(), TreeError> {
    let loaded;
    let node: &Node = match c {
        Child::Dirty(n) => n,
        Child::Clean(p) if p.birth_txg <= after => return Ok(()),
        Child::Clean(p) => {
            loaded = load(dev, p, stats)?;
            out.push(*p);
            &loaded
        }
    };
    match &node.entries {
        Entries::Interior(e) => {
            for (_, child) in e {
                collect_blocks(dev, stats, child, after, out)?;
            }
        }
        Entries::Leaf(e) => {
            for (_, v) in e {
                match v {
                    Val::Data(Data::Clean(p)) if p.birth_txg > after => out.push(*p),
                    Val::Tree(Some(t)) => collect_blocks(dev, stats, t, after, out)?,
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// Frigör (vid bekräftelsen) datablocken för ett värde som ersatts eller tagits bort, unless
/// they are born at or before `keep` (shared with a clone).
fn retire(
    to_free: &mut Vec<Freed>,
    keep: u64,
    owner: Option<u64>,
    old: Option<Val>,
) -> Option<Prev> {
    let old = old?;
    if let Some(p) = old.freed()
        && p.birth_txg > keep
    {
        to_free.push((owner, p));
    }
    Some(old.prev())
}

/// Applies `f` to the value for `k` as it lies in the tree (data blocks are not read unless
/// `f` reads them). `None` if the key is missing.
fn get_in<D: BlockDevice, T>(
    dev: &mut D,
    c: &Child,
    k: Key,
    stats: &mut Reads,
    f: impl FnOnce(&mut D, &mut Reads, &Val) -> Result<T, TreeError>,
) -> Result<Option<T>, TreeError> {
    let loaded;
    let node: &Node = match c {
        Child::Dirty(n) => n,
        Child::Clean(p) => {
            match checked(p, stats)?.and_then(|b| find(b, p.obj_type, k)) {
                Some(Found::Val(v)) => return f(dev, stats, &v).map(Some),
                Some(Found::Child(p)) => return get_in(dev, &Child::Clean(p), k, stats, f),
                Some(Found::Nothing) => return Ok(None),
                None => {}
            }
            loaded = load(dev, p, stats)?;
            &loaded
        }
    };
    match &node.entries {
        Entries::Leaf(e) => match e.binary_search_by_key(&k, |x| x.0) {
            Ok(i) => f(dev, stats, &e[i].1).map(Some),
            Err(_) => Ok(None),
        },
        Entries::Interior(e) => {
            if k < e[0].0 {
                return Ok(None);
            }
            get_in(dev, &e[child_index(e, k)].1, k, stats, f)
        }
    }
}

/// Anropas för varje post i ett intervall; `Ok(false)` avbryter.
type Visitor<'a, D> = dyn FnMut(&mut D, &mut Reads, Key, &Val) -> Result<bool, TreeError> + 'a;

/// Besöker posterna med nyckel i `[lo, hi]` i ordning tills `visit` returnerar `false`.
/// Barn utanför intervallet läses inte. Returnerar `false` när inget mer ska besökas (gränsen
/// nådd eller besöket avbrutet).
fn range_in<D: BlockDevice>(
    dev: &mut D,
    c: &Child,
    lo: Key,
    hi: Key,
    stats: &mut Reads,
    visit: &mut Visitor<'_, D>,
) -> Result<bool, TreeError> {
    let loaded;
    let node: &Node = match c {
        Child::Dirty(n) => n,
        Child::Clean(p) => {
            loaded = load(dev, p, stats)?;
            &loaded
        }
    };
    match &node.entries {
        Entries::Leaf(e) => {
            let start = e.partition_point(|x| x.0 < lo);
            for (k, v) in &e[start..] {
                if *k > hi || !visit(dev, stats, *k, v)? {
                    return Ok(false);
                }
            }
        }
        Entries::Interior(e) => {
            // Barn i täcker nycklarna från e[i].0 till (men inte med) e[i + 1].0.
            let first = if lo < e[0].0 { 0 } else { child_index(e, lo) };
            for (_, child) in e[first..].iter().take_while(|x| x.0 <= hi) {
                if !range_in(dev, child, lo, hi, stats, visit)? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

/// Delar en nod som inte ryms i ett block. Returnerar högerhalvan och dess minsta nyckel.
fn split_if_needed(node: &mut Node) -> Option<(Key, Node)> {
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
            let total: usize = e.iter().map(|x| LEAF_ENTRY_HDR + x.1.disk_len()).sum();
            let mut acc = 0;
            let mut at = e.len() - 1;
            for (i, x) in e.iter().enumerate() {
                acc += LEAF_ENTRY_HDR + x.1.disk_len();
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
    to_free: Vec<Freed>,
    stats: Reads,
    /// Per subtree: blocks born at or before this txg may be shared with a clone and are not
    /// freed when a change replaces them (see [`set_keep`](Self::set_keep)).
    keep: BTreeMap<Key, u64>,
    /// Clones to make at the next commit: (source, destination).
    clones: Vec<(Key, Key)>,
    /// See [`changes`](Self::changes).
    changes: u64,
    /// The unlocked key area of a pool opened with a secret ([`Tree::open_sealed`]).
    keystore: Option<Keystore>,
    pending_volume_keys: bool,
    /// Volume key generations staged since the last commit and not yet handed to a key-area
    /// write: [`discard`](Self::discard) drops them.
    staged_gens: Vec<u32>,
    /// A commit tried to write the key area and failed afterwards: the staged keys may be on
    /// disk, so they stay and the area is written again with the next commit.
    key_area_retry: bool,
    /// A commit is on its way to the disk ([`start_commit`](Self::start_commit)): how many repaired copies it makes
    /// durable.
    started: Option<u64>,
}

impl<D: BlockDevice> Tree<D> {
    /// Skapar en pool med ett tomt träd. `trim` slår på TRIM av frigjorda block.
    pub fn create(
        dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
    ) -> Result<Self, TreeError> {
        Self::create_inner(dev, pool_uuid, device_uuid, trim, None)
    }

    /// Creates an encrypted pool (format v0.10): every block is sealed with AES-256-GCM-SIV
    /// (see [`crate::crypto`]), the pool's own tree with the pool key of `keys`, a subtree with
    /// the key assigned to its owner. `entropy` supplies a fresh salt for every commit; when it
    /// fails, the commit fails before anything is written.
    ///
    /// Every transaction of the pool, from the first, carries
    /// [`crate::format::INCOMPAT_ENCRYPTION`].
    pub fn create_encrypted(
        dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
        keys: KeyRing,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<Self, TreeError> {
        let crypt = Crypt::new(keys, entropy, pool_uuid);
        Self::create_inner(dev, pool_uuid, device_uuid, trim, Some(crypt))
    }

    /// Creates an encrypted pool whose keys live in key slots (format v0.13): writes `keystore`
    /// (made with [`Keystore::create`]) to the key area first, then the pool, sealed with the
    /// keystore's pool key. Reopen with [`open_sealed`](Self::open_sealed).
    pub fn create_sealed(
        mut dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
        mut keystore: Keystore,
        mut entropy: Box<dyn Entropy + Send>,
    ) -> Result<Self, TreeError> {
        let g = crate::format::Geometry::new(dev.block_count())
            .map_err(|e| TreeError::Pool(PoolError::Format(e)))?;
        keys::write_area(&mut dev, &g, &mut keystore, &mut *entropy)?;
        let ring = keystore.key_ring()?;
        let mut t = Self::create_encrypted(dev, pool_uuid, device_uuid, trim, ring, entropy)?;
        t.keystore = Some(keystore);
        Ok(t)
    }

    fn create_inner(
        dev: D,
        pool_uuid: Uuid,
        device_uuid: Uuid,
        trim: bool,
        crypt: Option<Crypt>,
    ) -> Result<Self, TreeError> {
        let features = Features {
            incompat: if crypt.is_some() {
                INCOMPAT_ENCRYPTION
            } else {
                0
            },
            ..Features::default()
        };
        let pool = Pool::create_with(dev, pool_uuid, device_uuid, features)?;
        let pool_data = pool.label().geometry.data;
        let space = Allocator::new(pool.label().geometry.data, pool.txg(), trim);
        Ok(Self {
            pool,
            space,
            root: None,
            to_free: Vec::new(),
            keep: BTreeMap::new(),
            clones: Vec::new(),
            changes: 0,
            keystore: None,
            pending_volume_keys: false,
            staged_gens: Vec::new(),
            key_area_retry: false,
            started: None,
            stats: Reads {
                stats: TreeStats::default(),
                repair: true,
                check_all: false,
                unflushed: 0,
                data: pool_data,
                crypt,
                nodes: NodeCache::default(),
            },
        })
    }

    /// Monterar poolen och trädet. Verifierar hela trädet för det senaste överblocket (varje nod
    /// läses och kontrolleras, trasiga kopior lagas). Är det trasigt används det senaste äldre
    /// överblocket vars träd är helt. Allokatorn byggs från allt som går att nå från ringen.
    ///
    /// An encrypted pool gives [`TreeError::Locked`]: use [`open_encrypted`](Self::open_encrypted).
    pub fn open(dev: D, trim: bool) -> Result<(Self, TreeOpenReport), TreeError> {
        Self::open_inner(dev, trim, None)
    }

    /// Mounts a pool made with [`create_sealed`](Self::create_sealed): reads the key area,
    /// opens a slot with `secret`, and mounts like [`open_encrypted`](Self::open_encrypted) with
    /// the key table's keys. A wrong secret gives [`KeysError::WrongSecret`] before any tree
    /// block is read.
    pub fn open_sealed(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), TreeError> {
        Self::open_sealed_with_limits(dev, trim, secret, UnlockLimits::default(), entropy)
    }

    /// Like [`open_sealed`](Self::open_sealed), with a caller-supplied password unlock budget.
    pub fn open_sealed_with_limits(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        limits: UnlockLimits,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), TreeError> {
        Self::open_inner(
            dev,
            trim,
            Some((KeySource::Secret(secret, limits), entropy)),
        )
    }

    /// Mounts an encrypted pool, like [`open`](Self::open). `keys` must hold every key
    /// generation the pool's blocks use. Only encrypted transactions are considered: a newer
    /// unencrypted one (which only a forger could have written) counts as damaged, and a pool
    /// with no encrypted transaction at all gives [`TreeError::NotEncrypted`]. A block that fails
    /// authentication stops the mount with [`CryptError::Auth`] (a wrong key, or a forgery)
    /// instead of rewinding to an older transaction.
    pub fn open_encrypted(
        dev: D,
        trim: bool,
        keys: KeyRing,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), TreeError> {
        // The pool UUID is needed for the subkeys; read it from the label after Pool::open.
        Self::open_inner(dev, trim, Some((KeySource::Ring(keys), entropy)))
    }

    /// Like [`open_sealed_with_limits`](Self::open_sealed_with_limits), but a wrong secret
    /// (or any other key area error) gives the device back, so the caller can try again on
    /// the same device: a disk behind a driver that serves one client cannot simply be opened
    /// a second time. Errors after the key area unlocked (damage, I/O) consume the device.
    #[allow(clippy::type_complexity)]
    pub fn try_unlock(
        dev: D,
        trim: bool,
        secret: Secret<'_>,
        limits: UnlockLimits,
        entropy: Box<dyn Entropy + Send>,
    ) -> Result<(Self, TreeOpenReport), (TreeError, Option<D>)> {
        let (mut pool, pool_report) = Pool::open(dev).map_err(|e| (e.into(), None))?;
        let g = pool.label().geometry;
        let pool_uuid = pool.label().pool_uuid;
        let unlocked = keys::read_area(pool.device_unchecked(), &g, &pool_uuid)
            .and_then(|area| area.unlock_with_limits(secret, limits));
        match unlocked {
            Ok(ks) => Self::open_pool(
                pool,
                pool_report,
                trim,
                Some((KeySource::Unlocked(Box::new(ks)), entropy)),
            )
            .map_err(|e| (e, None)),
            Err(e) => Err((e.into(), Some(pool.into_device()))),
        }
    }

    fn open_inner(
        dev: D,
        trim: bool,
        keys: Option<(KeySource<'_>, Box<dyn Entropy + Send>)>,
    ) -> Result<(Self, TreeOpenReport), TreeError> {
        let (pool, pool_report) = Pool::open(dev)?;
        Self::open_pool(pool, pool_report, trim, keys)
    }

    fn open_pool(
        mut pool: Pool<D>,
        pool_report: crate::pool::OpenReport,
        trim: bool,
        keys: Option<(KeySource<'_>, Box<dyn Entropy + Send>)>,
    ) -> Result<(Self, TreeOpenReport), TreeError> {
        let g = pool.label().geometry;
        let pool_uuid = pool.label().pool_uuid;
        // A pool with key slots is encrypted whatever its superblocks say: they carry no MAC yet
        // (TFS.md, "Encryption"), so a cleared feature bit must not make it look unencrypted.
        if keys.is_none() && keys::area_present(pool.device_unchecked(), &g)? {
            return Err(TreeError::Locked);
        }
        let mut keystore = None;
        let keys = match keys {
            None => None,
            Some((KeySource::Ring(r), e)) => Some((r, e)),
            Some((KeySource::Secret(secret, limits), e)) => {
                let ks = keys::read_area(pool.device_unchecked(), &g, &pool_uuid)?
                    .unlock_with_limits(secret, limits)?;
                let ring = ks.key_ring()?;
                keystore = Some(ks);
                Some((ring, e))
            }
            Some((KeySource::Unlocked(ks), e)) => {
                let ring = ks.key_ring()?;
                keystore = Some(*ks);
                Some((ring, e))
            }
        };
        let encrypted =
            |u: &crate::format::Uberblock| u.features.incompat & INCOMPAT_ENCRYPTION != 0;
        let want = keys.is_some();
        match pool.ring().first() {
            Some(u) if encrypted(u) && !want => return Err(TreeError::Locked),
            _ => {}
        }
        if want && !pool.ring().iter().any(encrypted) {
            return Err(TreeError::NotEncrypted);
        }
        let crypt = keys.map(|(k, e)| Crypt::new(k, e, pool_uuid));
        // Lagning vid läsning bara om det nyaste överblocket får skrivas, och för varje träd
        // bara om dess eget överblock också får det (samma regel som Pool::rewind, DFS-004).
        let newest_rw = pool.check_writable().is_ok();
        let mut stats = Reads {
            stats: TreeStats::default(),
            repair: false,
            check_all: false,
            unflushed: 0,
            data: pool.label().geometry.data,
            crypt,
            nodes: NodeCache::default(),
        };
        let ring: Vec<_> = pool.ring().to_vec();
        let mut reach = Reached::new(g.data);
        let mut verified = Visits::default();
        let mut chosen: Option<crate::format::Uberblock> = None;
        let mut rewound = 0;
        for ub in &ring {
            stats.repair =
                newest_rw && ub.features.mount_mode() == Ok(crate::format::MountMode::ReadWrite);
            let complete = match &ub.root {
                // A transaction whose encryption differs from what the caller expects is never
                // used: without keys it cannot be read, and an unencrypted transaction in an
                // encrypted pool can only be a forgery or a downgrade.
                _ if encrypted(ub) != want => false,
                None => true,
                // The pool's own root is encrypted exactly when the pool is.
                Some(r) if (r.enc != EncryptionAlg::None) != want => false,
                // The pool's root is a `TreeNode`; a subtree node there would let a leaf of the
                // root hold subtrees without the type saying so.
                Some(r) if r.obj_type != ObjectType::TreeNode => false,
                Some(r) => walk(
                    pool.device_unchecked(),
                    r,
                    chosen.map(|_| ub.txg),
                    &mut reach,
                    &mut verified,
                    &mut stats,
                )?,
            };
            reach.end_tree();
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
        drop(verified);
        let space = reach.allocator(chosen.txg, trim);
        let root = chosen.root.map(Child::Clean);
        stats.repair = pool.check_writable().is_ok();
        let tree = Self {
            pool,
            space,
            root,
            to_free: Vec::new(),
            stats,
            keep: BTreeMap::new(),
            clones: Vec::new(),
            changes: 0,
            keystore,
            pending_volume_keys: false,
            staged_gens: Vec::new(),
            key_area_retry: false,
            started: None,
        };
        Ok((
            tree,
            TreeOpenReport {
                pool: pool_report,
                rewound,
            },
        ))
    }

    /// Keeps up to `limit` tree nodes in memory, 4 KiB each, so that they are read from the disk
    /// only once. In an encrypted pool they are in plain text; they are overwritten when
    /// they are thrown out, when the keys are replaced and with the tree. The memory for all of them is
    /// taken now; without it none are kept. 0, as from the start, keeps none.
    /// [`scrub`](Self::scrub) always reads the disk.
    pub fn cache_nodes(&mut self, limit: usize) {
        self.stats.nodes = NodeCache::new(limit);
    }

    /// The key ring of an encrypted pool (`None` when unencrypted), to add keys and assign
    /// owners. Keys cannot be removed or replaced through it.
    pub fn keys_mut(&mut self) -> Option<&mut KeyRing> {
        self.stats.crypt.as_mut().map(|c| c.ring_mut())
    }

    /// The unlocked key area of a pool opened with [`open_sealed`](Self::open_sealed) or made
    /// with [`create_sealed`](Self::create_sealed): to list slots.
    pub fn keystore(&self) -> Option<&Keystore> {
        self.keystore.as_ref()
    }

    /// Adds a key slot (see [`Keystore::add_slot`]) and writes the key area. Returns the slot.
    pub fn add_slot(
        &mut self,
        secret: Secret<'_>,
        params: Option<Argon2Params>,
    ) -> Result<usize, TreeError> {
        self.change_keys(|ks, e| ks.add_slot(secret, params, e))
    }

    /// Puts a new secret in key slot `index` (a password change, see
    /// [`Keystore::replace_slot`]) and writes the key area. Old copies of the area still open
    /// with the old secret.
    pub fn replace_slot(
        &mut self,
        index: usize,
        secret: Secret<'_>,
        params: Option<Argon2Params>,
    ) -> Result<(), TreeError> {
        self.change_keys(|ks, e| ks.replace_slot(index, secret, params, e))
    }

    /// A new master key and new key generations for the pool and every owner (see
    /// [`Keystore::rotate_master`]); `recovery` becomes the only slot. Blocks written from now on
    /// use the new generations. Blocks written before keep theirs until rewritten, so an old copy
    /// of the key area with an old secret still opens them.
    pub fn rotate_master(
        &mut self,
        recovery: &[u8; crate::crypto::KEY_LEN],
    ) -> Result<(), TreeError> {
        self.change_keys(|ks, e| ks.rotate_master(recovery, e))?;
        self.rebuild_ring()
    }

    /// Empties key slot `index` (see [`Keystore::remove_slot`]) and writes the key area. Old
    /// copies of the area (disk images, flash cells not yet erased) still open with it.
    pub fn remove_slot(&mut self, index: usize) -> Result<(), TreeError> {
        self.change_keys(|ks, _| ks.remove_slot(index))
    }

    /// Gives subtrees owned by `owner` a new random key: writes the key area with the new
    /// generation, then makes it the owner's key for new blocks. Returns the generation.
    pub fn new_key_gen(&mut self, owner: u64) -> Result<u32, TreeError> {
        let key_gen = self.change_keys(|ks, e| ks.new_key(Some(owner), e))?;
        self.assign_new_key(owner, key_gen)?;
        Ok(key_gen)
    }

    /// Keep a new volume's generation in memory until its transaction commits.
    pub(crate) fn stage_volume_key(&mut self, owner: u64) -> Result<(), TreeError> {
        self.pool.check_writable()?;
        let (Some(ks), Some(crypt)) = (self.keystore.as_mut(), self.stats.crypt.as_mut()) else {
            return Err(TreeError::Locked);
        };
        let key_gen = ks.new_key(Some(owner), crypt.entropy_mut())?;
        if let Err(err) = self.assign_new_key(owner, key_gen) {
            self.keystore
                .as_mut()
                .expect("staged volume key")
                .discard_unpublished_key(key_gen);
            return Err(err);
        }
        self.pending_volume_keys = true;
        self.staged_gens.push(key_gen);
        Ok(())
    }

    fn assign_new_key(&mut self, owner: u64, key_gen: u32) -> Result<(), TreeError> {
        let key = self
            .keystore
            .as_ref()
            .ok_or(TreeError::Locked)?
            .key(key_gen)
            .ok_or(KeysError::Corrupt { field: "table" })?;
        let ring = self.keys_mut().ok_or(TreeError::Locked)?;
        ring.insert(key_gen, key)?;
        ring.assign(owner, key_gen)?;
        Ok(())
    }

    /// Runs `f` on the key store and writes the key area. Nothing is written when `f` fails; if
    /// the write fails, the change stays in memory and is written with the next one (a new
    /// generation is never used before a write succeeded, since the caller gets the error).
    fn change_keys<T>(
        &mut self,
        f: impl FnOnce(&mut Keystore, &mut dyn Entropy) -> Result<T, KeysError>,
    ) -> Result<T, TreeError> {
        self.finish_commit()?;
        self.pool.check_writable()?;
        if self.pending_volume_keys {
            return Err(TreeError::Uncommitted);
        }
        let (Some(ks), Some(crypt)) = (self.keystore.as_mut(), self.stats.crypt.as_mut()) else {
            return Err(TreeError::Locked);
        };
        let v = f(ks, crypt.entropy_mut())?;
        self.write_key_area()?;
        Ok(v)
    }

    fn write_key_area(&mut self) -> Result<(), TreeError> {
        let g = self.pool.label().geometry;
        let (Some(ks), Some(crypt)) = (self.keystore.as_mut(), self.stats.crypt.as_mut()) else {
            return Err(TreeError::Locked);
        };
        keys::write_area(self.pool.device_mut()?, &g, ks, crypt.entropy_mut())?;
        Ok(())
    }

    /// Re-encryption, one step (TFS.md "Password change and a new master key"): rewrites the
    /// pool's own tree (`sub = None`, subtrees left alone) or the subtree at `sub`, from key
    /// `from` on, so the next commit seals every node and data block with the current key
    /// generation. Stops after about `budget` bytes of nodes and data (at least one value) and
    /// returns the key to resume from, `None` when the tree is done. Commit between steps to
    /// bound memory and to free old blocks. Snapshots are not rewritten: rewriting them would break the blocks
    /// they share, so their old generations stay until they are removed.
    pub fn reseal(
        &mut self,
        sub: Option<Key>,
        from: Key,
        budget: u64,
    ) -> Result<Option<Key>, TreeError> {
        if !self.is_encrypted() {
            return Err(TreeError::NotEncrypted);
        }
        let mut budget = budget;
        let mut took = false;
        let r = self.with_root(sub, |ctx, root| match root {
            Some(c) => ctx.reseal(c, from, &mut budget, &mut took),
            None => Ok(None),
        })?;
        Ok(r)
    }

    /// Key generations that no block of the pool uses any more are removed from the key table
    /// and the key area is written. The pool's newest generation always stays, and so does the
    /// newest one of every owner of a subtree. What goes is what re-encryption replaced, the keys
    /// of removed volumes, and a key that an interruption left between the key area and the
    /// superblock (TFS-024). An owner that got a key ([`new_key_gen`](Self::new_key_gen)) but has
    /// no subtree in a committed transaction loses it.
    ///
    /// In doubt nothing is removed: a tree that cannot be read is an error, and while a copy of a
    /// superblock is damaged or unreadable the answer is 0. A commit into its slot settles that.
    /// Walks every tree of every transaction in the superblock ring, snapshots included, so a
    /// generation stays until the ring has moved past the last transaction that used it (32
    /// commits); needs a committed tree. Returns how many were removed. Once removed, an old copy of the key area is the only place such a key remains.
    pub fn retire_key_gens(&mut self) -> Result<usize, TreeError> {
        self.finish_commit()?;
        if matches!(self.root, Some(Child::Dirty(_))) {
            return Err(TreeError::Uncommitted);
        }
        // Every transaction in the superblock ring counts, not only the newest: mounting reads
        // them all, and an older one may be needed after an interruption.
        if self.pool.has_doubtful_slots() {
            return Ok(0);
        }
        let roots: Vec<BlockPtr> = self.pool.on_disk().iter().filter_map(|u| u.root).collect();
        let (mut seen, mut used, mut live) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        for r in &roots {
            used_gens(
                self.pool.device_unchecked(),
                &mut self.stats,
                r,
                &mut seen,
                &mut used,
                &mut live,
            )?;
        }
        let removed = self.change_keys(|ks, _| Ok(ks.retire(&used, &live)))?;
        self.rebuild_ring()?;
        Ok(removed)
    }

    /// Replaces the key ring with the key table's, keeping owners marked plain.
    fn rebuild_ring(&mut self) -> Result<(), TreeError> {
        let ks = self.keystore.as_ref().ok_or(TreeError::Locked)?;
        let mut ring = ks.key_ring()?;
        let crypt = self.stats.crypt.as_mut().ok_or(TreeError::Locked)?;
        // Owners written unencrypted stay so: the key table only knows encrypted owners.
        let plain: Vec<u64> = crypt.ring().plain_owners().collect();
        for o in plain {
            ring.assign_plain(o);
        }
        crypt.replace_ring(ring);
        // Nothing stays readable after its key is gone.
        self.stats.nodes.clear();
        Ok(())
    }

    /// Whether the pool is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.stats.crypt.is_some()
    }

    /// Värdet för `k`. Ett värde i datablock läses och verifieras.
    pub fn get(&mut self, k: impl Into<Key>) -> Result<Option<Vec<u8>>, TreeError> {
        self.get_at(None, k.into())
    }

    /// Lägger in eller ersätter ett värde som ligger direkt i lövet (högst [`MAX_VALUE`] byte).
    /// Returnerar det gamla värdet. Beständigt först efter [`commit`](Self::commit).
    pub fn insert(&mut self, k: impl Into<Key>, v: &[u8]) -> Result<Option<Prev>, TreeError> {
        self.insert_at(None, k.into(), v)
    }

    /// Lägger in eller ersätter ett värde som lagras i egna datablock (1 till [`MAX_DATA`]
    /// byte, en kopia). Värdet hålls i minnet och skrivs vid [`commit`](Self::commit), en gång
    /// hur många gånger det än ändras i transaktionen. Ersatta datablock frigörs vid
    /// bekräftelsen.
    pub fn insert_data(&mut self, k: impl Into<Key>, v: &[u8]) -> Result<Option<Prev>, TreeError> {
        self.insert_data_at(None, k.into(), v)
    }

    /// Tar bort `k`. Returnerar det gamla värdet.
    pub fn remove(&mut self, k: impl Into<Key>) -> Result<Option<Prev>, TreeError> {
        self.remove_at(None, k.into())
    }

    /// Posterna med nyckel i `[lo, hi]`, i ordning, högst `limit` stycken. Värden i datablock
    /// läses och verifieras. Delträd utanför intervallet läses inte.
    pub fn range(
        &mut self,
        lo: Key,
        hi: Key,
        limit: usize,
    ) -> Result<Vec<(Key, Vec<u8>)>, TreeError> {
        self.range_at(None, lo, hi, limit)
    }

    /// Nycklarna i `[lo, hi]`, i ordning, högst `limit` stycken. Datablock läses inte (för att
    /// t.ex. ta bort en fils innehåll utan att läsa det).
    pub fn range_keys(&mut self, lo: Key, hi: Key, limit: usize) -> Result<Vec<Key>, TreeError> {
        self.range_keys_at(None, lo, hi, limit)
    }

    /// Makes the path to the leaf where `k` lives (or would be inserted) writable, without
    /// changing any key or value, so that a following insert or remove of `k` reads nothing
    /// and cannot fail on a read. A change to several keys can then be made all or nothing:
    /// touch every key first, then change them. A failed touch changes nothing a commit
    /// would show; the touched nodes are rewritten unchanged.
    pub fn touch(&mut self, k: impl Into<Key>) -> Result<(), TreeError> {
        self.touch_at(None, k.into())
    }

    /// Creates an empty subtree at `k` in the pool's tree. Its root pointer is the value at `k`;
    /// it is written at commit like any node. Error `KeyExists` if `k` is in use.
    pub fn create_subtree(&mut self, k: impl Into<Key>) -> Result<(), TreeError> {
        let k = k.into();
        // In an encrypted pool the owner needs a key before its subtree can hold anything;
        // checked here so a commit never finds out half-way.
        write_gen(&self.stats, Some(k.obj))?;
        self.create_subtree_pending_key(k)
    }

    /// Build a volume subtree before assigning its key. The caller must stage
    /// the key before commit, or abort the transaction if volume creation fails.
    pub(crate) fn create_subtree_pending_key(&mut self, k: Key) -> Result<(), TreeError> {
        self.with_root(None, |ctx, root| {
            if let Some(c) = root.as_ref()
                && ctx.contains(c, k)?
            {
                return Err(TreeError::KeyExists);
            }
            ctx.put_root(root, k, Val::Tree(None)).map(|_| ())
        })?;
        self.changes += 1;
        Ok(())
    }

    /// Whether `k` holds a subtree.
    pub fn has_subtree(&mut self, k: impl Into<Key>) -> Result<bool, TreeError> {
        let k = k.into();
        let dev = self.pool.device_unchecked();
        match &self.root {
            None => Ok(false),
            Some(c) => Ok(get_in(dev, c, k, &mut self.stats, |_, _, v| {
                Ok(matches!(v, Val::Tree(_)))
            })? == Some(true)),
        }
    }

    /// Removes the subtree at `k` and frees its blocks at commit, except those it may share
    /// with a clone (born at or before its [`keep`](Self::set_keep) txg). Reads every node of
    /// the subtree it frees to find them (cost: one read per node, data blocks are not read).
    /// Nothing changes if a read fails.
    pub fn remove_subtree(&mut self, k: impl Into<Key>) -> Result<(), TreeError> {
        let k = k.into();
        let keep = self.keep.get(&k).copied().unwrap_or(0);
        self.with_root(None, |ctx, root| {
            let top = root.as_mut().ok_or(TreeError::NoSubtree)?;
            // Collect first: a read error then leaves everything as it was.
            let blocks = ctx.subtree_blocks(top, k, keep)?;
            ctx.detach(root, k)?;
            ctx.to_free
                .extend(blocks.into_iter().map(|p| (Some(k.obj), p)));
            Ok(())
        })?;
        self.keep.remove(&k);
        self.changes += 1;
        Ok(())
    }

    /// Removes the subtrees at `keys`, which may share blocks with each other (clones), and
    /// frees every block any of them holds, once. Nothing changes if a read fails or a key
    /// holds no subtree.
    pub fn remove_subtrees(&mut self, keys: &[Key]) -> Result<(), TreeError> {
        self.with_root(None, |ctx, root| {
            let top = root.as_mut().ok_or(TreeError::NoSubtree)?;
            let mut blocks = Vec::new();
            for &k in keys {
                let b = ctx.subtree_blocks(top, k, 0)?;
                blocks.extend(b.into_iter().map(|p| (Some(k.obj), p)));
            }
            let mut seen = BTreeSet::new();
            blocks.retain(|(_, p)| seen.insert(p.addr0.block));
            for &k in keys {
                ctx.detach(root, k)?;
            }
            ctx.to_free.extend(blocks);
            Ok(())
        })?;
        for k in keys {
            self.keep.remove(k);
        }
        self.changes += 1;
        Ok(())
    }

    /// Sets the txg at or before which blocks of the subtree at `k` may be shared with a clone
    /// (0: none are). A change in the subtree then frees a block it replaces only if the block
    /// is newer. [`clone_subtree`](Self::clone_subtree) sets it for both trees; the owner of
    /// the clones sets it again after a mount and when a clone is removed.
    pub fn set_keep(&mut self, k: impl Into<Key>, txg: u64) {
        let k = k.into();
        if txg == 0 {
            self.keep.remove(&k);
        } else {
            self.keep.insert(k, txg);
        }
    }

    /// The keep txg of the subtree at `k` (see [`set_keep`](Self::set_keep)).
    pub fn keep(&self, k: impl Into<Key>) -> u64 {
        self.keep.get(&k.into()).copied().unwrap_or(0)
    }

    /// Space the next commit changes per owner, in blocks on disk: `(written, freed)`. The
    /// owner of a subtree is the object number of its key (a volume's number for its file
    /// system and its snapshots); the pool's own tree has none and is left out. Exact: every
    /// block the commit writes for a subtree and every block it frees from one is counted, so
    /// a counter kept from these values equals what the owner's subtrees hold. No I/O.
    pub fn pending_space(&self) -> BTreeMap<u64, (u64, u64)> {
        self.pending().1
    }

    /// Every allocation the next commit makes as things stand, the pool's own tree included:
    /// exact, no I/O. Clones are not counted (a clone writes its source, which is counted when
    /// dirty).
    pub fn pending_writes(&self) -> PendingWrites {
        self.pending().0
    }

    /// [`pending_writes`](Self::pending_writes) and [`pending_space`](Self::pending_space) at once. They go through everything
    /// that is not written yet, so who needs both, or one of them twice, asks once.
    pub fn pending(&self) -> (PendingWrites, BTreeMap<u64, (u64, u64)>) {
        let (mut writes, mut owners) = (PendingWrites::default(), BTreeMap::new());
        if let Some(Child::Dirty(top)) = &self.root {
            pending_in(top, &mut writes, Some(&mut owners));
        }
        for (owner, p) in &self.to_free {
            if let Some(o) = owner {
                owners.entry(*o).or_default().1 += disk_blocks(p);
            }
        }
        (writes, owners)
    }

    /// Levels of the pool's own tree (`sub = None`) or of the subtree at `sub`: 0 when empty,
    /// 1 for a root leaf. Error `NoSubtree` if `sub` holds no subtree.
    pub fn height(&mut self, sub: Option<Key>) -> Result<u8, TreeError> {
        self.with_root_ref(sub, |_, _, r| {
            Ok(match r {
                None => 0,
                Some(Child::Clean(p)) => p.level + 1,
                Some(Child::Dirty(n)) => n.level + 1,
            })
        })
    }

    /// Blocks on disk held by the subtrees at `keys`, each block once (clones share). Reads
    /// every node; for checks and recovery.
    pub fn subtrees_space(&mut self, keys: &[Key]) -> Result<u64, TreeError> {
        let mut seen = BTreeSet::new();
        let mut n = 0;
        for &k in keys {
            let mut blocks = Vec::new();
            self.with_root_ref(Some(k), |dev, stats, r| match r {
                Some(c) => collect_blocks(dev, stats, c, 0, &mut blocks),
                None => Ok(()),
            })?;
            for p in blocks {
                if seen.insert(p.addr0.block) {
                    n += disk_blocks(&p);
                }
            }
        }
        Ok(n)
    }

    /// The txg the next commit will have.
    pub fn next_txg(&self) -> u64 {
        self.pool.next_txg()
    }

    /// Birth txg of the root node of the subtree at `k` (`None` for an empty subtree or one
    /// whose root has uncommitted changes).
    pub fn subtree_birth(&mut self, k: impl Into<Key>) -> Result<Option<u64>, TreeError> {
        self.with_root_ref(Some(k.into()), |_, _, r| {
            Ok(match r {
                Some(Child::Clean(p)) => Some(p.birth_txg),
                _ => None,
            })
        })
    }

    /// At the next commit, makes `dst` a clone of the subtree at `src` as committed then: the
    /// same root, so every block is shared until one of them changes. Both trees then keep
    /// (see [`set_keep`](Self::set_keep)) everything born up to that txg. Error `NoSubtree` if
    /// `src` holds no subtree, `KeyExists` if `dst` is in use.
    pub fn clone_subtree(
        &mut self,
        src: impl Into<Key>,
        dst: impl Into<Key>,
    ) -> Result<(), TreeError> {
        let (src, dst) = (src.into(), dst.into());
        if !self.has_subtree(src)? {
            return Err(TreeError::NoSubtree);
        }
        let taken = self.clones.iter().any(|c| c.1 == dst || c.1 == src);
        if taken
            || self.with_root_ref(None, |dev, stats, r| match r {
                None => Ok(false),
                Some(c) => Ok(get_in(dev, c, dst, stats, |_, _, _| Ok(()))?.is_some()),
            })?
        {
            return Err(TreeError::KeyExists);
        }
        self.clones.push((src, dst));
        self.changes += 1;
        Ok(())
    }

    /// Replaces the subtree at `dst` with the committed subtree at `src` (a clone of an earlier
    /// state of `dst`, see [`clone_subtree`](Self::clone_subtree)). Changes in `dst` since then,
    /// committed or not, are dropped, and the blocks only they used (born after `dst`'s keep
    /// txg) are freed at commit. Error `NotAClone` if `src` has uncommitted changes or blocks
    /// newer than `dst` keeps: taking them over would let a later change in `dst` free a block
    /// `src` still uses.
    pub fn rollback_subtree(
        &mut self,
        dst: impl Into<Key>,
        src: impl Into<Key>,
    ) -> Result<(), TreeError> {
        let (dst, src) = (dst.into(), src.into());
        let keep = self.keep.get(&dst).copied().unwrap_or(0);
        self.with_root(None, |ctx, root| {
            let top = root.as_mut().ok_or(TreeError::NoSubtree)?;
            let src_root = get_in(
                &mut *ctx.dev,
                top,
                src,
                &mut *ctx.stats,
                |_, _, v| match v {
                    Val::Tree(None) => Ok(None),
                    Val::Tree(Some(Child::Clean(p))) if p.birth_txg <= keep => Ok(Some(*p)),
                    Val::Tree(Some(_)) => Err(TreeError::NotAClone),
                    _ => Err(TreeError::NoSubtree),
                },
            )?
            .ok_or(TreeError::NoSubtree)?;
            let blocks = ctx.subtree_blocks(top, dst, keep)?;
            *ctx.subtree_slot(top, dst)? = src_root.map(Child::Clean);
            ctx.to_free
                .extend(blocks.into_iter().map(|p| (Some(dst.obj), p)));
            Ok(())
        })?;
        self.changes += 1;
        Ok(())
    }

    /// Removes the clone at `k` and frees, at commit, the blocks only it uses: those born after
    /// `after` (the txg up to which an older clone shares them) that `next` (the next newer
    /// clone, or the tree that was cloned) does not also hold. Reads every node of both trees
    /// born after `after`. Nothing changes if a read fails.
    pub fn remove_clone(
        &mut self,
        k: impl Into<Key>,
        after: u64,
        next: impl Into<Key>,
    ) -> Result<(), TreeError> {
        let (k, next) = (k.into(), next.into());
        self.with_root(None, |ctx, root| {
            let top = root.as_mut().ok_or(TreeError::NoSubtree)?;
            let mut blocks = ctx.subtree_blocks(top, k, after)?;
            let shared: BTreeSet<u64> = ctx
                .subtree_blocks(top, next, after)?
                .iter()
                .map(|p| p.addr0.block)
                .collect();
            blocks.retain(|p| !shared.contains(&p.addr0.block));
            ctx.detach(root, k)?;
            ctx.to_free
                .extend(blocks.into_iter().map(|p| (Some(k.obj), p)));
            Ok(())
        })?;
        self.keep.remove(&k);
        self.changes += 1;
        Ok(())
    }

    /// The subtree at `k`, with the same operations as the pool's tree. Every operation fails
    /// with `NoSubtree` if `k` does not hold a subtree.
    pub fn sub(&mut self, k: impl Into<Key>) -> Subtree<'_, D> {
        Subtree {
            tree: self,
            key: k.into(),
        }
    }

    fn get_at(&mut self, sub: Option<Key>, k: Key) -> Result<Option<Vec<u8>>, TreeError> {
        self.with_root_ref(sub, |dev, stats, root| match root {
            None => Ok(None),
            Some(c) => get_in(dev, c, k, stats, |dev, stats, v| materialize(dev, v, stats)),
        })
    }

    fn insert_at(&mut self, sub: Option<Key>, k: Key, v: &[u8]) -> Result<Option<Prev>, TreeError> {
        if v.len() > MAX_VALUE {
            return Err(TreeError::ValueTooLarge);
        }
        self.put(sub, k, Val::Inline(v.to_vec()))
    }

    fn insert_data_at(
        &mut self,
        sub: Option<Key>,
        k: Key,
        v: &[u8],
    ) -> Result<Option<Prev>, TreeError> {
        if v.is_empty() || v.len() > MAX_DATA {
            return Err(TreeError::ValueTooLarge);
        }
        self.put(sub, k, Val::Data(Data::Dirty(v.to_vec())))
    }

    fn put(&mut self, sub: Option<Key>, k: Key, v: Val) -> Result<Option<Prev>, TreeError> {
        let r = self.with_root(sub, |ctx, root| {
            let old = ctx.put_root(root, k, v)?;
            Ok(retire(ctx.to_free, ctx.keep, ctx.owner, old))
        })?;
        self.changes += 1;
        Ok(r)
    }

    /// Makes the path to the leaf where `k` lives (or would be inserted) writable, without
    /// changing any key or value. A change to `k` afterwards needs no read, so it cannot fail
    /// on one: callers that must change several keys all or nothing touch them all first. A
    /// failed touch has changed nothing that a commit would show (the nodes are rewritten
    /// unchanged).
    fn touch_at(&mut self, sub: Option<Key>, k: Key) -> Result<(), TreeError> {
        self.with_root(sub, |ctx, root| match root {
            Some(c) => ctx.touch(c, k),
            None => Ok(()),
        })
    }

    fn remove_at(&mut self, sub: Option<Key>, k: Key) -> Result<Option<Prev>, TreeError> {
        let r = self.with_root(sub, |ctx, root| {
            let old = ctx.remove_root(root, k, false)?;
            Ok(retire(ctx.to_free, ctx.keep, ctx.owner, old))
        })?;
        if r.is_some() {
            self.changes += 1;
        }
        Ok(r)
    }

    /// How many plain values have been inserted, replaced or removed since the tree was
    /// opened, plus one per [`discard`](Self::discard) (touches and subtree operations not
    /// counted). A caller compares it before and
    /// after a change made of several steps to see whether a failed change left part of
    /// itself behind.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    fn range_at(
        &mut self,
        sub: Option<Key>,
        lo: Key,
        hi: Key,
        limit: usize,
    ) -> Result<Vec<(Key, Vec<u8>)>, TreeError> {
        let mut out = Vec::new();
        if limit > 0 {
            self.visit_range(sub, lo, hi, &mut |dev, stats, k, v| {
                out.push((k, materialize(dev, v, stats)?));
                Ok(out.len() < limit)
            })?;
        }
        Ok(out)
    }

    fn range_keys_at(
        &mut self,
        sub: Option<Key>,
        lo: Key,
        hi: Key,
        limit: usize,
    ) -> Result<Vec<Key>, TreeError> {
        let mut out = Vec::new();
        if limit > 0 {
            self.visit_range(sub, lo, hi, &mut |_, _, k, _| {
                out.push(k);
                Ok(out.len() < limit)
            })?;
        }
        Ok(out)
    }

    fn visit_range(
        &mut self,
        sub: Option<Key>,
        lo: Key,
        hi: Key,
        visit: &mut Visitor<'_, D>,
    ) -> Result<(), TreeError> {
        self.with_root_ref(sub, |dev, stats, root| {
            if let Some(c) = root
                && lo <= hi
            {
                range_in(dev, c, lo, hi, stats, visit)?;
            }
            Ok(())
        })
    }

    /// Runs `f` on the root of the pool's tree (`sub` = `None`) or of the subtree at `sub`,
    /// without changing anything.
    fn with_root_ref<T>(
        &mut self,
        sub: Option<Key>,
        f: impl FnOnce(&mut D, &mut Reads, Option<&Child>) -> Result<T, TreeError>,
    ) -> Result<T, TreeError> {
        let dev = self.pool.device_unchecked();
        match sub {
            None => f(dev, &mut self.stats, self.root.as_ref()),
            Some(sk) => {
                let Some(top) = &self.root else {
                    return Err(TreeError::NoSubtree);
                };
                get_in(dev, top, sk, &mut self.stats, |dev, stats, v| match v {
                    Val::Tree(t) => f(dev, stats, t.as_ref()),
                    _ => Err(TreeError::NoSubtree),
                })?
                .ok_or(TreeError::NoSubtree)
            }
        }
    }

    /// Runs `f` on the root slot of the pool's tree or of the subtree at `sub`, for a change.
    /// For a subtree, the path to it in the pool's tree is made writable only once it is known
    /// to exist.
    fn with_root<T>(
        &mut self,
        sub: Option<Key>,
        f: impl FnOnce(&mut Ctx<'_, D>, &mut Option<Child>) -> Result<T, TreeError>,
    ) -> Result<T, TreeError> {
        let keep = sub.and_then(|k| self.keep.get(&k).copied()).unwrap_or(0);
        let mut ctx = Ctx {
            dev: self.pool.device_unchecked(),
            to_free: &mut self.to_free,
            stats: &mut self.stats,
            keep: 0,
            owner: None,
        };
        match sub {
            None => f(&mut ctx, &mut self.root),
            Some(sk) => {
                let Some(top) = self.root.as_mut() else {
                    return Err(TreeError::NoSubtree);
                };
                if !ctx.is_subtree(top, sk)? {
                    return Err(TreeError::NoSubtree);
                }
                let slot = ctx.subtree_slot(top, sk)?;
                // The pool's own nodes on the path are never shared; the subtree's may be.
                ctx.keep = keep;
                ctx.owner = Some(sk.obj);
                f(&mut ctx, slot)
            }
        }
    }

    /// Alla nycklar och värden i ordning (för tester och `tfs-recovery`).
    pub fn scan(&mut self) -> Result<Vec<(Key, Vec<u8>)>, TreeError> {
        self.range(Key::MIN, Key::MAX, usize::MAX)
    }

    /// Skriver alla ändrade noder (barn före föräldrar, varje nod en gång, två kopior),
    /// frigör de gamla och bekräftar transaktionen. Efter `Ok` är allt beständigt.
    ///
    /// Skrivrätten prövas innan något skrivs (DFS-006): en skrivskyddad eller trasig pool ger
    /// fel utan en enda skrivning. Ett fel efter att skrivningarna börjat gör poolen trasig
    /// ([`PoolError::Failed`]): every write is refused until [`discard`](Self::discard) drops
    /// the transaction (when the failure came before the superblock writes) or the pool is
    /// mounted again.
    pub fn commit(&mut self) -> Result<u64, TreeError> {
        self.finish_commit()?;
        self.pool.check_writable()?;
        let txg = self.pool.next_txg();
        let r = self.commit_inner(txg);
        self.or_failed(r)
    }

    /// The first part of a [`commit`](Self::commit): everything of the transaction is on its way to the disk, and changes
    /// from now on belong to the next one. It is not durable before [`continue_commit`](Self::continue_commit) has said
    /// so. A failure until then loses both: it is the same as one in [`commit`](Self::commit), and noticed by the next
    /// call that commits, discards or continues.
    pub fn start_commit(&mut self) -> Result<(), TreeError> {
        if !self.clones.is_empty() || self.pending_volume_keys {
            // Seldom, and more than the superblock depends on those.
            return self.commit().map(drop);
        }
        self.finish_commit()?;
        self.pool.check_writable()?;
        let txg = self.pool.next_txg();
        let r = self.write_transaction(txg).map(drop);
        self.or_failed(r)
    }

    /// Goes on with what [`start_commit`](Self::start_commit) started, without waiting for the device. True when it is
    /// durable, or when nothing was started.
    pub fn continue_commit(&mut self) -> Result<bool, TreeError> {
        self.advance(false)
    }

    /// The same, but waits until it is durable.
    pub fn finish_commit(&mut self) -> Result<(), TreeError> {
        self.advance(true).map(drop)
    }

    /// Whether a commit is on its way to the disk.
    pub fn is_committing(&self) -> bool {
        self.started.is_some()
    }

    fn advance(&mut self, wait: bool) -> Result<bool, TreeError> {
        if self.started.is_none() {
            return Ok(true);
        }
        let r = self.advance_inner(wait);
        self.or_failed(r)
    }

    fn or_failed<T>(&mut self, r: Result<T, TreeError>) -> Result<T, TreeError> {
        if r.is_err() {
            self.pool.mark_failed();
            self.stats.repair = false;
            self.started = None;
        }
        r
    }

    /// The pending transaction is the first that uses the `incompat` features in `bits`. Every
    /// transaction from it on has them, unless [`discard`](Self::discard) drops it.
    pub(crate) fn require_features(&mut self, bits: u64) {
        self.pool.require(bits);
    }

    /// Whether there may be anything for [`discard`](Self::discard) to drop. True also when nodes were
    /// only made ready for a change.
    pub fn is_changed(&self) -> bool {
        !matches!(self.root, None | Some(Child::Clean(_)))
            || !self.to_free.is_empty()
            || !self.clones.is_empty()
            || !self.staged_gens.is_empty()
            || self.pending_volume_keys
            || self.pool.needs_recovery()
    }

    /// Drops every change since the last commit and continues from it, in memory, without a
    /// mount: also after a failed [`commit`](Self::commit), as long as the failure came before
    /// the superblock writes (a full pool, a node write error, a failing entropy source). The
    /// disk is already safe: blocks written by the failed commit are reachable from no
    /// superblock and become free again. Volume keys staged since the last commit are dropped,
    /// unless a failed commit had started writing the key area: then they stay (unused) and the
    /// area is written again with the next commit. Subtree keep marks are not touched.
    ///
    /// Error [`PoolError::Failed`] if a superblock write failed: whether that transaction is
    /// durable is unknown, so mount again.
    pub fn discard(&mut self) -> Result<(), TreeError> {
        // What was committed stays.
        self.finish_commit()?;
        self.pool.recover()?;
        if let Some(ks) = self.keystore.as_mut() {
            for g in core::mem::take(&mut self.staged_gens).into_iter().rev() {
                ks.discard_unpublished_key(g);
            }
            self.rebuild_ring()?;
        }
        self.pending_volume_keys = self.key_area_retry;
        self.space.discard_pending();
        self.root = self.pool.root().map(Child::Clean);
        self.to_free.clear();
        self.clones.clear();
        self.changes = self.changes.wrapping_add(1);
        self.stats.repair = self.pool.check_writable().is_ok();
        Ok(())
    }

    fn commit_inner(&mut self, txg: u64) -> Result<u64, TreeError> {
        let clones = self.write_transaction(txg)?;
        self.advance_inner(true)?;
        self.pending_volume_keys = false;
        self.key_area_retry = false;
        for (src, dst) in clones {
            for k in [src, dst] {
                let keep = self.keep.entry(k).or_insert(0);
                *keep = (*keep).max(txg);
            }
        }
        Ok(txg)
    }

    /// Writes everything of the transaction and starts to make it durable. Returns the clones that it makes.
    fn write_transaction(&mut self, txg: u64) -> Result<Vec<(Key, Key)>, TreeError> {
        // A fresh salt before the first block is written (TFS.md, "The nonce rule"): a failing
        // entropy source leaves the disk untouched.
        if let Some(c) = self.stats.crypt.as_mut() {
            c.begin_txg()?;
        }
        // Clones first: the source subtree is written, and the destination gets its root.
        let clones = core::mem::take(&mut self.clones);
        for &(src, dst) in &clones {
            let dev = self.pool.device_mut()?;
            let mut ctx = Ctx {
                dev,
                to_free: &mut self.to_free,
                stats: &mut self.stats,
                keep: 0,
                owner: None,
            };
            let top = self.root.as_mut().ok_or(TreeError::NoSubtree)?;
            if !ctx.is_subtree(top, src)? {
                return Err(TreeError::NoSubtree);
            }
            let key_gen = write_gen(ctx.stats, Some(src.obj))?;
            let ptr = match ctx.subtree_slot(top, src)? {
                None => None,
                Some(c) => Some(write_child(
                    &mut *ctx.dev,
                    &mut self.space,
                    c,
                    txg,
                    &mut *ctx.stats,
                    ObjectType::SubtreeNode,
                    key_gen,
                )?),
            };
            ctx.put_root(&mut self.root, dst, Val::Tree(ptr.map(Child::Clean)))?;
        }
        let key_gen = write_gen(&self.stats, None)?;
        let root_ptr = match &mut self.root {
            None => None,
            Some(c) => Some(write_child(
                self.pool.device_mut()?,
                &mut self.space,
                c,
                txg,
                &mut self.stats,
                ObjectType::TreeNode,
                key_gen,
            )?),
        };
        for (_, p) in core::mem::take(&mut self.to_free) {
            for a in [p.addr0, p.addr1] {
                if !a.is_none() {
                    self.space.free_on_disk(a.block, p.blocks(), txg)?;
                }
            }
        }
        // Publish the keys after the tree writes have succeeded and before
        // a superblock can make blocks sealed with those keys reachable.
        if self.pending_volume_keys {
            self.staged_gens.clear();
            self.key_area_retry = true;
            self.write_key_area()?;
        }
        // An interruption here leaves the key of a volume that never came to be. It harms
        // nothing, and `retire_key_gens` removes it.
        self.pool.begin(root_ptr)?;
        self.space.txg_started();
        // Bekräftelsen flushar efter alla tidigare skrivningar, också lagningar (DFS-012).
        self.started = Some(core::mem::take(&mut self.stats.unflushed));
        Ok(clones)
    }

    fn advance_inner(&mut self, wait: bool) -> Result<bool, TreeError> {
        if !self.pool.advance(wait)? {
            return Ok(false);
        }
        self.stats.stats.repaired += self.started.take().unwrap_or(0);
        self.space.txg_committed(self.pool.txg())?;
        loop {
            let trim = self.space.take_trim();
            if trim.is_empty() {
                break;
            }
            for (s, l) in trim {
                if self.pool.device_mut()?.discard(s, l).is_err() {
                    self.stats.stats.trim_errors += 1;
                } else {
                    self.stats.stats.trimmed_blocks += l;
                }
            }
        }
        Ok(true)
    }

    /// Skrubbning (DFS-010): läser **båda** kopiorna av varje nod i det senast bekräftade trädet,
    /// kontrollerar checksummorna och lagar en trasig kopia från den hela (bara när poolen får
    /// skrivas). Vanliga läsningar och monteringen läser bara tills en kopia stämmer, så en trasig
    /// reservkopia märks först här. Ändringar som inte bekräftats berörs inte.
    ///
    /// Kostnaden är en läsning av två block per nod i trädet, så skrubbning körs när systemet
    /// väljer (t.ex. schemalagt), inte vid varje montering.
    pub fn scrub(&mut self) -> Result<ScrubReport, TreeError> {
        self.finish_commit()?;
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
                &mut BTreeSet::new(),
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
    pub fn into_device(mut self) -> D {
        // If it fails, the disk has the transaction before it, as after a power cut.
        let _ = self.finish_commit();
        self.pool.into_device()
    }
}

/// A subtree of the pool's tree (from [`Tree::sub`]): the same operations as [`Tree`], on the
/// B-tree whose root pointer is the value at `key`. Changes become durable with
/// [`Tree::commit`], together with everything else in the transaction.
#[derive(Debug)]
pub struct Subtree<'a, D> {
    tree: &'a mut Tree<D>,
    key: Key,
}

impl<D: BlockDevice> Subtree<'_, D> {
    /// See [`Tree::get`].
    pub fn get(&mut self, k: impl Into<Key>) -> Result<Option<Vec<u8>>, TreeError> {
        self.tree.get_at(Some(self.key), k.into())
    }

    /// See [`Tree::insert`].
    pub fn insert(&mut self, k: impl Into<Key>, v: &[u8]) -> Result<Option<Prev>, TreeError> {
        self.tree.insert_at(Some(self.key), k.into(), v)
    }

    /// See [`Tree::insert_data`].
    pub fn insert_data(&mut self, k: impl Into<Key>, v: &[u8]) -> Result<Option<Prev>, TreeError> {
        self.tree.insert_data_at(Some(self.key), k.into(), v)
    }

    /// Makes the path to `k` writable without changing anything, so that a following change
    /// to `k` cannot fail on a read. See [`Tree::touch`].
    pub fn touch(&mut self, k: impl Into<Key>) -> Result<(), TreeError> {
        self.tree.touch_at(Some(self.key), k.into())
    }

    /// See [`Tree::remove`].
    pub fn remove(&mut self, k: impl Into<Key>) -> Result<Option<Prev>, TreeError> {
        self.tree.remove_at(Some(self.key), k.into())
    }

    /// See [`Tree::range`].
    pub fn range(
        &mut self,
        lo: Key,
        hi: Key,
        limit: usize,
    ) -> Result<Vec<(Key, Vec<u8>)>, TreeError> {
        self.tree.range_at(Some(self.key), lo, hi, limit)
    }

    /// See [`Tree::range_keys`].
    pub fn range_keys(&mut self, lo: Key, hi: Key, limit: usize) -> Result<Vec<Key>, TreeError> {
        self.tree.range_keys_at(Some(self.key), lo, hi, limit)
    }

    /// Every key and value in order.
    pub fn scan(&mut self) -> Result<Vec<(Key, Vec<u8>)>, TreeError> {
        self.range(Key::MIN, Key::MAX, usize::MAX)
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
        cksum_alg: ChecksumAlg::WRITE,
        obj_type: ObjectType::Data,
        level: 0,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0; 16],
        tag: [0; 16],
    }
}

/// `seen` holds the blocks already checked: a node or data block shared by clones is read once.
fn scrub_in<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    stats: &mut Reads,
    report: &mut ScrubReport,
    seen: &mut BTreeSet<u64>,
) -> Result<(), TreeError> {
    if !seen.insert(p.addr0.block) {
        return Ok(());
    }
    report.nodes += 1;
    let node = match load(dev, p, stats) {
        Ok(n) => n,
        Err(TreeError::Corrupt { .. } | TreeError::InvalidNodePointer { .. }) => {
            report.unreadable += 1;
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    match &node.entries {
        Entries::Interior(e) => {
            for (_, c) in e {
                if let Child::Clean(cp) = c {
                    scrub_in(dev, cp, stats, report, seen)?;
                }
            }
        }
        Entries::Leaf(e) => {
            for (_, v) in e {
                if let Val::Tree(Some(Child::Clean(sp))) = v {
                    scrub_in(dev, sp, stats, report, seen)?;
                }
                if let Val::Data(Data::Clean(dp)) = v
                    && seen.insert(dp.addr0.block)
                {
                    report.data += 1;
                    match read_data(dev, dp, stats) {
                        Ok(_) => {}
                        Err(TreeError::Corrupt { .. }) => report.unreadable += 1,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }
    Ok(())
}

/// Skriver ett ändrat barn (och dess ändrade barn) och gör det rent. `ty` is the node type:
/// `TreeNode` in the pool's tree, `SubtreeNode` in a subtree. `key_gen` is the key the node and
/// its data blocks are sealed with, 0 in an unencrypted pool.
fn write_child<D: BlockDevice>(
    dev: &mut D,
    space: &mut Allocator,
    c: &mut Child,
    txg: u64,
    stats: &mut Reads,
    ty: ObjectType,
    key_gen: u32,
) -> Result<BlockPtr, TreeError> {
    let node = match c {
        Child::Clean(p) => return Ok(*p),
        Child::Dirty(n) => n,
    };
    match &mut node.entries {
        Entries::Interior(e) => {
            for (_, child) in e.iter_mut() {
                write_child(dev, space, child, txg, stats, ty, key_gen)?;
            }
        }
        Entries::Leaf(e) => {
            // Data före lövet som pekar på den (skrivordningen data → metadata, TFS.md).
            for (k, v) in e.iter_mut() {
                if let Val::Data(d @ Data::Dirty(_)) = v {
                    let Data::Dirty(bytes) = &*d else {
                        unreachable!()
                    };
                    *d = Data::Clean(write_data(dev, space, bytes, txg, stats, key_gen)?);
                    stats.stats.data_written += 1;
                }
                // A subtree is written before the leaf that holds its root pointer, with the
                // key of its owner (the object number of its key).
                if let Val::Tree(Some(t)) = v {
                    let sub_gen = write_gen(stats, Some(k.obj))?;
                    write_child(dev, space, t, txg, stats, ObjectType::SubtreeNode, sub_gen)?;
                }
            }
        }
    }
    let mut block = node.encode();
    let a0 = space.alloc(1)?;
    let a1 = space.alloc_ditto(1)?;
    let mut p = BlockPtr {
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
        cksum_alg: ChecksumAlg::WRITE,
        obj_type: ty,
        level: node.level,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0; 16],
        tag: [0; 16],
    };
    seal(stats, key_gen, &mut p, &mut block)?;
    // The checksum covers the stored (sealed) bytes, so scrubbing and repair need no key.
    p.set_checksum(&block);
    p.validate()
        .map_err(|_: FormatError| TreeError::Corrupt { block: a0.start() })?;
    dev.write(a0.start(), &block)?;
    dev.write(a1.start(), &block)?;
    stats.stats.nodes_written += 1;
    *c = Child::Clean(p);
    Ok(p)
}

/// The key generation new blocks of `owner` get (`None` = the pool's own tree), or 0 in an
/// unencrypted pool.
fn write_gen(stats: &Reads, owner: Option<u64>) -> Result<u32, TreeError> {
    match &stats.crypt {
        None => Ok(0),
        Some(c) => Ok(c.ring().write_gen(owner)?),
    }
}

/// Seals `buf` with `key_gen` and fills in the pointer's encryption fields. Does nothing when
/// `key_gen` is 0 (unencrypted pool).
fn seal(
    stats: &mut Reads,
    key_gen: u32,
    p: &mut BlockPtr,
    buf: &mut [u8],
) -> Result<(), TreeError> {
    if key_gen == 0 {
        return Ok(());
    }
    let c = stats.crypt.as_mut().ok_or(TreeError::Locked)?;
    c.seal(key_gen, p, buf)?;
    Ok(())
}

/// Skriver ett datavärde till nya, sammanhängande block (en kopia). Resten av sista blocket fylls
/// med nollor; checksumman gäller de `len` byte som värdet har.
fn write_data<D: BlockDevice>(
    dev: &mut D,
    space: &mut Allocator,
    bytes: &[u8],
    txg: u64,
    stats: &mut Reads,
    key_gen: u32,
) -> Result<BlockPtr, TreeError> {
    let len = bytes.len();
    debug_assert!(len > 0 && len <= MAX_DATA);
    let n = len.div_ceil(BLOCK_SIZE);
    let ext = space.alloc(n as u64)?;
    let mut buf = vec![0u8; n * BLOCK_SIZE];
    buf[..len].copy_from_slice(bytes);
    let mut p = BlockPtr {
        addr0: BlockAddr {
            device: 0,
            block: ext.start(),
        },
        addr1: BlockAddr::default(),
        lsize: len as u32,
        psize: len as u32,
        birth_txg: txg,
        key_gen: 0,
        enc: EncryptionAlg::None,
        comp: CompressionAlg::None,
        cksum_alg: ChecksumAlg::WRITE,
        obj_type: ObjectType::Data,
        level: 0,
        nonce: [0; 12],
        salt: [0; 24],
        cksum: [0; 16],
        tag: [0; 16],
    };
    seal(stats, key_gen, &mut p, &mut buf[..len])?;
    p.set_checksum(&buf[..len]);
    p.validate()
        .map_err(|_: FormatError| TreeError::InvalidDataPointer { block: ext.start() })?;
    dev.write(ext.start(), &buf)?;
    Ok(p)
}

/// Går igenom ett träd vid montering och noterar alla block. Returnerar om trädet var helt.
/// Delade delträd som redan gåtts igenom (från ett nyare överblock) läses inte igen, men deras
/// resultat (helt eller inte) gäller också här.
fn walk<D: BlockDevice>(
    dev: &mut D,
    p: &BlockPtr,
    older: Option<u64>,
    reach: &mut Reached,
    verified: &mut Visits,
    stats: &mut Reads,
) -> Result<bool, TreeError> {
    // DFS-008: att ett block är nåbart och att delträdet under det är helt är två olika saker.
    // Resultatet för delträdet sparas per pekare, så att ett äldre träd som delar en nod med ett
    // trasigt barn också räknas som trasigt. Tidigare räckte det att noden redan var besökt.
    // Nyckeln är hela pekaren: en annan pekare till samma block (t.ex. en ogiltig) får inte ärva
    // eller förstöra resultatet. Ett delat delträd nås alltid via samma pekare.
    // Its hash stands for it: whole pointers would take much memory in a large pool.
    let key = Visits::key(p);
    // DFS-011: bara en nod som faktiskt lästs och godkänts får läggas in bland de nåbara blocken,
    // också när samma pekare dyker upp igen i ett annat överblock. En ogiltig eller oläsbar pekare
    // (t.ex. in i ringen) skulle annars hamna i allokatorn och stoppa monteringen, trots att ett
    // äldre helt träd hittats.
    match verified.get(p.level, &key) {
        Some(Visit::Rejected) => return Ok(false),
        Some(Visit::Loaded { complete }) => {
            record(reach, p, older)?;
            return Ok(complete);
        }
        None => {}
    }
    let node = match load(dev, p, stats) {
        Ok(n) => n,
        Err(TreeError::Corrupt { .. } | TreeError::InvalidNodePointer { .. }) => {
            verified.insert(p.level, key, Visit::Rejected);
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    record(reach, p, older)?;
    let mut complete = true;
    match &node.entries {
        Entries::Interior(e) => {
            for (_, c) in e {
                if let Child::Clean(cp) = c {
                    complete &= walk(dev, cp, older, reach, verified, stats)?;
                }
            }
        }
        // Datablock läses inte vid monteringen (det vore att läsa hela disken). Pekarna är
        // kontrollerade av `load`, så blocken ligger inom dataområdet och kan räknas som använda.
        Entries::Leaf(e) => {
            for (_, v) in e {
                match v {
                    Val::Data(Data::Clean(dp)) => record(reach, dp, older)?,
                    // Subtrees are walked like the pool's tree. They nest one level only
                    // (`Node::decode`), so the recursion depth stays bounded.
                    Val::Tree(Some(Child::Clean(sp))) => {
                        complete &= walk(dev, sp, older, reach, verified, stats)?;
                    }
                    _ => {}
                }
            }
        }
    }
    verified.insert(p.level, key, Visit::Loaded { complete });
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

/// The results of [`walk`], so that a subtree that several trees share is read once. This saves
/// time and decides nothing: a node that was forgotten is read again and gives the same result.
/// Therefore the memory for it has a limit. When there are too many of a level they are
/// forgotten together, and those that are met again are the ones that the older trees share with a
/// changed neighbour. Nodes high in the tree are few and save the most, so each level has its own.
#[derive(Debug, Default)]
struct Visits([BTreeMap<[u8; 16], Visit>; 3]);

impl Visits {
    /// Leaves, the nodes above them, and all others.
    const LIMITS: [usize; 3] = [64 * 1024, 128 * 1024, 128 * 1024];

    fn key(p: &BlockPtr) -> [u8; 16] {
        let hash = blake3::hash(&BlockPtr::encode(Some(p)));
        let mut key = [0; 16];
        key.copy_from_slice(&hash.as_bytes()[..16]);
        key
    }

    fn get(&self, level: u8, key: &[u8; 16]) -> Option<Visit> {
        self.0[usize::from(level).min(2)].get(key).copied()
    }

    fn insert(&mut self, level: u8, key: [u8; 16], visit: Visit) {
        let level = usize::from(level).min(2);
        if self.0[level].len() >= Self::LIMITS[level] {
            self.0[level].clear();
        }
        self.0[level].insert(key, visit);
    }
}

/// Noterar ett blocks kopior som nåbara.
fn record(reach: &mut Reached, p: &BlockPtr, older: Option<u64>) -> Result<(), TreeError> {
    for a in [p.addr0, p.addr1] {
        if !a.is_none() {
            reach.note(a.block, p.blocks(), older)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tree_find_tests.rs"]
mod find_tests;
