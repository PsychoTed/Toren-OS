// SPDX-License-Identifier: MIT OR Apache-2.0
//! Filer ovanpå B-trädet (steg 7b). Kataloger kommer i steg 7c.
//!
//! Varje fil är ett **objekt** med ett nummer. Allt som hör till objektet ligger intill varandra i
//! trädet ([`Key`]: objekt, sort, position):
//!
//! | Nyckel | Värde |
//! |---|---|
//! | `(0, 0, 0)` | Filsystemets huvudpost: version och nästa lediga objektnummer |
//! | `(obj, 1, 0)` | Inod: typ, storlek, länkar, tider, styckstorlek |
//! | `(obj, 2, pos)` | Filens innehåll från byte `pos`, ett **stycke** (chunk) |
//!
//! Filens innehåll delas i stycken om `2^chunk_log2` byte (4 KiB till 128 KiB, standard
//! 128 KiB). Ett stycke lagras utan avslutande nollor; ett stycke som bara är nollor lagras inte
//! alls (glesa filer). Små stycken (högst [`MAX_VALUE`] byte) ligger direkt i lövet, större i egna
//! datablock. Styckstorleken är en avvägning, som `recordsize` i ZFS: stora stycken ger lite
//! metadata och bra sekventiell skrivning, men en liten skrivning mitt i ett stort stycke skriver
//! om hela stycket. Filer med många små slumpade skrivningar (databaser) bör få små stycken.
//!
//! Inga tider hämtas från någon klocka: anroparen sätter tiden med [`Fs::set_time`], så att
//! biblioteket fungerar likadant i kärnan, på Linux och i tester.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::dev::BlockDevice;
use crate::format::Uuid;
use crate::tree::{Key, MAX_DATA, MAX_VALUE, Tree, TreeError, TreeOpenReport};

/// Objektnummer för filsystemets egen metadata.
pub const META_OBJ: u64 = 0;
/// Objektnummer reserverat för rotkatalogen (steg 7c).
pub const ROOT_OBJ: u64 = 1;
/// Första objektnummer för nya objekt.
pub const FIRST_OBJ: u64 = 2;

/// Sort: filsystemets huvudpost (bara i objekt 0).
pub const KIND_META: u8 = 0;
/// Sort: inod.
pub const KIND_INODE: u8 = 1;
/// Sort: filinnehåll (stycken).
pub const KIND_DATA: u8 = 2;

/// Minsta styckstorlek (log2): ett block.
pub const MIN_CHUNK_LOG2: u8 = 12;
/// Största styckstorlek (log2): [`MAX_DATA`].
pub const MAX_CHUNK_LOG2: u8 = 17;
/// Standard för nya filer: 128 KiB.
pub const DEFAULT_CHUNK_LOG2: u8 = 17;
/// Största filstorlek: 2^62 byte. Gränsen gör att `pos + len` aldrig slår runt.
pub const MAX_FILE_SIZE: u64 = 1 << 62;

const META_MAGIC: [u8; 8] = *b"DFS-FSYS";
const META_VERSION: u16 = 1;
const META_SIZE: usize = 32;
const INODE_VERSION: u8 = 1;
/// Storlek på en kodad inod.
pub const INODE_SIZE: usize = 64;

const _: () = assert!(1 << MAX_CHUNK_LOG2 == MAX_DATA);

/// Fel från filsystemet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    /// Fel från trädet (och därunder poolen, allokatorn och enheten).
    Tree(TreeError),
    /// Objektet finns inte.
    NotFound {
        /// Objektnummer.
        obj: u64,
    },
    /// Objektet har fel typ för operationen (t.ex. skrivning till en katalog).
    WrongType {
        /// Objektnummer.
        obj: u64,
    },
    /// Inoden bryter mot formatet.
    InvalidInode {
        /// Objektnummer.
        obj: u64,
    },
    /// Ett stycke bryter mot formatet (längre än styckstorleken).
    InvalidChunk {
        /// Objektnummer.
        obj: u64,
        /// Styckets position.
        pos: u64,
    },
    /// Huvudposten saknas eller bryter mot formatet.
    InvalidMeta,
    /// Styckstorleken ligger utanför 4 KiB–128 KiB.
    InvalidChunkSize,
    /// Position och längd går över [`MAX_FILE_SIZE`].
    FileTooLarge,
    /// Objektnumren är slut (efter 2^64 skapade objekt).
    NoObjectNumbers,
}

