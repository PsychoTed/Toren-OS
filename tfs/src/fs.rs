// SPDX-License-Identifier: MIT OR Apache-2.0
//! Filer och kataloger ovanpå B-trädet (steg 7b och 7c).
//!
//! Varje fil är ett **objekt** med ett nummer. Allt som hör till objektet ligger intill varandra i
//! trädet ([`Key`]: objekt, sort, position):
//!
//! | Nyckel | Värde |
//! |---|---|
//! | `(0, 0, 0)` | Filsystemets huvudpost: version och nästa lediga objektnummer |
//! | `(obj, 1, 0)` | Inod: typ, storlek, länkar, tider, styckstorlek |
//! | `(obj, 2, pos)` | Filens innehåll från byte `pos`, ett **stycke** (chunk) |
//! | `(dir, 3, hash)` | Katalogposter vars namn har hashen `hash` |
//! | `(dir, 4, 0)` | Katalogens förälder (roten är sin egen) |
//!
//! Filens innehåll delas i stycken om `2^chunk_log2` byte (4 KiB till 128 KiB, standard
//! 128 KiB). Ett stycke lagras utan avslutande nollor; ett stycke som bara är nollor lagras inte
//! alls (glesa filer). Små stycken (högst [`MAX_VALUE`] byte) ligger direkt i lövet, större i egna
//! datablock. Styckstorleken är en avvägning, som `recordsize` i ZFS: stora stycken ger lite
//! metadata och bra sekventiell skrivning, men en liten skrivning mitt i ett stort stycke skriver
//! om hela stycket. Filer med många små slumpade skrivningar (databaser) bör få små stycken.
//!
//! **Kataloger:** en post per namn, i en hink med nyckeln `(dir, 3, hash(namn))`. Hashen är de
//! första 8 byte av SHA-384 över namnet: att hitta två namn med samma hash kräver i praktiken
//! 2^64 försök även för den som väljer namnen, så hinkar med fler än en post förekommer i stort
//! sett aldrig, men formatet klarar dem (så många som ryms i ett lövvärde). Namn jämförs
//! byte för byte (namnpolicy 0, som Linux); andra policyer per volym kommer med volymerna.
//!
//! Inga tider hämtas från någon klocka: anroparen sätter tiden med [`Fs::set_time`], så att
//! biblioteket fungerar likadant i kärnan, på Linux och i tester.

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::dev::BlockDevice;
use crate::format::{Uuid, sha384};
use crate::tree::{Key, MAX_DATA, MAX_VALUE, Tree, TreeError, TreeOpenReport};

/// Objektnummer för filsystemets egen metadata.
pub const META_OBJ: u64 = 0;
/// Rotkatalogens objektnummer (skapas med filsystemet).
pub const ROOT_OBJ: u64 = 1;
/// Första objektnummer för nya objekt.
pub const FIRST_OBJ: u64 = 2;

/// Sort: filsystemets huvudpost (bara i objekt 0).
pub const KIND_META: u8 = 0;
/// Sort: inod.
pub const KIND_INODE: u8 = 1;
/// Sort: filinnehåll (stycken).
pub const KIND_DATA: u8 = 2;
/// Sort: katalogposter (en hink per namnhash).
pub const KIND_DIRENT: u8 = 3;
/// Sort: katalogens förälder.
pub const KIND_PARENT: u8 = 4;
/// Längsta namn i byte.
pub const MAX_NAME: usize = 255;
/// Namnpolicy 0: namn jämförs byte för byte (som Linux).
pub const NAME_POLICY_BYTES: u8 = 0;

/// Minsta styckstorlek (log2): ett block.
pub const MIN_CHUNK_LOG2: u8 = 12;
/// Största styckstorlek (log2): [`MAX_DATA`].
pub const MAX_CHUNK_LOG2: u8 = 17;
/// Standard för nya filer: 128 KiB.
pub const DEFAULT_CHUNK_LOG2: u8 = 17;
/// Största filstorlek: 2^62 byte. Gränsen gör att `pos + len` aldrig slår runt.
pub const MAX_FILE_SIZE: u64 = 1 << 62;