impl From<TreeError> for FsError {
    fn from(e: TreeError) -> Self {
        Self::Tree(e)
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for FsError {}

/// Objekttyp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjKind {
    /// Vanlig fil.
    File = 1,
    /// Katalog (steg 7c).
    Dir = 2,
}

/// En inod (DFS_FORMAT.md "Filer").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inode {
    /// Typ.
    pub kind: ObjKind,
    /// Styckstorlek, log2.
    pub chunk_log2: u8,
    /// Antal kataloglänkar (steg 7c). 0 för en fil som ännu inte har något namn.
    pub nlink: u32,
    /// Storlek i byte.
    pub size: u64,
    /// Senaste ändring av innehållet (ns, anroparens klocka).
    pub mtime_ns: u64,
    /// Senaste ändring av inoden (ns).
    pub ctime_ns: u64,
    /// När objektet skapades (ns).
    pub btime_ns: u64,
}

impl Inode {
    /// Kodar inoden.
    pub fn encode(&self) -> [u8; INODE_SIZE] {
        let mut b = [0u8; INODE_SIZE];
        b[0] = INODE_VERSION;
        b[1] = self.kind as u8;
        b[2] = self.chunk_log2;
        // b[3]: flaggor, 0 i v0.
        b[4..8].copy_from_slice(&self.nlink.to_le_bytes());
        b[8..16].copy_from_slice(&self.size.to_le_bytes());
        b[16..24].copy_from_slice(&self.mtime_ns.to_le_bytes());
        b[24..32].copy_from_slice(&self.ctime_ns.to_le_bytes());
        b[32..40].copy_from_slice(&self.btime_ns.to_le_bytes());
        b
    }

    /// Avkodar och validerar en inod. `None` om den bryter mot formatet.
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != INODE_SIZE || b[0] != INODE_VERSION || b[3] != 0 {
            return None;
        }
        if b[40..].iter().any(|&x| x != 0) {
            return None;
        }
        let kind = match b[1] {
            1 => ObjKind::File,
            2 => ObjKind::Dir,
            _ => return None,
        };
        let chunk_log2 = b[2];
        if !(MIN_CHUNK_LOG2..=MAX_CHUNK_LOG2).contains(&chunk_log2) {
            return None;
        }
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 byte"));
        let size = u64_at(8);
        if size > MAX_FILE_SIZE {
            return None;
        }
        Some(Self {
            kind,
            chunk_log2,
            nlink: u32::from_le_bytes(b[4..8].try_into().expect("4 byte")),
            size,
            mtime_ns: u64_at(16),
            ctime_ns: u64_at(24),
            btime_ns: u64_at(32),
        })
    }

    fn chunk(&self) -> u64 {
        1 << self.chunk_log2
    }
}

fn inode_key(obj: u64) -> Key {
    Key::new(obj, KIND_INODE, 0)
}

fn chunk_key(obj: u64, pos: u64) -> Key {
    Key::new(obj, KIND_DATA, pos)
}

const META_KEY: Key = Key::new(META_OBJ, KIND_META, 0);

fn encode_meta(next_obj: u64) -> [u8; META_SIZE] {
    let mut b = [0u8; META_SIZE];
    b[0..8].copy_from_slice(&META_MAGIC);
    b[8..10].copy_from_slice(&META_VERSION.to_le_bytes());
    b[16..24].copy_from_slice(&next_obj.to_le_bytes());
    b
}

fn decode_meta(b: &[u8]) -> Option<u64> {
    if b.len() != META_SIZE
        || b[0..8] != META_MAGIC
        || b[8..10] != META_VERSION.to_le_bytes()
        || b[10..16].iter().any(|&x| x != 0)
        || b[24..].iter().any(|&x| x != 0)
    {
        return None;
    }
    let next = u64::from_le_bytes(b[16..24].try_into().ok()?);
    (next >= FIRST_OBJ).then_some(next)
}

/// Ett filsystem i en pool. Äger trädet.
#[derive(Debug)]
pub struct Fs<D> {
    tree: Tree<D>,
    next_obj: u64,
    meta_dirty: bool,
    now_ns: u64,
}

impl<D: BlockDevice> Fs<D> {
    /// Skapar en pool med ett tomt filsystem och bekräftar det.
    pub fn create(dev: D, pool_uuid: Uuid, device_uuid: Uuid, trim: bool) -> Result<Self, FsError> {
        let mut tree = Tree::create(dev, pool_uuid, device_uuid, trim)?;
        tree.insert(META_KEY, &encode_meta(FIRST_OBJ))?;
        tree.commit()?;
        Ok(Self {
            tree,
            next_obj: FIRST_OBJ,
            meta_dirty: false,
            now_ns: 0,
        })
    }

    /// Monterar ett filsystem (se [`Tree::open`]).
    pub fn open(dev: D, trim: bool) -> Result<(Self, TreeOpenReport), FsError> {
        let (mut tree, report) = Tree::open(dev, trim)?;
        let raw = tree.get(META_KEY)?.ok_or(FsError::InvalidMeta)?;
        let next_obj = decode_meta(&raw).ok_or(FsError::InvalidMeta)?;
        Ok((
            Self {
                tree,
                next_obj,
                meta_dirty: false,
                now_ns: 0,
            },
            report,
        ))
    }

    /// Sätter tiden (ns) som skrivs i inoder vid följande ändringar.
    pub fn set_time(&mut self, now_ns: u64) {
        self.now_ns = now_ns;
    }

    /// Skapar en tom fil med styckstorlek `2^chunk_log2` (standard 128 KiB). Returnerar
    /// objektnumret. Filen har inget namn (`nlink` 0) förrän kataloger finns (steg 7c).
    pub fn create_file(&mut self, chunk_log2: Option<u8>) -> Result<u64, FsError> {
        let chunk_log2 = chunk_log2.unwrap_or(DEFAULT_CHUNK_LOG2);
        if !(MIN_CHUNK_LOG2..=MAX_CHUNK_LOG2).contains(&chunk_log2) {
            return Err(FsError::InvalidChunkSize);
        }
        let obj = self.next_obj;
        let next = obj.checked_add(1).ok_or(FsError::NoObjectNumbers)?;
        let ino = Inode {
            kind: ObjKind::File,
            chunk_log2,
            nlink: 0,
            size: 0,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
        };
        self.tree.insert(inode_key(obj), &ino.encode())?;
        self.next_obj = next;
        self.meta_dirty = true;
        Ok(obj)
    }

    /// Inoden för `obj`.
    pub fn stat(&mut self, obj: u64) -> Result<Inode, FsError> {
        let raw = self
            .tree
            .get(inode_key(obj))?
            .ok_or(FsError::NotFound { obj })?;
        Inode::decode(&raw).ok_or(FsError::InvalidInode { obj })
    }

    fn file(&mut self, obj: u64) -> Result<Inode, FsError> {
        let ino = self.stat(obj)?;
        if ino.kind != ObjKind::File {
            return Err(FsError::WrongType { obj });
        }
        Ok(ino)
    }

    fn put_inode(&mut self, obj: u64, ino: &Inode) -> Result<(), FsError> {
        self.tree.insert(inode_key(obj), &ino.encode())?;
        Ok(())
    }

    /// Styckets lagrade byte (utan avslutande nollor), tomt om stycket saknas.
    fn read_chunk(&mut self, obj: u64, ino: &Inode, pos: u64) -> Result<Vec<u8>, FsError> {
        let v = self.tree.get(chunk_key(obj, pos))?.unwrap_or_default();
        if v.len() as u64 > ino.chunk() {
            return Err(FsError::InvalidChunk { obj, pos });
        }
        Ok(v)
    }

    /// Lagrar ett stycke: utan avslutande nollor, inte alls om det bara är nollor, i lövet om
    /// det är litet och annars i datablock.
    fn store_chunk(&mut self, obj: u64, pos: u64, mut v: Vec<u8>) -> Result<(), FsError> {
        let end = v.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
        v.truncate(end);
        let k = chunk_key(obj, pos);
        if v.is_empty() {
            self.tree.remove(k)?;
        } else if v.len() <= MAX_VALUE {
            self.tree.insert(k, &v)?;
        } else {
            self.tree.insert_data(k, &v)?;
        }
        Ok(())
    }