const META_MAGIC: [u8; 8] = *b"TFS-FSYS";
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
    /// Namnet finns redan i katalogen.
    Exists,
    /// Objektet är inte en katalog.
    NotADirectory {
        /// Objektnummer.
        obj: u64,
    },
    /// Objektet är en katalog (och operationen gäller filer).
    IsADirectory {
        /// Objektnummer.
        obj: u64,
    },
    /// Katalogen är inte tom.
    NotEmpty {
        /// Objektnummer.
        obj: u64,
    },
    /// Ogiltigt namn: tomt, längre än [`MAX_NAME`], `.`, `..`, eller med `/` eller NUL.
    InvalidName,
    /// En katalog kan inte flyttas in i sig själv eller sitt eget delträd.
    InvalidRename,
    /// Namnet finns inte.
    NoSuchName,
    /// Hinken för namnets hash är full (flera namn med samma 64-bitars hash).
    BucketFull,
    /// Filen har redan 2^32 − 1 namn.
    TooManyLinks,
    /// Objektet har fortfarande namn och kan inte tas bort direkt.
    StillLinked {
        /// Objektnummer.
        obj: u64,
    },
    /// En katalogpost bryter mot formatet (t.ex. fel hash, fel typ eller ogiltigt namn).
    InvalidDirent {
        /// Katalogens objektnummer.
        dir: u64,
    },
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

/// En inod (TFS_FORMAT.md "Filer").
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

fn dirent_key(dir: u64, hash: u64) -> Key {
    Key::new(dir, KIND_DIRENT, hash)
}

fn parent_key(dir: u64) -> Key {
    Key::new(dir, KIND_PARENT, 0)
}

/// Namnets hash: de första 8 byte (LE) av SHA-384 över namnet.
pub fn name_hash(name: &[u8]) -> u64 {
    let h = sha384(name);
    u64::from_le_bytes(h[0..8].try_into().expect("8 byte"))
}

/// Namnregler (namnpolicy 0): 1–255 byte, inte `.` eller `..`, varken `/` eller NUL.
pub fn check_name(name: &[u8]) -> Result<(), FsError> {
    if name.is_empty()
        || name.len() > MAX_NAME
        || name == b"."
        || name == b".."
        || name.iter().any(|&c| c == b'/' || c == 0)
    {
        return Err(FsError::InvalidName);
    }
    Ok(())
}

/// En katalogpost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Namnet.
    pub name: Vec<u8>,
    /// Objektet namnet pekar på.
    pub obj: u64,
    /// Objektets typ.
    pub kind: ObjKind,
}

/// Kodar en hink: posterna sorterade efter namn, var och en `name_len` (1), namn, `obj` (8, LE),
/// `type` (1).
fn encode_bucket(entries: &[DirEntry]) -> Vec<u8> {
    let mut b = Vec::new();
    for e in entries {
        b.push(e.name.len() as u8);
        b.extend_from_slice(&e.name);
        b.extend_from_slice(&e.obj.to_le_bytes());
        b.push(e.kind as u8);
    }
    b
}

/// Avkodar och validerar en hink med nyckeln `hash`. `None` om den bryter mot formatet.
fn decode_bucket(b: &[u8], hash: u64) -> Option<Vec<DirEntry>> {
    decode_bucket_with(b, hash, name_hash)
}

/// Som [`decode_bucket`] med en valfri hashfunktion (enhetstesterna använder en konstant hash
/// för att pröva hinkar med flera poster, som riktiga namn i praktiken aldrig ger).
fn decode_bucket_with(b: &[u8], hash: u64, hasher: fn(&[u8]) -> u64) -> Option<Vec<DirEntry>> {
    let mut out: Vec<DirEntry> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let n = b[i] as usize;
        let name = b.get(i + 1..i + 1 + n)?;
        let rest = b.get(i + 1 + n..i + 1 + n + 9)?;
        check_name(name).ok()?;
        if hasher(name) != hash || out.last().is_some_and(|p| p.name.as_slice() >= name) {
            return None;
        }
        let obj = u64::from_le_bytes(rest[0..8].try_into().ok()?);
        let kind = match rest[8] {
            1 => ObjKind::File,
            2 => ObjKind::Dir,
            _ => return None,
        };
        if obj < FIRST_OBJ {
            return None;
        }
        out.push(DirEntry {
            name: name.to_vec(),
            obj,
            kind,
        });
        i += 1 + n + 9;
    }
    (!out.is_empty()).then_some(out)
}

const META_KEY: Key = Key::new(META_OBJ, KIND_META, 0);

fn encode_meta(next_obj: u64) -> [u8; META_SIZE] {
    let mut b = [0u8; META_SIZE];
    b[0..8].copy_from_slice(&META_MAGIC);
    b[8..10].copy_from_slice(&META_VERSION.to_le_bytes());
    b[10] = NAME_POLICY_BYTES;
    b[16..24].copy_from_slice(&next_obj.to_le_bytes());
    b
}