    /// Läser högst `len` byte från `pos`. Kortare vid filens slut; tomt efter den. Hål läses som
    /// nollor.
    pub fn read(&mut self, obj: u64, pos: u64, len: usize) -> Result<Vec<u8>, FsError> {
        let ino = self.file(obj)?;
        if pos >= ino.size {
            return Ok(Vec::new());
        }
        let end = pos.saturating_add(len as u64).min(ino.size);
        let mut out = vec![0u8; (end - pos) as usize];
        let cs = ino.chunk();
        let mut c = pos & !(cs - 1);
        while c < end {
            let stored = self.read_chunk(obj, &ino, c)?;
            // Styckets del som överlappar [pos, end), relativt stycket.
            let from = pos.max(c) - c;
            let to = (end.min(c + cs) - c).min(stored.len() as u64);
            if from < to {
                let dst = (c + from - pos) as usize;
                out[dst..dst + (to - from) as usize]
                    .copy_from_slice(&stored[from as usize..to as usize]);
            }
            c += cs;
        }
        Ok(out)
    }

    /// Skriver `data` från `pos`. Filen växer vid behov; ett glapp före `pos` blir ett hål.
    pub fn write(&mut self, obj: u64, pos: u64, data: &[u8]) -> Result<(), FsError> {
        let mut ino = self.file(obj)?;
        let end = pos
            .checked_add(data.len() as u64)
            .filter(|&e| e <= MAX_FILE_SIZE)
            .ok_or(FsError::FileTooLarge)?;
        let cs = ino.chunk();
        let mut c = pos & !(cs - 1);
        while c < end {
            let from = (pos.max(c) - c) as usize;
            let to = (end.min(c + cs) - c) as usize;
            let src = &data[(c + from as u64 - pos) as usize..(c + to as u64 - pos) as usize];
            let chunk = if from == 0 && to as u64 == cs {
                src.to_vec()
            } else {
                let mut v = self.read_chunk(obj, &ino, c)?;
                if v.len() < to {
                    v.resize(to, 0);
                }
                v[from..to].copy_from_slice(src);
                v
            };
            self.store_chunk(obj, c, chunk)?;
            c += cs;
        }
        ino.size = ino.size.max(end);
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// Ändrar filens storlek. Krymper den tas allt efter den nya storleken bort (och kommer inte
    /// tillbaka om filen växer igen); växer den blir det nya ett hål.
    pub fn truncate(&mut self, obj: u64, size: u64) -> Result<(), FsError> {
        let mut ino = self.file(obj)?;
        if size > MAX_FILE_SIZE {
            return Err(FsError::FileTooLarge);
        }
        if size < ino.size {
            let cs = ino.chunk();
            let c = size & !(cs - 1);
            // Stycken helt efter den nya storleken.
            let first_gone = if size == c { c } else { c + cs };
            self.remove_keys(chunk_key(obj, first_gone), chunk_key(obj, u64::MAX))?;
            // Stycket som den nya storleken hamnar mitt i.
            if size > c {
                let mut v = self.read_chunk(obj, &ino, c)?;
                v.truncate((size - c) as usize);
                self.store_chunk(obj, c, v)?;
            }
        }
        ino.size = size;
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(obj, &ino)
    }

    /// Tar bort ett objekt helt: inod och innehåll. Datablocken frigörs vid bekräftelsen.
    pub fn remove_object(&mut self, obj: u64) -> Result<(), FsError> {
        self.stat(obj)?;
        self.remove_keys(Key::new(obj, 0, 0), Key::new(obj, u8::MAX, u64::MAX))
    }

    /// Tar bort alla nycklar i `[lo, hi]` utan att läsa datablocken.
    fn remove_keys(&mut self, lo: Key, hi: Key) -> Result<(), FsError> {
        loop {
            let keys = self.tree.range_keys(lo, hi, 256)?;
            if keys.is_empty() {
                return Ok(());
            }
            for k in keys {
                self.tree.remove(k)?;
            }
        }
    }

    /// Bekräftar transaktionen (se [`Tree::commit`]).
    pub fn commit(&mut self) -> Result<u64, FsError> {
        if self.meta_dirty {
            self.tree.insert(META_KEY, &encode_meta(self.next_obj))?;
            self.meta_dirty = false;
        }
        Ok(self.tree.commit()?)
    }

    /// Trädet (för diagnostik och tester).
    pub fn tree(&mut self) -> &mut Tree<D> {
        &mut self.tree
    }

    /// Avmonterar och lämnar tillbaka enheten. Ändringar efter senaste `commit` försvinner.
    pub fn into_device(self) -> D {
        self.tree.into_device()
    }
}