fn decode_meta(b: &[u8]) -> Option<u64> {
    if b.len() != META_SIZE
        || b[0..8] != META_MAGIC
        || b[8..10] != META_VERSION.to_le_bytes()
        || b[10] != NAME_POLICY_BYTES
        || b[11..16].iter().any(|&x| x != 0)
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
        let root = Inode {
            kind: ObjKind::Dir,
            chunk_log2: DEFAULT_CHUNK_LOG2,
            nlink: 1,
            size: 0,
            mtime_ns: 0,
            ctime_ns: 0,
            btime_ns: 0,
        };
        tree.insert(inode_key(ROOT_OBJ), &root.encode())?;
        tree.insert(parent_key(ROOT_OBJ), &ROOT_OBJ.to_le_bytes())?;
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
    /// objektnumret. Filen har inget namn (`nlink` 0): ge den ett med [`link`](Self::link),
    /// eller skapa den med [`create_at`](Self::create_at).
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

    /// Tar bort ett objekt utan namn (`nlink` 0, t.ex. en fil från [`create_file`]) helt: inod
    /// och innehåll. Datablocken frigörs vid bekräftelsen. Objekt med namn tas bort via
    /// [`unlink`](Self::unlink) och [`rmdir`](Self::rmdir).
    ///
    /// [`create_file`]: Self::create_file
    pub fn remove_object(&mut self, obj: u64) -> Result<(), FsError> {
        let ino = self.stat(obj)?;
        if ino.nlink != 0 {
            return Err(FsError::StillLinked { obj });
        }
        self.destroy(obj)
    }

    fn destroy(&mut self, obj: u64) -> Result<(), FsError> {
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

    // ------------------------------------------------------------ kataloger (steg 7c)

    fn dir(&mut self, obj: u64) -> Result<Inode, FsError> {
        let ino = self.stat(obj)?;
        if ino.kind != ObjKind::Dir {
            return Err(FsError::NotADirectory { obj });
        }
        Ok(ino)
    }

    fn bucket(&mut self, dir: u64, hash: u64) -> Result<Vec<DirEntry>, FsError> {
        match self.tree.get(dirent_key(dir, hash))? {
            None => Ok(Vec::new()),
            Some(raw) => decode_bucket(&raw, hash).ok_or(FsError::InvalidDirent { dir }),
        }
    }

    /// Kontrollerar att en hink ryms i ett lövvärde. Anropas innan något ändras.
    fn check_bucket(entries: &[DirEntry]) -> Result<(), FsError> {
        let len: usize = entries.iter().map(|e| e.name.len() + 10).sum();
        if len > MAX_VALUE {
            return Err(FsError::BucketFull);
        }
        Ok(())
    }

    fn put_bucket(
        &mut self,
        dir: u64,
        hash: u64,
        mut entries: Vec<DirEntry>,
    ) -> Result<(), FsError> {
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        if entries.is_empty() {
            self.tree.remove(dirent_key(dir, hash))?;
        } else {
            Self::check_bucket(&entries)?;
            self.tree
                .insert(dirent_key(dir, hash), &encode_bucket(&entries))?;
        }
        Ok(())
    }

    /// Uppdaterar katalogens tider efter en ändring av dess poster.
    fn touch_dir(&mut self, dir: u64) -> Result<(), FsError> {
        let mut ino = self.dir(dir)?;
        ino.mtime_ns = self.now_ns;
        ino.ctime_ns = self.now_ns;
        self.put_inode(dir, &ino)
    }

    /// Posten för `name` i `dir`, eller `None`. Posten kontrolleras mot objektets inod.
    pub fn lookup(&mut self, dir: u64, name: &[u8]) -> Result<Option<DirEntry>, FsError> {
        check_name(name)?;
        self.dir(dir)?;
        let e = self
            .bucket(dir, name_hash(name))?
            .into_iter()
            .find(|e| e.name == name);
        if let Some(e) = &e {
            let ino = match self.stat(e.obj) {
                Ok(i) => i,
                Err(FsError::NotFound { .. }) => return Err(FsError::InvalidDirent { dir }),
                Err(err) => return Err(err),
            };
            if ino.kind != e.kind || ino.nlink == 0 {
                return Err(FsError::InvalidDirent { dir });
            }
        }
        Ok(e)
    }

    /// Lägger till en post. Kräver att namnet inte finns.
    fn add_entry(&mut self, dir: u64, e: DirEntry) -> Result<(), FsError> {
        let hash = name_hash(&e.name);
        let mut b = self.bucket(dir, hash)?;
        if b.iter().any(|x| x.name == e.name) {
            return Err(FsError::Exists);
        }
        b.push(e);
        self.put_bucket(dir, hash, b)
    }

    fn new_obj(&mut self) -> Result<u64, FsError> {
        let obj = self.next_obj;
        self.next_obj = obj.checked_add(1).ok_or(FsError::NoObjectNumbers)?;
        self.meta_dirty = true;
        Ok(obj)
    }

    /// Kontrollerar att `name` kan läggas till i `dir` (giltigt, ledigt, plats i hinken).
    fn check_new_name(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        if self.lookup(dir, name)?.is_some() {
            return Err(FsError::Exists);
        }
        let mut b = self.bucket(dir, name_hash(name))?;
        b.push(DirEntry {
            name: name.to_vec(),
            obj: FIRST_OBJ,
            kind: ObjKind::File,
        });
        Self::check_bucket(&b)
    }

    /// Skapar en tom fil med namnet `name` i `dir`. Returnerar objektnumret.
    pub fn create_at(
        &mut self,
        dir: u64,
        name: &[u8],
        chunk_log2: Option<u8>,
    ) -> Result<u64, FsError> {
        self.check_new_name(dir, name)?;
        let obj = self.create_file(chunk_log2)?;
        let mut ino = self.stat(obj)?;
        ino.nlink = 1;
        self.put_inode(obj, &ino)?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj,
                kind: ObjKind::File,
            },
        )?;
        self.touch_dir(dir)?;
        Ok(obj)
    }

    /// Skapar en tom katalog med namnet `name` i `dir`. Returnerar objektnumret.
    pub fn mkdir(&mut self, dir: u64, name: &[u8]) -> Result<u64, FsError> {
        self.check_new_name(dir, name)?;
        let obj = self.new_obj()?;
        let ino = Inode {
            kind: ObjKind::Dir,
            chunk_log2: DEFAULT_CHUNK_LOG2,
            nlink: 1,
            size: 0,
            mtime_ns: self.now_ns,
            ctime_ns: self.now_ns,
            btime_ns: self.now_ns,
        };
        self.put_inode(obj, &ino)?;
        self.tree.insert(parent_key(obj), &dir.to_le_bytes())?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj,
                kind: ObjKind::Dir,
            },
        )?;
        self.touch_dir(dir)?;
        Ok(obj)
    }

    /// Ger filen `file` ytterligare ett namn (hård länk). Kataloger kan inte länkas.
    pub fn link(&mut self, dir: u64, name: &[u8], file: u64) -> Result<(), FsError> {
        let mut ino = self.stat(file)?;
        if ino.kind == ObjKind::Dir {
            return Err(FsError::IsADirectory { obj: file });
        }
        self.check_new_name(dir, name)?;
        ino.nlink = ino.nlink.checked_add(1).ok_or(FsError::TooManyLinks)?;
        ino.ctime_ns = self.now_ns;
        self.put_inode(file, &ino)?;
        self.add_entry(
            dir,
            DirEntry {
                name: name.to_vec(),
                obj: file,
                kind: ObjKind::File,
            },
        )?;
        self.touch_dir(dir)
    }

    /// Tar bort posten (utan kontroller) och returnerar den.
    fn take_entry(&mut self, dir: u64, name: &[u8]) -> Result<DirEntry, FsError> {
        let hash = name_hash(name);
        let mut b = self.bucket(dir, hash)?;
        let i = b
            .iter()
            .position(|e| e.name == name)
            .ok_or(FsError::NoSuchName)?;
        let e = b.remove(i);
        self.put_bucket(dir, hash, b)?;
        Ok(e)
    }

    /// Minskar en fils `nlink`; vid 0 tas filen bort.
    fn drop_link(&mut self, file: u64) -> Result<(), FsError> {
        let mut ino = self.stat(file)?;
        ino.nlink = ino.nlink.saturating_sub(1);
        if ino.nlink == 0 {
            self.destroy(file)
        } else {
            ino.ctime_ns = self.now_ns;
            self.put_inode(file, &ino)
        }
    }

    fn is_empty_dir(&mut self, dir: u64) -> Result<bool, FsError> {
        Ok(self
            .tree
            .range_keys(dirent_key(dir, 0), dirent_key(dir, u64::MAX), 1)?
            .is_empty())
    }

    /// Tar bort namnet `name` (en fil) ur `dir`. Filen tas bort när dess sista namn försvinner.
    pub fn unlink(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        let e = self.lookup(dir, name)?.ok_or(FsError::NoSuchName)?;
        if e.kind == ObjKind::Dir {
            return Err(FsError::IsADirectory { obj: e.obj });
        }
        self.take_entry(dir, name)?;
        self.drop_link(e.obj)?;
        self.touch_dir(dir)
    }

    /// Tar bort den tomma katalogen `name` ur `dir`.
    pub fn rmdir(&mut self, dir: u64, name: &[u8]) -> Result<(), FsError> {
        let e = self.lookup(dir, name)?.ok_or(FsError::NoSuchName)?;
        if e.kind != ObjKind::Dir {
            return Err(FsError::NotADirectory { obj: e.obj });
        }
        if !self.is_empty_dir(e.obj)? {
            return Err(FsError::NotEmpty { obj: e.obj });
        }
        self.take_entry(dir, name)?;
        self.destroy(e.obj)?;
        self.touch_dir(dir)
    }

    /// Katalogens förälder (roten är sin egen).
    pub fn parent(&mut self, dir: u64) -> Result<u64, FsError> {
        self.dir(dir)?;
        let raw = self
            .tree
            .get(parent_key(dir))?
            .ok_or(FsError::InvalidInode { obj: dir })?;
        let p: [u8; 8] = raw
            .as_slice()
            .try_into()
            .map_err(|_| FsError::InvalidInode { obj: dir })?;
        Ok(u64::from_le_bytes(p))
    }

    /// Om `dir` är `anc` eller ligger under den. Följer föräldrarna upp till roten; en kedja
    /// som inte når roten inom 2^16 steg (en manipulerad disk med en cykel) ger fel.
    fn is_under(&mut self, mut dir: u64, anc: u64) -> Result<bool, FsError> {
        for _ in 0..(1u32 << 16) {
            if dir == anc {
                return Ok(true);
            }
            if dir == ROOT_OBJ {
                return Ok(false);
            }
            dir = self.parent(dir)?;
        }
        Err(FsError::InvalidInode { obj: dir })
    }

    /// Byter namn på (och flyttar) `from` i `from_dir` till `to` i `to_dir`, som `rename(2)`:
    /// finns `to` ersätts det (en fil av en fil, en tom katalog av en katalog). Allt kontrolleras
    /// innan något ändras, så ett fel lämnar allt orört.
    pub fn rename(
        &mut self,
        from_dir: u64,
        from: &[u8],
        to_dir: u64,
        to: &[u8],
    ) -> Result<(), FsError> {
        let src = self.lookup(from_dir, from)?.ok_or(FsError::NoSuchName)?;
        check_name(to)?;
        self.dir(to_dir)?;
        if from_dir == to_dir && from == to {
            return Ok(());
        }
        if src.kind == ObjKind::Dir && self.is_under(to_dir, src.obj)? {
            return Err(FsError::InvalidRename);
        }
        let victim = self.lookup(to_dir, to)?;
        if let Some(v) = &victim {
            if v.obj == src.obj {
                // Två namn på samma fil: som rename(2), ingenting händer.
                return Ok(());
            }
            match (src.kind, v.kind) {
                (ObjKind::Dir, ObjKind::File) => return Err(FsError::NotADirectory { obj: v.obj }),
                (ObjKind::File, ObjKind::Dir) => return Err(FsError::IsADirectory { obj: v.obj }),
                (ObjKind::Dir, ObjKind::Dir) if !self.is_empty_dir(v.obj)? => {
                    return Err(FsError::NotEmpty { obj: v.obj });
                }
                _ => {}
            }
        }
        // Ryms den nya posten i sin hink (efter att det som försvinner ur den tagits bort)?
        let (hf, ht) = (name_hash(from), name_hash(to));
        let mut b = self.bucket(to_dir, ht)?;
        b.retain(|e| e.name != to && !(from_dir == to_dir && hf == ht && e.name == from));
        b.push(DirEntry {
            name: to.to_vec(),
            obj: src.obj,
            kind: src.kind,
        });
        Self::check_bucket(&b)?;

        // Ändringarna.
        if let Some(v) = victim {
            self.take_entry(to_dir, to)?;
            match v.kind {
                ObjKind::File => self.drop_link(v.obj)?,
                ObjKind::Dir => self.destroy(v.obj)?,
            }
        }
        self.take_entry(from_dir, from)?;
        self.add_entry(
            to_dir,
            DirEntry {
                name: to.to_vec(),
                obj: src.obj,
                kind: src.kind,
            },
        )?;
        if src.kind == ObjKind::Dir && from_dir != to_dir {
            self.tree
                .insert(parent_key(src.obj), &to_dir.to_le_bytes())?;
        }
        let mut ino = self.stat(src.obj)?;
        ino.ctime_ns = self.now_ns;
        self.put_inode(src.obj, &ino)?;
        self.touch_dir(from_dir)?;
        if to_dir != from_dir {
            self.touch_dir(to_dir)?;
        }
        Ok(())
    }

    /// Alla poster i `dir`, i hashordning (stabil mellan anrop så länge katalogen inte ändras).
    pub fn read_dir(&mut self, dir: u64) -> Result<Vec<DirEntry>, FsError> {
        self.dir(dir)?;
        let mut out = Vec::new();
        for (k, raw) in
            self.tree
                .range(dirent_key(dir, 0), dirent_key(dir, u64::MAX), usize::MAX)?
        {
            out.extend(decode_bucket(&raw, k.off).ok_or(FsError::InvalidDirent { dir })?);
        }
        Ok(out)
    }

    /// Objektet för en absolut sökväg (`/a/b`). Tomma delar och `.` hoppas över, `..` går till
    /// föräldern.
    pub fn resolve(&mut self, path: &[u8]) -> Result<u64, FsError> {
        if path.first() != Some(&b'/') {
            return Err(FsError::InvalidName);
        }
        let mut cur = ROOT_OBJ;
        for part in path.split(|&c| c == b'/') {
            match part {
                b"" | b"." => {}
                b".." => cur = self.parent(cur)?,
                name => {
                    cur = self.lookup(cur, name)?.ok_or(FsError::NoSuchName)?.obj;
                }
            }
        }
        Ok(cur)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn same_hash(_: &[u8]) -> u64 {
        7
    }

    fn e(name: &[u8], obj: u64, kind: ObjKind) -> DirEntry {
        DirEntry {
            name: name.to_vec(),
            obj,
            kind,
        }
    }

    /// Hinkar med flera poster (samma hash): kodning, sortering, kanonisk form och storlek.
    #[test]
    fn bucket_with_collisions() {
        let v = vec![
            e(b"a", 2, ObjKind::File),
            e(b"bb", 3, ObjKind::Dir),
            e(&[b'z'; 255], u64::MAX, ObjKind::File),
        ];
        let b = encode_bucket(&v);
        assert_eq!(b.len(), (1 + 1 + 9) + (1 + 2 + 9) + (1 + 255 + 9));
        assert_eq!(decode_bucket_with(&b, 7, same_hash), Some(v.clone()));
        assert_eq!(decode_bucket_with(&b, 8, same_hash), None, "fel hash");
        // Fel ordning, dubbletter, tom hink och avhuggen post avvisas.
        let rev: Vec<_> = v.iter().rev().cloned().collect();
        assert_eq!(decode_bucket_with(&encode_bucket(&rev), 7, same_hash), None);
        let dup = vec![v[0].clone(), v[0].clone()];
        assert_eq!(decode_bucket_with(&encode_bucket(&dup), 7, same_hash), None);
        assert_eq!(decode_bucket_with(&[], 7, same_hash), None);
        assert_eq!(decode_bucket_with(&b[..b.len() - 1], 7, same_hash), None);
        // Ogiltig typ, objekt 0/1 och ogiltigt namn.
        for (i, x) in [(10, 9u8), (2, 0)] {
            let mut c = b.clone();
            c[i] = x;
            if i == 2 {
                c[3..10].fill(0);
            }
            assert_eq!(decode_bucket_with(&c, 7, same_hash), None, "byte {i}");
        }
        let slash = encode_bucket(&[e(b"a/b", 2, ObjKind::File)]);
        assert_eq!(decode_bucket_with(&slash, 7, same_hash), None);
        // Fyra namn om 255 byte ryms inte i ett lövvärde (1 024 byte); tre gör det.
        let big: Vec<_> = (0..4u8)
            .map(|i| e(&[b'a' + i; 255], 2, ObjKind::File))
            .collect();
        assert_eq!(Fs::<crate::dev::MemDevice>::check_bucket(&big[..3]), Ok(()));
        assert_eq!(
            Fs::<crate::dev::MemDevice>::check_bucket(&big),
            Err(FsError::BucketFull)
        );
    }
}
