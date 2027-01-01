//! Capabilities (0.5 step 1, ADR-0023, docs/CAPABILITIES.md).
//!
//! A process reaches kernel objects only through handles in its own table
//! (I1). A handle is a `u32`: bits 0-15 index the table, bits 16-31 are the
//! slot's generation, bumped on every close, so a stale handle never reaches
//! another capability. Handle 0 is never valid.
//!
//! Each table entry refers to a node in the **derivation tree**, kept in one
//! kernel arena. A node holds the object, the rights, the flags, its depth
//! and its place in the tree (parent, first child, siblings). Deriving makes
//! a child with equal or fewer rights (I2, I3). Revoking a node frees all its
//! descendants (I5): their holders' table entries still point at the freed
//! node with its old generation, so using them gives `CAP_REVOKED`. Closing
//! a node frees only that node; its children move up to its parent.
//!
//! **Budget (creator pays).** Every node is charged to the process that
//! created it, also when it is held by someone else, and a process can have
//! at most `BUDGET` nodes at a time (one of Toren's own, `TRUSTED_BUDGET`), and
//! `MAX_MAPPED` more for its mappings of memory objects. The arena grows in chunks of
//! `CHUNK_NODES` nodes, allocated outside the lock, up to `MAX_CHUNKS`, and an
//! empty chunk is given back. No allocation happens under a lock. Ordinary
//! programs cannot take the last `RESERVED_NODES` nodes, so Toren's own
//! services and the kernel go on working, whatever the programs do.
//!
//! **Table.** It starts with `FIRST_SLOTS` entries and doubles up to
//! `TABLE_SLOTS` (`TRUSTED_SLOTS`) when a new capability finds none free. The longer one is
//! allocated outside the lock, and an entry keeps its index.
//!
//! **Generations.** A node's generation only grows. When an empty chunk is
//! given back, the arena remembers one past the highest generation it held
//! for that chunk slot, and a new chunk in the slot starts there, so a stale
//! table entry never matches a later node. A node whose generation would
//! wrap is retired for good (it stays counted as used, so its chunk is never
//! given back).
//!
//! **Lock order:** a process's table → the arena. Revocation releases the
//! arena lock every `REVOKE_BATCH` nodes; the node being revoked is marked
//! first, so nothing can be derived below it while the walk runs.
#![cfg_attr(not(feature = "selftest"), deny(clippy::arithmetic_side_effects))] // DOS-229

use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::vec::Vec;
use crate::mm::frame::Account;
use crate::mm::tryarc::TryArc;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The most entries of an ordinary process's table, index 0 unused (handle 0 is never valid).
pub const TABLE_SLOTS: usize = 4096;
/// The same for one of Toren's own programs: as many as a handle can name. The compositor has some for each
/// window, and how many windows there are is the user's choice (ADR-0074).
pub const TRUSTED_SLOTS: usize = 1 << 16;
/// Entries that a table starts with. It doubles when they are not enough, and never shrinks.
const FIRST_SLOTS: usize = 256;
const _: () = assert!(TABLE_SLOTS.is_multiple_of(FIRST_SLOTS) && TABLE_SLOTS.is_power_of_two() && TABLE_SLOTS <= TRUSTED_SLOTS);
/// Nodes a process may have created at the same time, those of its mappings not counted.
pub const BUDGET: u32 = TABLE_SLOTS as u32 - 1;
/// The same for one of Toren's own programs.
pub const TRUSTED_BUDGET: u32 = TRUSTED_SLOTS as u32 - 1;
/// Mappings of memory objects that a process may have at the same time. Each has a node.
pub const MAX_MAPPED: u32 = 1024;
/// The same for one of Toren's own programs: the file service has a page for each folder of each app that runs.
pub const TRUSTED_MAPPED: u32 = 4096;
/// Deepest allowed derivation chain (requirement 3 in CAPABILITIES.md).
pub const MAX_DEPTH: u8 = 64;
const CHUNK_NODES: usize = 64;
const MAX_CHUNKS: usize = 1024;
/// Nodes that ordinary programs cannot take.
const RESERVED_NODES: usize = MAX_CHUNKS * CHUNK_NODES / 4;
const REVOKE_BATCH: usize = 64;
const NONE: u32 = u32::MAX;
/// Generation of a node that may never be used again.
const RETIRED: u32 = u32::MAX;

/// Rights (ADR-0023). Unused bits must be zero. The numbers are ABI; the
/// memory rights get their objects in a later step.
#[allow(dead_code)]
pub mod rights {
    pub const READ: u32 = 1 << 0;
    pub const WRITE: u32 = 1 << 1;
    pub const EXECUTE: u32 = 1 << 2;
    pub const MAP: u32 = 1 << 3;
    pub const GRANT: u32 = 1 << 4;
    pub const REVOKE: u32 = 1 << 5;
    pub const SEND: u32 = 1 << 6;
    pub const RECEIVE: u32 = 1 << 7;
    pub const ALL: u32 = (1 << 8) - 1;
}

/// Flags (ADR-0023). Unused bits must be zero.
pub mod flags {
    /// May be transferred to another process (I4).
    pub const TRANSFERABLE: u32 = 1 << 0;
    /// Consumed by its first successful use (from 0.5 step 2, IPC).
    pub const ONCE: u32 = 1 << 1;
    pub const ALL: u32 = (1 << 2) - 1;
}

/// Object kinds, stable numbers (reported by `cap_info`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u16)]
pub enum Kind {
    Endpoint = 1,
    Notification = 2,
    Memory = 3,
    Input = 4,
    PciDevice = 5,
    InputSource = 6,
    /// The right to power off or restart the machine (`crate::power`).
    Power = 7,
    /// The right to create processes (`process_spawn`, ADR-0030).
    Spawner = 8,
    /// One process created by `process_spawn`, for its parent (ADR-0030).
    Process = 9,
    /// The text console's keys and output, for the user shell (`crate::terminal`).
    Console = 10,
    /// The right to read system information (`sys_info`, `crate::sysinfo`).
    SystemInfo = 11,
    /// The right to ask for the starts that stay in the kernel (`launch`,
    /// `crate::launcher`).
    Launcher = 12,
    /// A terminal window's side of a pseudo-console (`console_host`,
    /// `crate::terminal::ConsoleHost`, ABI 0.33).
    ConsoleHost = 13,
    /// The right to create virtual machines (`vm_create`, ADR-0044, ABI 0.51).
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    VmCreator = 14,
    /// One virtual machine (`crate::virtual_guest::vm`).
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    Vm = 15,
    /// The right to turn its own pages into code (`mem_protect`, ADR-0047,
    /// ABI 0.56).
    NewCode = 16,
    /// The right to set the wall clock (`wall_clock_set`, ADR-0056, ABI 0.63).
    Clock = 17,
    /// The right to change what programs are protected from (`protection_set`, ADR-0075).
    Protection = 18,
    /// The right to keep stowed memory on a disk (`swap`, ABI `swap`).
    Swap = 19,
    /// The right to start the driver packages that the system lists (`driver_package`, ADR-0071).
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    DriverPackages = 20,
}

/// An IPC endpoint (0.5 step 2, `crate::ipc`). It counts the capabilities
/// that may receive and send on it, so the other side learns `PEER_DEAD`
/// when the last one goes.
pub struct Endpoint {
    pub id: u64,
    receivers: AtomicUsize,
    senders: AtomicUsize,
    pub(crate) queue: Mutex<crate::ipc::Queue>,
}

static NEXT_ENDPOINT: AtomicU64 = AtomicU64::new(1);
static LIVE_ENDPOINTS: AtomicUsize = AtomicUsize::new(0);

/// An empty queue, copied into a new endpoint (from `.rodata`, not built
/// on the stack: it is a few KiB).
const EMPTY_QUEUE: Mutex<crate::ipc::Queue> = Mutex::new(crate::ipc::Queue::new());

impl Endpoint {
    /// A new endpoint on the heap, built in place. `None` if the heap is
    /// out of memory.
    pub fn create() -> Option<TryArc<Endpoint>> {
        // SAFETY: all four fields are written.
        let e = unsafe {
            TryArc::new_init(|p: *mut Endpoint| {
                core::ptr::addr_of_mut!((*p).id).write(NEXT_ENDPOINT.fetch_add(1, Ordering::Relaxed));
                core::ptr::addr_of_mut!((*p).receivers).write(AtomicUsize::new(0));
                core::ptr::addr_of_mut!((*p).senders).write(AtomicUsize::new(0));
                core::ptr::addr_of_mut!((*p).queue).write(EMPTY_QUEUE);
            })
        }?;
        LIVE_ENDPOINTS.fetch_add(1, Ordering::Relaxed);
        Some(e)
    }

    /// Capabilities with `RECEIVE` that exist (also in messages in flight).
    pub fn receivers(&self) -> usize {
        self.receivers.load(Ordering::Acquire)
    }

    /// Capabilities with `SEND` that exist.
    pub fn senders(&self) -> usize {
        self.senders.load(Ordering::Acquire)
    }

    /// A node with `rights` to this endpoint was created (under the arena
    /// lock, so it is counted before anyone can free it).
    fn holder_added(&self, rights: u32) {
        if rights & rights::RECEIVE != 0 {
            self.receivers.fetch_add(1, Ordering::AcqRel);
        }
        if rights & rights::SEND != 0 {
            self.senders.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// A node with `rights` was freed (outside every lock). The side that
    /// lost its last peer is told (`crate::ipc`).
    fn holder_gone(&self, rights: u32) {
        if rights & rights::RECEIVE != 0 && self.receivers.fetch_sub(1, Ordering::AcqRel) == 1 {
            crate::ipc::receivers_gone(self);
        }
        if rights & rights::SEND != 0 && self.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            crate::ipc::senders_gone(self);
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some((n, _)) = self.queue.lock().bound.take() {
            n.holder_gone(rights::SEND);
        }
        LIVE_ENDPOINTS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Endpoints that exist right now (for leak checks).
#[cfg(feature = "selftest")]
pub fn live_endpoints() -> usize {
    LIVE_ENDPOINTS.load(Ordering::Relaxed)
}

#[derive(Clone)]
pub enum Object {
    Endpoint(TryArc<Endpoint>),
    Notification(TryArc<crate::ipc::Notification>),
    Memory(TryArc<crate::mm::memobj::MemObject>),
    Input(TryArc<crate::input::InputQueue>),
    PciDevice(TryArc<crate::arch::pci::Device>),
    InputSource(TryArc<crate::input::InputSource>),
    Power(TryArc<crate::power::PowerCap>),
    Spawner(TryArc<crate::programs::spawn::Spawner>),
    Process(TryArc<crate::programs::spawn::ProcessHandle>),
    Console(TryArc<crate::terminal::Terminal>),
    SystemInfo(TryArc<crate::sysinfo::SystemInfoCap>),
    Launcher(TryArc<crate::launcher::LauncherCap>),
    ConsoleHost(TryArc<crate::terminal::ConsoleHost>),
    NewCode,
    Clock,
    Protection,
    /// `swap`: only `swap-service` has it (`crate::fs`).
    Swap,
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    VmCreator,
    /// `driver-packages`: nobody has it yet but the tests. It is for the service that fetches them.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    #[cfg_attr(not(feature = "test-cases"), expect(dead_code, reason = "the service that fetches packages comes after the kernel's part"))]
    DriverPackages,
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    Vm(TryArc<crate::virtual_guest::vm::Vm>),
    /// Behind the node of a guest's memory, never in a table: its end stops the guest.
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    GuestMemory(TryArc<crate::virtual_guest::vm::Stop>),
}

impl Object {
    pub fn kind(&self) -> Kind {
        match self {
            Object::Endpoint(_) => Kind::Endpoint,
            Object::Notification(_) => Kind::Notification,
            Object::Memory(_) => Kind::Memory,
            Object::Input(_) => Kind::Input,
            Object::PciDevice(_) => Kind::PciDevice,
            Object::InputSource(_) => Kind::InputSource,
            Object::Power(_) => Kind::Power,
            Object::Spawner(_) => Kind::Spawner,
            Object::Process(_) => Kind::Process,
            Object::Console(_) => Kind::Console,
            Object::SystemInfo(_) => Kind::SystemInfo,
            Object::Launcher(_) => Kind::Launcher,
            Object::ConsoleHost(_) => Kind::ConsoleHost,
            Object::NewCode => Kind::NewCode,
            Object::Clock => Kind::Clock,
            Object::Protection => Kind::Protection,
            Object::Swap => Kind::Swap,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::VmCreator => Kind::VmCreator,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::DriverPackages => Kind::DriverPackages,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::Vm(_) | Object::GuestMemory(_) => Kind::Vm,
        }
    }

    /// The object's number, unique per kind for as long as the kernel runs
    /// (for `cap list`; never an address, which would leak the KASLR layout).
    pub fn id(&self) -> u64 {
        match self {
            Object::Endpoint(e) => e.id,
            Object::Notification(n) => n.id,
            Object::Memory(m) => m.id,
            Object::Input(q) => q.id,
            Object::PciDevice(d) => d.id(),
            Object::InputSource(k) => k.id,
            Object::Power(p) => p.id,
            Object::Spawner(s) => s.id,
            Object::Process(p) => p.id,
            Object::Console(t) => t.id,
            Object::SystemInfo(s) => s.id,
            Object::Launcher(l) => l.id,
            Object::ConsoleHost(h) => h.id,
            Object::NewCode | Object::Clock | Object::Protection | Object::Swap => 1,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::VmCreator | Object::DriverPackages => 1,
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::Vm(vm) => vm.id(),
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Object::GuestMemory(stop) => stop.id,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapError {
    /// No such handle in the table (or a stale one).
    InvalidHandle,
    /// The handle lacks the right, or derivation would add rights.
    Denied,
    /// A nonblocking capability operation can be retried.
    Busy,
    /// The capability was revoked.
    Revoked,
    /// Budget, table or depth limit reached, or no kernel memory.
    NoMemory,
    /// Unknown rights or flag bits.
    InvalidArgument,
}

/// What a process is charged with (creator pays).
pub struct Budget {
    used: AtomicU32,
    most: u32,
}

impl Budget {
    pub const fn new(most: u32) -> Budget {
        Budget { used: AtomicU32::new(0), most }
    }

    pub fn used(&self) -> u32 {
        self.used.load(Ordering::Acquire)
    }

    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "below `most`"))]
    fn charge(&self) -> bool {
        let mut u = self.used.load(Ordering::Acquire);
        while u < self.most {
            match self.used.compare_exchange_weak(u, u + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(now) => u = now,
            }
        }
        false
    }

    fn refund(&self) {
        self.used.fetch_sub(1, Ordering::AcqRel);
    }
}

// ---- The arena ----

struct Node {
    /// `None` = free.
    object: Option<Object>,
    rights: u32,
    flags: u32,
    depth: u8,
    /// Bumped on every free: a table entry with an older generation is revoked.
    generation: u32,
    /// Revocations walking below this node right now.
    revoking: u16,
    parent: u32,
    first_child: u32,
    next_sibling: u32,
    prev_sibling: u32,
    charged: Option<TryArc<Budget>>,
    /// Process that created this capability (made the object or derived
    /// it), 0 = the kernel. Kept when it is transferred (`cap list`).
    origin: u64,
    /// The endpoint badge (ADR-0037, ABI 0.39): 0 = none. Set once by
    /// `mint_badge` on a send-only child of an unbadged endpoint capability,
    /// inherited by everything derived below it, never readable by its holder;
    /// `ipc_badge` shows it to the receiver of a call made through it.
    badge: u64,
}

const FREE_NODE: Node = Node {
    object: None,
    rights: 0,
    flags: 0,
    depth: 0,
    generation: 0,
    revoking: 0,
    parent: NONE,
    first_child: NONE,
    next_sibling: NONE,
    prev_sibling: NONE,
    charged: None,
    origin: 0,
    badge: 0,
};

struct Chunk {
    nodes: [Node; CHUNK_NODES],
}

struct Arena {
    chunks: [Option<Box<Chunk>>; MAX_CHUNKS],
    /// Live and retired nodes in each chunk. Here and not in the chunks, so that a search for a free
    /// node reads only a few cache lines.
    used: [u8; MAX_CHUNKS],
    /// First generation for a new chunk in each slot (see "Generations").
    gen_base: [u32; MAX_CHUNKS],
    /// Nodes in use, all chunks.
    live: usize,
    /// Every chunk before this one exists and is full, so that a search does not begin with them.
    full: usize,
}

static ARENA: Mutex<Arena> = Mutex::new(Arena { chunks: [const { None }; MAX_CHUNKS], used: [0; MAX_CHUNKS], gen_base: [0; MAX_CHUNKS], live: 0, full: 0 });

impl Arena {
    fn node(&self, i: u32) -> Option<&Node> {
        let c = self.chunks.get(i as usize / CHUNK_NODES)?.as_ref()?;
        Some(&c.nodes[i as usize % CHUNK_NODES])
    }

    fn node_mut(&mut self, i: u32) -> &mut Node {
        // Only called with indices of live nodes (in an existing chunk).
        &mut self.chunks[i as usize / CHUNK_NODES].as_mut().expect("cap: node in a missing chunk").nodes[i as usize % CHUNK_NODES]
    }

    /// The node behind a table entry, if it still exists with that generation.
    fn get(&self, i: u32, generation: u32) -> Option<&Node> {
        self.node(i).filter(|n| n.object.is_some() && n.generation == generation)
    }

    /// A free slot in an existing chunk, or the index of an empty chunk slot
    /// (`Err`) that a new chunk could fill. Neither if the node is for an
    /// `ordinary` program and only the reserved ones are left.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "both are indices in the arena"))]
    fn free_slot(&self, ordinary: bool) -> Result<u32, Option<usize>> {
        if ordinary && self.live >= MAX_CHUNKS * CHUNK_NODES - RESERVED_NODES {
            return Err(None);
        }
        let mut empty = None;
        for (ci, (c, &used)) in self.chunks.iter().zip(&self.used).enumerate().skip(self.full) {
            match c {
                Some(c) if (used as usize) < CHUNK_NODES => {
                    let si = c.nodes.iter().position(|n| n.object.is_none() && n.generation != RETIRED).expect("cap: chunk count wrong");
                    return Ok((ci * CHUNK_NODES + si) as u32);
                }
                None if empty.is_none() => empty = Some(ci),
                _ => {}
            }
        }
        Err(empty)
    }

    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "no more nodes than the arena has room for"))]
    fn insert(&mut self, i: u32, node: Node) {
        match &node.object {
            Some(Object::Endpoint(e)) => e.holder_added(node.rights),
            Some(Object::Notification(n)) => n.holder_added(node.rights),
            Some(Object::Memory(_) | Object::Input(_) | Object::InputSource(_) | Object::Power(_) | Object::Spawner(_) | Object::Process(_) | Object::Console(_) | Object::SystemInfo(_) | Object::Launcher(_) | Object::ConsoleHost(_) | Object::NewCode | Object::Clock | Object::Protection | Object::Swap) | None => {}
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Some(Object::VmCreator | Object::DriverPackages | Object::Vm(_) | Object::GuestMemory(_)) => {}
            Some(Object::PciDevice(_)) => {}
        }
        let generation = self.node_mut(i).generation;
        *self.node_mut(i) = Node { generation, ..node };
        self.used[i as usize / CHUNK_NODES] += 1;
        self.live += 1;
        while self.used.get(self.full).is_some_and(|&used| used as usize == CHUNK_NODES) {
            self.full += 1;
        }
    }

    fn link_child(&mut self, parent: u32, child: u32) {
        let first = self.node_mut(parent).first_child;
        {
            let c = self.node_mut(child);
            c.parent = parent;
            c.next_sibling = first;
            c.prev_sibling = NONE;
        }
        if first != NONE {
            self.node_mut(first).prev_sibling = child;
        }
        self.node_mut(parent).first_child = child;
    }

    fn unlink(&mut self, i: u32) {
        let (parent, prev, next) = {
            let n = self.node_mut(i);
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        if prev != NONE {
            self.node_mut(prev).next_sibling = next;
        } else if parent != NONE {
            self.node_mut(parent).first_child = next;
        }
        if next != NONE {
            self.node_mut(next).prev_sibling = prev;
        }
        let n = self.node_mut(i);
        n.parent = NONE;
        n.prev_sibling = NONE;
        n.next_sibling = NONE;
    }

    /// Free a node that has no children. Returns what must be dropped
    /// outside the lock (the object, the budget, maybe an empty chunk).
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "the node was counted, and `RETIRED` is the last generation"))]
    fn free_leaf(&mut self, i: u32) -> Freed {
        debug_assert!(self.node_mut(i).first_child == NONE);
        self.unlink(i);
        let n = self.node_mut(i);
        let object = n.object.take();
        let charged = n.charged.take();
        let rights = n.rights;
        let generation = n.generation;
        // Generations only grow; `RETIRED` (reached after 2^32 - 1 uses)
        // keeps the node out of use for good.
        n.generation += 1;
        let retired = n.generation == RETIRED;
        n.rights = 0;
        n.flags = 0;
        n.revoking = 0;
        self.live -= 1;
        let ci = i as usize / CHUNK_NODES;
        if !retired {
            self.used[ci] -= 1;
            self.full = self.full.min(ci);
        }
        // Give an empty chunk back (dropped outside the lock), so the arena
        // only holds memory while capabilities exist. The next chunk in this
        // slot starts above every generation this one handed out.
        let mut give_back = None;
        if self.used[ci] == 0 {
            let chunk = self.chunks[ci].as_ref().expect("cap: chunk");
            let top = chunk.nodes.iter().map(|n| n.generation).max().unwrap_or(0);
            if top < RETIRED - 1 {
                self.gen_base[ci] = top + 1;
                give_back = self.chunks[ci].take();
            }
        }
        Freed { object, rights, charged, node: i, generation, _chunk: give_back }
    }
}

/// Dropped outside the arena lock: the object (its last reference may free
/// it), the refund and an empty chunk.
struct Freed {
    object: Option<Object>,
    rights: u32,
    charged: Option<TryArc<Budget>>,
    /// The node that was freed and its generation then (memory objects cut
    /// the mapping that hung on it, `MemObject::node_gone`).
    node: u32,
    generation: u32,
    _chunk: Option<Box<Chunk>>,
}

impl Drop for Freed {
    fn drop(&mut self) {
        if let Some(b) = self.charged.take() {
            b.refund();
        }
        match &self.object {
            Some(Object::Endpoint(e)) => e.holder_gone(self.rights),
            Some(Object::Notification(n)) => n.holder_gone(self.rights),
            Some(Object::Memory(m)) => m.node_gone(MappingNode { node: self.node, generation: self.generation }),
            Some(Object::Input(_) | Object::InputSource(_) | Object::Power(_) | Object::Spawner(_) | Object::Process(_) | Object::Console(_) | Object::SystemInfo(_) | Object::Launcher(_) | Object::ConsoleHost(_) | Object::NewCode | Object::Clock | Object::Protection | Object::Swap) | None => {}
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Some(Object::GuestMemory(stop)) => stop.now(),
            #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
            Some(Object::VmCreator | Object::DriverPackages | Object::Vm(_)) => {}
            Some(Object::PciDevice(_)) => {}
        }
    }
}

/// The capability node behind one mapping of a memory object. It has no
/// table entry: it is a sibling of the capability the mapping was made
/// with (a child of that one's parent, or a root if it had none), with the
/// rights the mapping uses. So revoking a capability above the one used
/// cuts the mapping (that node is freed with the rest), while closing or
/// revoking below the handle itself does not. Freed by its mapping when
/// the mapping goes away normally (`close_mapping_node`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MappingNode {
    node: u32,
    generation: u32,
}

/// Room for `n` entries, all free.
fn free_entries(n: usize) -> Result<Vec<Entry>, CapError> {
    let mut entries = Vec::new();
    entries.try_reserve_exact(n).map_err(|_| CapError::NoMemory)?;
    entries.resize(n, EMPTY);
    Ok(entries)
}

impl Table {
    /// Make the node for a mapping through `h` (which needs `need`): the
    /// object and the node. Charged to this table's budget like any
    /// capability (creator pays).
    pub fn derive_mapping(&self, h: u32, need: u32) -> Result<(MappingNode, Object), CapError> {
        self.derive_mapping_with(h, need, Ok)
    }

    /// Kernel-only: build a mapping object under the source grant's
    /// revocation parent while checking the source generation at insertion.
    pub(crate) fn derive_mapping_with(
        &self,
        h: u32,
        need: u32,
        build: impl FnOnce(Object) -> Result<Object, CapError>,
    ) -> Result<(MappingNode, Object), CapError> {
        let (e, info, object) = self.lookup(h, need)?;
        if info.flags & flags::ONCE != 0 {
            return Err(CapError::Denied);
        }
        let object = build(object)?;
        loop {
            if !reserve(self.ordinary) {
                return Err(CapError::NoMemory);
            }
            if !self.mappings.charge() {
                release_spare();
                return Err(CapError::NoMemory);
            }
            let mut a = ARENA.lock();
            let Some(n) = a.get(e.node, e.node_gen) else {
                drop(a);
                self.mappings.refund();
                release_spare();
                return Err(CapError::Revoked);
            };
            let (parent, depth) = (n.parent, n.depth);
            if revoking_above(&a, e.node) {
                drop(a);
                self.mappings.refund();
                release_spare();
                return Err(CapError::Revoked);
            }
            let Ok(i) = a.free_slot(self.ordinary) else {
                // Another CPU took the free node `reserve` made: again.
                drop(a);
                self.mappings.refund();
                continue;
            };
            let node = Node { object: Some(object.clone()), rights: need, flags: 0, depth, charged: Some(self.mappings.clone()), origin: self.owner, ..FREE_NODE };
            a.insert(i, node);
            if parent != NONE {
                a.link_child(parent, i);
            }
            let generation = a.node_mut(i).generation;
            return Ok((MappingNode { node: i, generation }, object));
        }
    }
}

/// Is the mapping's node still there (not revoked)?
pub fn mapping_node_alive(m: MappingNode) -> bool {
    ARENA.lock().get(m.node, m.generation).is_some()
}

/// Free a mapping's node (the mapping went away normally). Nothing if it
/// was revoked already.
pub fn close_mapping_node(m: MappingNode) {
    drop(close_node(m.node, m.generation));
}

/// Give back chunks that `reserve` allocated but nobody used (the insert
/// after it failed: no table entry, budget exhausted, revoked parent).
/// Without this an empty chunk stayed for good, since chunks are otherwise
/// freed only when their last node is (DOS-040). A chunk whose nodes are
/// retired is kept, as in `free_leaf`. Dropped outside the lock.
#[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "below `RETIRED`"))]
fn release_spare() {
    loop {
        let chunk = {
            let mut a = ARENA.lock();
            let found = (0..MAX_CHUNKS).find_map(|ci| {
                let c = a.chunks[ci].as_ref().filter(|_| a.used[ci] == 0)?;
                let top = c.nodes.iter().map(|n| n.generation).max().unwrap_or(0);
                (top < RETIRED - 1).then_some((ci, top))
            });
            let Some((ci, top)) = found else { return };
            a.gen_base[ci] = top + 1;
            a.chunks[ci].take()
        };
        drop(chunk);
    }
}

/// Make sure the arena has a free node, allocating a chunk outside the lock
/// if needed. `false` = no memory or the arena is at its maximum, which is lower for an `ordinary` program.
fn reserve(ordinary: bool) -> bool {
    loop {
        match ARENA.lock().free_slot(ordinary) {
            Ok(_) => return true,
            Err(None) => return false,
            Err(Some(_)) => (),
        }
        // Built in place: a chunk is several KiB, too much for the kernel
        // stack (and a copy).
        // SAFETY: every node is written.
        let chunk = unsafe {
            crate::mm::try_box_init(|p: *mut Chunk| {
                let nodes = core::ptr::addr_of_mut!((*p).nodes).cast::<Node>();
                for i in 0..CHUNK_NODES {
                    nodes.add(i).write(FREE_NODE);
                }
            })
        };
        let Some(mut chunk) = chunk else { return false };
        let spare = {
            let mut a = ARENA.lock();
            match a.free_slot(ordinary) {
                Ok(_) => Some(chunk),
                Err(None) => Some(chunk),
                Err(Some(ci)) => {
                    for n in chunk.nodes.iter_mut() {
                        n.generation = a.gen_base[ci];
                    }
                    a.chunks[ci] = Some(chunk);
                    None
                }
            }
        };
        // Dropped outside the lock (another CPU installed one meanwhile).
        drop(spare);
    }
}

// ---- The table ----

enum Retry {
    Again(Node),
    /// The table has no free entry among this many.
    Full(Node, usize),
    Fail(CapError),
}

#[derive(Clone, Copy)]
struct Entry {
    used: bool,
    /// Generation of the slot (high half of the handle).
    slot_gen: u16,
    node: u32,
    node_gen: u32,
}

const EMPTY: Entry = Entry { used: false, slot_gen: 0, node: NONE, node_gen: 0 };

/// A process's capability table.
pub struct Table {
    /// An entry keeps its index when the table grows, so handles stay as they are.
    entries: Mutex<Vec<Entry>>,
    budget: TryArc<Budget>,
    /// The same for its mappings.
    mappings: TryArc<Budget>,
    /// It belongs to an ordinary program, for which some nodes are out of reach.
    ordinary: bool,
    /// The process this table belongs to (0 = the kernel), recorded as the
    /// origin of the capabilities it creates.
    owner: u64,
}

/// One entry of `Table::list` (`cap list`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Listed {
    pub handle: u32,
    /// `None`: revoked (the handle stays until the process closes it).
    pub cap: Option<ListedCap>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ListedCap {
    pub kind: Kind,
    pub object: u64,
    pub rights: u32,
    pub flags: u32,
    pub depth: u8,
    pub origin: u64,
}

/// What `info` reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Info {
    pub kind: Kind,
    pub rights: u32,
    pub flags: u32,
    pub depth: u8,
    /// The endpoint badge, 0 = none (never reported to user space).
    pub badge: u64,
}

fn handle(index: usize, slot_gen: u16) -> u32 {
    ((slot_gen as u32) << 16) | index as u32
}

fn split(h: u32) -> (usize, u16) {
    ((h & 0xFFFF) as usize, (h >> 16) as u16)
}

impl Table {
    /// A new, empty table owned by the kernel, or `NoMemory`.
    #[cfg(feature = "selftest")]
    pub fn new() -> Result<Table, CapError> {
        Self::with_owner(0)
    }

    /// A new, empty table for `owner`, a process of Toren's own or the kernel, or `NoMemory`.
    pub fn with_owner(owner: u64) -> Result<Table, CapError> {
        Self::for_process(owner, Account::Trusted)
    }

    /// A new, empty table for process `owner`, whose memory is for `account`, or `NoMemory`.
    pub fn for_process(owner: u64, account: Account) -> Result<Table, CapError> {
        let entries = Mutex::new(free_entries(FIRST_SLOTS)?);
        let budget = |most| TryArc::new(Budget::new(most)).map_err(|_| CapError::NoMemory);
        let ordinary = account == Account::Apps;
        let (most, mapped) = if ordinary { (BUDGET, MAX_MAPPED) } else { (TRUSTED_BUDGET, TRUSTED_MAPPED) };
        Ok(Table { entries, budget: budget(most)?, mappings: budget(mapped)?, ordinary, owner })
    }

    /// The most nodes that this process may have created at the same time.
    pub fn budget_most(&self) -> u32 {
        self.budget.most
    }

    /// Nodes this process has created that still exist, those of its mappings not counted.
    pub fn budget_used(&self) -> u32 {
        self.budget.used()
    }

    /// The most entries that this table can have.
    fn most_slots(&self) -> usize {
        if self.ordinary { TABLE_SLOTS } else { TRUSTED_SLOTS }
    }

    /// Handles in use (including revoked ones not yet closed).
    #[cfg(feature = "selftest")]
    pub fn handles(&self) -> usize {
        self.entries.lock().iter().filter(|e| e.used).count()
    }

    /// Make the table twice as long if it still has `len` entries, all of them in use.
    /// `NoMemory` if it may not be longer, or there is no memory for that.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "`len` is below `most_slots`"))]
    fn grow(&self, len: usize) -> Result<(), CapError> {
        if len >= self.most_slots() {
            return Err(CapError::NoMemory);
        }
        // Allocated before the lock is taken, and the old one is given back after it.
        let mut new = free_entries(len * 2)?;
        let mut entries = self.entries.lock();
        if entries.len() == len {
            new[..len].copy_from_slice(&entries);
            core::mem::swap(&mut *entries, &mut new);
        }
        drop(entries);
        drop(new);
        Ok(())
    }

    fn entry(entries: &[Entry], h: u32) -> Result<Entry, CapError> {
        let (i, g) = split(h);
        match entries.get(i) {
            Some(e) if i != 0 && e.used && e.node != NONE && e.slot_gen == g => Ok(*e),
            _ => Err(CapError::InvalidHandle),
        }
    }

    fn free_index(entries: &[Entry]) -> Option<usize> {
        (1..entries.len()).find(|&i| !entries[i].used)
    }

    /// Insert a new root capability to `object` (the kernel created the
    /// object, e.g. `endpoint_create`).
    pub fn insert_root(&self, object: Object, rights: u32, flags: u32) -> Result<u32, CapError> {
        if rights & !rights::ALL != 0 || flags & !flags::ALL != 0 {
            return Err(CapError::InvalidArgument);
        }
        let node = Node { object: Some(object), rights, flags, depth: 0, ..FREE_NODE };
        self.insert_node(node, None)
    }

    /// Add `node` (as a child of `parent`, if given) and a table entry for
    /// it, charging this table's budget.
    fn insert_node(&self, mut node: Node, parent: Option<(u32, u32)>) -> Result<u32, CapError> {
        node.charged = Some(self.budget.clone());
        node.origin = self.owner;
        loop {
            match self.try_insert_node(node, parent) {
                // Another CPU took the free node `reserve` made: make another.
                Err(Retry::Again(n)) => node = n,
                Err(Retry::Full(n, len)) => {
                    self.grow(len).inspect_err(|_| release_spare())?;
                    node = n;
                }
                Err(Retry::Fail(e)) => return Err(e),
                Ok(h) => return Ok(h),
            }
        }
    }

    fn try_insert_node(&self, node: Node, parent: Option<(u32, u32)>) -> Result<u32, Retry> {
        let r = self.try_insert_node_once(node, parent);
        if matches!(r, Err(Retry::Fail(_))) {
            release_spare();
        }
        r
    }

    fn try_insert_node_once(&self, node: Node, parent: Option<(u32, u32)>) -> Result<u32, Retry> {
        if !reserve(self.ordinary) {
            return Err(Retry::Fail(CapError::NoMemory));
        }
        let mut entries = self.entries.lock();
        let Some(index) = Self::free_index(&entries) else {
            return Err(Retry::Full(node, entries.len()));
        };
        if !self.budget.charge() {
            return Err(Retry::Fail(CapError::NoMemory));
        }
        let mut a = ARENA.lock();
        if let Some((p, pg)) = parent {
            // The parent may have been revoked or closed since the caller
            // looked; and nothing may be derived below a running revocation.
            if a.get(p, pg).is_none() || revoking_above(&a, p) {
                drop(a);
                self.budget.refund();
                return Err(Retry::Fail(CapError::Revoked));
            }
        }
        let Ok(i) = a.free_slot(self.ordinary) else {
            drop(a);
            self.budget.refund();
            return Err(Retry::Again(node));
        };
        a.insert(i, node);
        if let Some((p, _)) = parent {
            a.link_child(p, i);
        }
        let node_gen = a.node_mut(i).generation;
        drop(a);
        let e = &mut entries[index];
        e.used = true;
        e.node = i;
        e.node_gen = node_gen;
        Ok(handle(index, e.slot_gen))
    }

    /// The live node behind `h`, with the needed rights.
    fn lookup(&self, h: u32, need: u32) -> Result<(Entry, Info, Object), CapError> {
        let entries = self.entries.lock();
        let e = Self::entry(&entries, h)?;
        let a = ARENA.lock();
        let n = a.get(e.node, e.node_gen).ok_or(CapError::Revoked)?;
        if n.rights & need != need {
            return Err(CapError::Denied);
        }
        let object = n.object.clone().expect("cap: live node without object");
        Ok((e, Info { kind: object.kind(), rights: n.rights, flags: n.flags, depth: n.depth, badge: n.badge }, object))
    }

    /// Every handle in the table, in handle order (`cap list`). The list is
    /// allocated before any lock is taken (no allocation under the table or
    /// arena lock); `NoMemory` if that fails.
    pub fn list(&self) -> Result<Vec<Listed>, CapError> {
        let mut out = Vec::new();
        let entries = loop {
            let len = self.entries.lock().len();
            out.try_reserve_exact(len).map_err(|_| CapError::NoMemory)?;
            let entries = self.entries.lock();
            // Otherwise it has grown meanwhile.
            if entries.len() <= out.capacity() {
                break entries;
            }
        };
        let a = ARENA.lock();
        for (i, e) in entries.iter().enumerate() {
            if i == 0 || !e.used || e.node == NONE {
                // Free, or reserved for a transfer that has not arrived.
                continue;
            }
            let cap = a.get(e.node, e.node_gen).map(|n| {
                let object = n.object.as_ref().expect("cap: live node without object");
                ListedCap { kind: object.kind(), object: object.id(), rights: n.rights, flags: n.flags, depth: n.depth, origin: n.origin }
            });
            out.push(Listed { handle: handle(i, e.slot_gen), cap });
        }
        Ok(out)
    }

    pub fn info(&self, h: u32) -> Result<Info, CapError> {
        self.lookup(h, 0).map(|(_, i, _)| i)
    }

    /// The object behind a reusable handle with all of `need`.
    pub fn object(&self, h: u32, need: u32) -> Result<Object, CapError> {
        let (_, info, object) = self.lookup(h, need)?;
        if info.flags & flags::ONCE != 0 {
            return Err(CapError::Denied);
        }
        Ok(object)
    }

    /// Authorize an IPC operation and retire a single-use handle under the
    /// table and arena locks. Its detached node remains live for the duration
    /// of the operation, so the endpoint still counts this sender or receiver.
    pub fn use_endpoint(&self, h: u32, need: u32) -> Result<(TryArc<Endpoint>, Option<Detached>), CapError> {
        self.use_endpoint_badged(h, need).map(|(e, d, _)| (e, d))
    }

    /// `use_endpoint`, also giving the capability's badge (0 = none).
    pub fn use_endpoint_badged(&self, h: u32, need: u32) -> Result<(TryArc<Endpoint>, Option<Detached>, u64), CapError> {
        let mut entries = self.entries.lock();
        let e = Self::entry(&entries, h)?;
        let a = ARENA.lock();
        let node = a.get(e.node, e.node_gen).ok_or(CapError::Revoked)?;
        if node.rights & need != need {
            return Err(CapError::Denied);
        }
        let Some(Object::Endpoint(endpoint)) = &node.object else { return Err(CapError::Denied) };
        let endpoint = endpoint.clone();
        let badge = node.badge;
        let detached = if node.flags & flags::ONCE != 0 {
            let (i, _) = split(h);
            entries[i] = Entry { slot_gen: e.slot_gen.wrapping_add(1), ..EMPTY };
            Some(Detached { node: e.node, node_gen: e.node_gen })
        } else {
            None
        };
        Ok((endpoint, detached, badge))
    }

    /// A child of `h` with `rights` (a subset) and `flags`: `TRANSFERABLE`
    /// may be kept or dropped, and `ONCE` may be added. An already single-use
    /// handle cannot create descendants.
    pub fn derive(&self, h: u32, new_rights: u32, new_flags: u32) -> Result<u32, CapError> {
        self.derive_into(h, new_rights, new_flags, self)
    }

    /// `derive`, with the child's handle in `dest` (charged to `dest`). The
    /// kernel hands a process a child of a capability it keeps, so it can
    /// revoke what it gave (the screen, `display`).
    pub fn derive_into(&self, h: u32, new_rights: u32, new_flags: u32, dest: &Table) -> Result<u32, CapError> {
        self.derive_into_checked(h, new_rights, new_flags, dest, false)
    }

    /// `derive_into` for a process handing one of its own capabilities to
    /// another process (`process_spawn` grants): the source must itself be
    /// `TRANSFERABLE`, checked on the same lookup that derives it (DOS-196).
    /// A check done earlier on the handle is not enough: the handle can be
    /// closed and its slot reused by another capability in between.
    pub fn derive_transfer_into(&self, h: u32, new_rights: u32, new_flags: u32, dest: &Table) -> Result<u32, CapError> {
        self.derive_into_checked(h, new_rights, new_flags, dest, true)
    }

    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "no depth is above `MAX_DEPTH`"))]
    fn derive_into_checked(&self, h: u32, new_rights: u32, new_flags: u32, dest: &Table, transfer: bool) -> Result<u32, CapError> {
        if new_rights & !rights::ALL != 0 || new_flags & !flags::ALL != 0 {
            return Err(CapError::InvalidArgument);
        }
        let (e, info, object) = self.lookup(h, 0)?;
        if transfer && info.flags & flags::TRANSFERABLE == 0 {
            return Err(CapError::Denied);
        }
        if new_rights & !info.rights != 0 {
            return Err(CapError::Denied);
        }
        if new_flags & flags::TRANSFERABLE != 0 && info.flags & flags::TRANSFERABLE == 0 {
            return Err(CapError::Denied);
        }
        if info.flags & flags::ONCE != 0 {
            return Err(CapError::Denied);
        }
        if info.depth + 1 >= MAX_DEPTH {
            return Err(CapError::NoMemory);
        }
        let node = Node { object: Some(object), rights: new_rights, flags: new_flags, depth: info.depth + 1, badge: info.badge, ..FREE_NODE };
        dest.insert_node(node, Some((e.node, e.node_gen)))
    }

    /// A badged child of the endpoint capability `h` (ADR-0037, ABI 0.39):
    /// `h` must be an unbadged endpoint capability with `RECEIVE` (only the
    /// server side mints), `badge` must not be 0, and `new_rights` a subset
    /// of `h`'s without `RECEIVE` (a badge names a client, never a server).
    /// Flags as for `derive`. The child is in the derivation tree below `h`,
    /// so revoking `h` (or anything above it) reaches it.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "no depth is above `MAX_DEPTH`"))]
    pub fn mint_badge(&self, h: u32, new_rights: u32, new_flags: u32, badge: u64) -> Result<u32, CapError> {
        if new_rights & !rights::ALL != 0 || new_flags & !flags::ALL != 0 || badge == 0 || new_rights & rights::RECEIVE != 0 {
            return Err(CapError::InvalidArgument);
        }
        let (e, info, object) = self.lookup(h, rights::RECEIVE)?;
        if info.kind != Kind::Endpoint || info.badge != 0 {
            return Err(CapError::Denied);
        }
        if new_rights & !info.rights != 0 {
            return Err(CapError::Denied);
        }
        if new_flags & flags::TRANSFERABLE != 0 && info.flags & flags::TRANSFERABLE == 0 {
            return Err(CapError::Denied);
        }
        if info.flags & flags::ONCE != 0 {
            return Err(CapError::Denied);
        }
        if info.depth + 1 >= MAX_DEPTH {
            return Err(CapError::NoMemory);
        }
        let node = Node { object: Some(object), rights: new_rights, flags: new_flags, depth: info.depth + 1, badge, ..FREE_NODE };
        self.insert_node(node, Some((e.node, e.node_gen)))
    }

    /// Free every descendant of `h` (not `h` itself). Requires `REVOKE`.
    /// Returns the number freed. When it returns, none of them works (I5).
    pub fn revoke(&self, h: u32) -> Result<usize, CapError> {
        let (e, _, _) = self.lookup(h, rights::REVOKE)?;
        Ok(revoke_below(e.node, e.node_gen))
    }

    /// Release the handle. The node is freed (if it was not revoked); its
    /// children move up to its parent.
    pub fn close(&self, h: u32) -> Result<(), CapError> {
        let mut entries = self.entries.lock();
        let e = Self::entry(&entries, h)?;
        let (i, _) = split(h);
        let freed = close_node(e.node, e.node_gen);
        let slot = &mut entries[i];
        *slot = Entry { slot_gen: slot.slot_gen.wrapping_add(1), ..EMPTY };
        drop(entries);
        drop(freed);
        Ok(())
    }

    /// Take free entries for capabilities that will arrive (IPC), so that
    /// receiving cannot fail for want of a table slot after a message was
    /// taken. Reserved entries are not handles; unused ones are given back
    /// when the `Reservation` is dropped.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "at most `MAX_TRANSFER`"))]
    pub fn reserve(&self, n: usize) -> Result<Reservation<'_>, CapError> {
        let mut r = Reservation { table: self, slots: [0; MAX_TRANSFER], n: 0 };
        loop {
            let len = {
                let mut entries = self.entries.lock();
                for (i, e) in entries.iter_mut().enumerate().skip(1) {
                    if r.n == n.min(MAX_TRANSFER) {
                        break;
                    }
                    if !e.used {
                        e.used = true;
                        e.node = NONE;
                        r.slots[r.n] = i;
                        r.n += 1;
                    }
                }
                entries.len()
            };
            if r.n == n.min(MAX_TRANSFER) {
                return Ok(r);
            }
            self.grow(len)?;
        }
    }

    /// Take the capabilities `handles` out of the table for a message
    /// (a move: the entries go away, the nodes stay). All or nothing: each
    /// must exist, be live and be `TRANSFERABLE` (I4), and no handle may be
    /// given twice.
    pub fn detach(&self, handles: &[u32]) -> Result<[Option<Detached>; MAX_TRANSFER], CapError> {
        self.detach_inner(handles, true)
    }

    /// Hand off kernel-issued grants without making them transferable by
    /// the receiving process. Only kernel-owned tables support this path.
    pub(crate) fn detach_kernel_grants(&self, handles: &[u32]) -> Result<[Option<Detached>; MAX_TRANSFER], CapError> {
        if self.owner != 0 {
            return Err(CapError::Denied);
        }
        self.detach_inner(handles, false)
    }

    fn detach_inner(&self, handles: &[u32], require_transferable: bool) -> Result<[Option<Detached>; MAX_TRANSFER], CapError> {
        if handles.len() > MAX_TRANSFER {
            return Err(CapError::InvalidArgument);
        }
        let mut out: [Option<Detached>; MAX_TRANSFER] = [const { None }; MAX_TRANSFER];
        let mut entries = self.entries.lock();
        {
            let a = ARENA.lock();
            for (k, &h) in handles.iter().enumerate() {
                if handles[..k].contains(&h) {
                    return Err(CapError::InvalidArgument);
                }
                let e = Self::entry(&entries, h)?;
                let n = a.get(e.node, e.node_gen).ok_or(CapError::Revoked)?;
                if require_transferable && n.flags & flags::TRANSFERABLE == 0 {
                    return Err(CapError::Denied);
                }
            }
        }
        for (k, &h) in handles.iter().enumerate() {
            let (i, _) = split(h);
            let e = entries[i];
            out[k] = Some(Detached { node: e.node, node_gen: e.node_gen });
            entries[i] = Entry { slot_gen: e.slot_gen.wrapping_add(1), ..EMPTY };
        }
        Ok(out)
    }

    /// Close every handle (the process is ending).
    pub fn close_all(&self) {
        for i in 1..TRUSTED_SLOTS {
            let h = {
                let entries = self.entries.lock();
                let Some(e) = entries.get(i) else { break };
                if !e.used {
                    continue;
                }
                handle(i, e.slot_gen)
            };
            let _ = self.close(h);
        }
    }
}

impl Drop for Table {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// Capabilities in one IPC message, at most.
pub const MAX_TRANSFER: usize = 4;

/// A capability taken out of a table for transfer or an in-flight IPC
/// operation. Its node stays in the tree and remains subject to revocation.
/// Dropping it closes the node like a handle.
pub struct Detached {
    node: u32,
    node_gen: u32,
}

impl Drop for Detached {
    fn drop(&mut self) {
        drop(close_node(self.node, self.node_gen));
    }
}

/// Table entries set aside by `Table::reserve`.
pub struct Reservation<'a> {
    table: &'a Table,
    slots: [usize; MAX_TRANSFER],
    n: usize,
}

impl Reservation<'_> {
    /// Put the arriving capabilities into the reserved entries, in order;
    /// returns their handles (0 where none arrived). The reservation must
    /// have room for all of them.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "at most `n`"))]
    pub fn attach(mut self, caps: [Option<Detached>; MAX_TRANSFER]) -> ([u32; MAX_TRANSFER], usize) {
        let mut out = [0u32; MAX_TRANSFER];
        let mut count = 0;
        let mut entries = self.table.entries.lock();
        for d in caps.into_iter().flatten() {
            assert!(count < self.n, "cap: reservation too small");
            let i = self.slots[count];
            let e = &mut entries[i];
            e.node = d.node;
            e.node_gen = d.node_gen;
            // The node now belongs to this entry.
            core::mem::forget(d);
            out[count] = handle(i, e.slot_gen);
            count += 1;
        }
        // Used entries are no longer reserved.
        self.slots.copy_within(count.., 0);
        self.n -= count;
        drop(entries);
        (out, count)
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut entries = self.table.entries.lock();
        for &i in &self.slots[..self.n] {
            entries[i] = Entry { slot_gen: entries[i].slot_gen.wrapping_add(1), ..EMPTY };
        }
    }
}

/// Is `i` or one of its ancestors being revoked?
fn revoking_above(a: &Arena, mut i: u32) -> bool {
    // At most MAX_DEPTH steps: depth only grows by one per derivation.
    for _ in 0..=MAX_DEPTH as usize {
        let Some(n) = a.node(i) else { return false };
        if n.revoking > 0 {
            return true;
        }
        if n.parent == NONE {
            return false;
        }
        i = n.parent;
    }
    false
}

/// Free node `i` (if it still has generation `g`), moving its children up
/// to its parent.
fn close_node(i: u32, g: u32) -> Option<Freed> {
    let mut a = ARENA.lock();
    a.get(i, g)?;
    let parent = a.node_mut(i).parent;
    let mut c = a.node_mut(i).first_child;
    a.node_mut(i).first_child = NONE;
    while c != NONE {
        let next = a.node_mut(c).next_sibling;
        a.node_mut(c).parent = NONE;
        a.node_mut(c).prev_sibling = NONE;
        a.node_mut(c).next_sibling = NONE;
        if parent != NONE {
            a.link_child(parent, c);
        }
        c = next;
    }
    Some(a.free_leaf(i))
}

/// Free all descendants of node `i` (generation `g`), in batches.
#[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "counts nodes, and threads that are here"))]
fn revoke_below(i: u32, g: u32) -> usize {
    {
        let mut a = ARENA.lock();
        if a.get(i, g).is_none() {
            return 0;
        }
        a.node_mut(i).revoking += 1;
    }
    let mut total = 0;
    // One buffer for all batches (moving it would double the stack use).
    let mut freed: [Option<Freed>; REVOKE_BATCH] = [const { None }; REVOKE_BATCH];
    loop {
        let mut n = 0;
        let done = {
            let mut a = ARENA.lock();
            if a.get(i, g).is_none() {
                // Closed meanwhile: its children moved up and are no longer
                // below it. Nothing more to do.
                true
            } else {
                while n < REVOKE_BATCH {
                    let first = a.node_mut(i).first_child;
                    if first == NONE {
                        break;
                    }
                    // Down to a leaf (at most MAX_DEPTH steps), free it.
                    let mut leaf = first;
                    loop {
                        let c = a.node_mut(leaf).first_child;
                        if c == NONE {
                            break;
                        }
                        leaf = c;
                    }
                    freed[n] = Some(a.free_leaf(leaf));
                    n += 1;
                }
                let finished = a.node_mut(i).first_child == NONE;
                if finished {
                    a.node_mut(i).revoking -= 1;
                }
                finished
            }
        };
        total += n;
        // Objects, budgets and empty chunks are released outside the lock.
        for f in freed.iter_mut() {
            drop(f.take());
        }
        if done {
            return total;
        }
        // Let interrupts and other CPUs in between batches.
        core::hint::spin_loop();
    }
}

/// Nodes in the arena right now (all processes).
#[cfg(feature = "selftest")]
pub fn live_nodes() -> usize {
    ARENA.lock().live
}

/// Chunks allocated right now.
#[cfg(feature = "selftest")]
pub fn chunks() -> usize {
    ARENA.lock().chunks.iter().filter(|c| c.is_some()).count()
}

// ---- Self-tests ----

#[cfg(feature = "selftest")]
fn endpoint_root(t: &Table, r: u32, f: u32) -> Result<u32, CapError> {
    let e = Endpoint::create().ok_or(()).map_err(|_| CapError::NoMemory)?;
    t.insert_root(Object::Endpoint(e), r, f)
}

#[cfg(feature = "selftest")]
fn endpoint_id(t: &Table, h: u32) -> Option<u64> {
    match t.object(h, 0).ok()? {
        Object::Endpoint(e) => Some(e.id),
        Object::Notification(_) | Object::Memory(_) | Object::Input(_) | Object::InputSource(_) | Object::Power(_) | Object::Spawner(_) | Object::Process(_) | Object::Console(_) | Object::SystemInfo(_) | Object::Launcher(_) | Object::ConsoleHost(_) | Object::NewCode | Object::Clock | Object::Protection | Object::Swap => None,
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        Object::VmCreator | Object::DriverPackages | Object::Vm(_) | Object::GuestMemory(_) => None,
        Object::PciDevice(_) => None,
    }
}

/// The rules of ADR-0023 from inside the kernel: rights only shrink, flags
/// only restrict, unknown bits and stale handles are refused, revocation
/// reaches every descendant and only those, close moves children up, the
/// depth limit and the budget hold and one table's budget never limits
/// another, and everything is given back (nodes, endpoints, chunks).
#[cfg(feature = "selftest")]
pub fn test_caps() -> bool {
    use rights::*;
    let base = (live_nodes(), live_endpoints(), chunks());
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        if !good {
            crate::test::line(format_args!("caps fail={}", what));
            ok = false;
        }
    };
    {
        let Ok(t) = Table::for_process(0, Account::Apps) else { return false };
        let all = SEND | RECEIVE | GRANT | REVOKE;
        let Ok(e) = endpoint_root(&t, all, flags::TRANSFERABLE) else { return false };
        // Rights and flags.
        check("add_right", t.derive(e, SEND | READ, 0) == Err(CapError::Denied));
        check("unknown_right", t.derive(e, 1 << 8, 0) == Err(CapError::InvalidArgument));
        check("unknown_flag", t.derive(e, SEND, 1 << 2) == Err(CapError::InvalidArgument));
        let c1 = t.derive(e, SEND, 0);
        check("derive", c1.is_ok());
        let c1 = c1.unwrap_or(0);
        check("info", t.info(c1) == Ok(Info { kind: Kind::Endpoint, rights: SEND, flags: 0, depth: 1, badge: 0 }));
        check("same_object", endpoint_id(&t, c1).is_some() && endpoint_id(&t, c1) == endpoint_id(&t, e));
        check("add_transferable", t.derive(c1, SEND, flags::TRANSFERABLE) == Err(CapError::Denied));
        let c2 = t.derive(c1, SEND, flags::ONCE).unwrap_or(0);
        check("drop_once", t.derive(c2, SEND, 0) == Err(CapError::Denied));
        check("duplicate_once", t.derive(c2, SEND, flags::ONCE) == Err(CapError::Denied));
        check("object_rights", t.object(c1, RECEIVE).is_err());
        let Ok(single) = endpoint_root(&t, SEND, flags::ONCE) else { return false };
        let Ok((endpoint, admitted)) = t.use_endpoint(single, SEND) else { return false };
        check("once_handle_retired", t.info(single) == Err(CapError::InvalidHandle));
        check("once_holder_live", admitted.is_some() && endpoint.senders() == 1);
        drop(admitted);
        check("once_holder_released", endpoint.senders() == 0);
        // Handles.
        check("handle_0", t.info(0) == Err(CapError::InvalidHandle));
        check("handle_max", t.info(u32::MAX) == Err(CapError::InvalidHandle));
        check("handle_gen", t.info(c1 ^ 0x1_0000) == Err(CapError::InvalidHandle));
        // Revocation: needs REVOKE, frees the descendants only.
        check("revoke_denied", t.revoke(c1) == Err(CapError::Denied));
        check("revoke_count", t.revoke(e) == Ok(2));
        check("revoked", t.info(c1) == Err(CapError::Revoked) && t.info(c2) == Err(CapError::Revoked));
        check("revoked_derive", t.derive(c1, SEND, 0) == Err(CapError::Revoked));
        check("root_alive", t.info(e).is_ok());
        // A new node in the freed slot (same chunk) is not reachable through
        // the stale entries.
        let fresh = t.derive(e, SEND, 0).unwrap_or(0);
        check("reuse_stale", t.info(fresh).is_ok() && t.info(c1) == Err(CapError::Revoked) && t.info(c2) == Err(CapError::Revoked));
        let _ = t.close(fresh);
        // Nothing can be derived below a node while it is being revoked
        // (between batches the walk releases the lock).
        {
            let a = t.derive(e, SEND | REVOKE, 0).unwrap_or(0);
            let b = t.derive(a, SEND, 0).unwrap_or(0);
            let node = t.entries.lock()[split(a).0].node;
            ARENA.lock().node_mut(node).revoking += 1;
            check("revoking_below", t.derive(b, SEND, 0) == Err(CapError::Revoked) && t.derive(a, SEND, 0) == Err(CapError::Revoked));
            check("revoking_beside", t.derive(e, SEND, 0).map(|h| t.close(h)) == Ok(Ok(())));
            ARENA.lock().node_mut(node).revoking -= 1;
            check("revoking_done", t.derive(b, SEND, 0).map(|h| t.close(h)) == Ok(Ok(())));
            let _ = t.close(b);
            let _ = t.close(a);
        }
        check("close_revoked", t.close(c1).is_ok() && t.close(c2).is_ok());
        check("closed_stale", t.info(c1) == Err(CapError::InvalidHandle) && t.close(c1) == Err(CapError::InvalidHandle));
        // Close moves the children up: they stay under e's revocation.
        let a = t.derive(e, SEND | REVOKE, 0).unwrap_or(0);
        let b = t.derive(a, SEND, 0).unwrap_or(0);
        check("close_middle", t.close(a).is_ok() && t.info(b).is_ok());
        check("reparented", t.revoke(e) == Ok(1) && t.info(b) == Err(CapError::Revoked));
        let _ = t.close(b);
        // Depth: MAX_DEPTH nodes in a chain, then NoMemory.
        let mut h = e;
        let mut n = 0;
        while let Ok(c) = t.derive(h, all, 0) {
            h = c;
            n += 1;
        }
        check("depth", n == MAX_DEPTH as usize - 1 && t.derive(h, all, 0) == Err(CapError::NoMemory));
        check("depth_revoke", t.revoke(e) == Ok(n));
        // Close the (revoked) chain handles.
        let len = t.entries.lock().len();
        for i in 1..len {
            let g = t.entries.lock()[i];
            if g.used && handle(i, g.slot_gen) != e {
                let _ = t.close(handle(i, g.slot_gen));
            }
        }
        check("chain_closed", t.handles() == 1 && t.budget_used() == 1);
        // A wide tree, more than one revocation batch and one chunk.
        let mut wide = 0;
        for i in 0..200u32 {
            let parent = if i % 3 == 0 { e } else { h };
            match t.derive(parent, SEND | REVOKE, 0) {
                Ok(c) => {
                    h = c;
                    wide += 1;
                }
                Err(_) => break,
            }
        }
        check("wide", wide == 200 && t.budget_used() == 201);
        check("wide_revoke", t.revoke(e) == Ok(200) && t.budget_used() == 1);
        // A second table: own budget, unaffected by a full first one.
        let Ok(t2) = Table::new() else { return false };
        let len = t.entries.lock().len();
        for i in 1..len {
            let g = t.entries.lock()[i];
            if g.used && handle(i, g.slot_gen) != e {
                let _ = t.close(handle(i, g.slot_gen));
            }
        }
        // The table grows, and what is in it stays where it was, also what waits for a transfer.
        let len = || t.entries.lock().len();
        let early = t.derive(e, SEND, 0);
        let mut made = 1 + u32::from(early.is_ok());
        while t.handles() < FIRST_SLOTS - 3 && endpoint_root(&t, SEND, 0).is_ok() {
            made += 1;
        }
        check("table_first", len() == FIRST_SLOTS && t.handles() == FIRST_SLOTS - 3);
        let theirs = t.derive_into(e, SEND, flags::TRANSFERABLE, &t2);
        let arrives = theirs.and_then(|h| t2.detach(&[h])).ok().and_then(|[cap, ..]| cap);
        match (t.reserve(4), arrives) {
            (Ok(room), Some(cap)) => {
                check("table_grown", len() == 2 * FIRST_SLOTS && t.handles() == FIRST_SLOTS + 1);
                let (got, n) = room.attach([Some(cap), None, None, None]);
                check("table_arrived", n == 1 && t.info(got[0]).is_ok() && t.close(got[0]).is_ok());
            }
            _ => check("table_grown", false),
        }
        check("table_kept", early.is_ok_and(|h| t.info(h).is_ok_and(|i| i.depth == 1)) && t.info(e).is_ok());
        check("table_again", t.grow(FIRST_SLOTS).is_ok() && len() == 2 * FIRST_SLOTS);
        while endpoint_root(&t, SEND, 0).is_ok() {
            made += 1;
        }
        check("table_most", len() == TABLE_SLOTS && t.grow(TABLE_SLOTS) == Err(CapError::NoMemory));
        // One of Toren's own goes on (`t2`), up to what a handle can name.
        check("table_trusted", (FIRST_SLOTS..=TABLE_SLOTS).step_by(FIRST_SLOTS).filter(|len| len.is_power_of_two()).all(|len| t2.grow(len).is_ok()));
        check("table_trusted_len", t2.entries.lock().len() == 2 * TABLE_SLOTS && t2.budget.most == TRUSTED_BUDGET && t2.grow(TRUSTED_SLOTS) == Err(CapError::NoMemory));
        check("table_list", t.list().is_ok_and(|l| l.len() == made as usize));
        check("budget_full", made == BUDGET && endpoint_root(&t, SEND, 0) == Err(CapError::NoMemory));
        check("budget_other", endpoint_root(&t2, SEND, 0).is_ok() && t2.budget_used() == 1);
        // DOS-040: with every chunk full, a refused insert makes `reserve`
        // allocate a chunk; it must not stay behind empty.
        while live_nodes() % CHUNK_NODES != 0 && endpoint_root(&t2, SEND, 0).is_ok() {}
        let full = chunks();
        check("spare_full", live_nodes() == full * CHUNK_NODES);
        check("spare_refused", endpoint_root(&t, SEND, 0) == Err(CapError::NoMemory) && chunks() == full);
        // Generations: a stale entry never matches a reused node, also after
        // its chunk was given back and a new one took the slot.
        let (node, old_gen) = {
            let x = t.entries.lock()[split(e).0];
            (x.node, x.node_gen)
        };
        drop(t2);
        drop(t);
        check("chunks_back", chunks() == base.2);
        let Ok(t3) = Table::new() else { return false };
        let mut reused = false;
        for _ in 0..BUDGET {
            if endpoint_root(&t3, SEND, 0).is_err() {
                break;
            }
            let a = ARENA.lock();
            if let Some(n) = a.node(node)
                && n.object.is_some()
            {
                reused = true;
                check("stale_gen", n.generation > old_gen && a.get(node, old_gen).is_none());
                break;
            }
        }
        check("node_reused", reused);
    }
    check("leaks", (live_nodes(), live_endpoints(), chunks()) == base);
    ok
}

/// Derivation from several CPUs while the root is revoked over and over:
/// no lost or doubled node (counts and budgets add up), no deadlock.
/// `cap list` (0.5 step 4): what `Table::list` reports is exactly the table:
/// kind, object number, rights, flags, depth and origin, also after a
/// transfer (origin kept), a revocation (shown as revoked) and for a
/// reservation in progress (not shown).
#[cfg(feature = "selftest")]
pub fn test_cap_list() -> bool {
    let mut ok = true;
    {
        let (Ok(a), Ok(b)) = (Table::with_owner(42), Table::with_owner(7)) else { return false };
        let (Some(e), Some(n)) = (Endpoint::create(), crate::ipc::Notification::create()) else { return false };
        let (eid, nid) = (e.id, n.id);
        let all = rights::SEND | rights::RECEIVE | rights::GRANT | rights::REVOKE;
        let Ok(root) = a.insert_root(Object::Endpoint(e), all, flags::TRANSFERABLE) else { return false };
        let Ok(child) = a.derive(root, rights::SEND, flags::TRANSFERABLE) else { return false };
        let Ok(note) = b.insert_root(Object::Notification(n), rights::SEND, 0) else { return false };
        let cap = |kind, object, rights, flags, depth, origin| Some(ListedCap { kind, object, rights, flags, depth, origin });
        ok &= a.list() == Ok(alloc::vec![
            Listed { handle: root, cap: cap(Kind::Endpoint, eid, all, flags::TRANSFERABLE, 0, 42) },
            Listed { handle: child, cap: cap(Kind::Endpoint, eid, rights::SEND, flags::TRANSFERABLE, 1, 42) },
        ]);
        ok &= b.list() == Ok(alloc::vec![Listed { handle: note, cap: cap(Kind::Notification, nid, rights::SEND, 0, 0, 7) }]);
        // A reservation in progress is not a capability yet.
        let Ok(slots) = b.reserve(1) else { return false };
        ok &= b.list().map(|l| l.len()) == Ok(1);
        // Moved to `b`: the origin stays the process that derived it.
        let Ok(caps) = a.detach(&[child]) else { return false };
        let (handles, moved) = slots.attach(caps);
        ok &= moved == 1;
        let listed_b = b.list();
        ok &= listed_b.as_ref().map(|l| l.len()) == Ok(2);
        ok &= listed_b.as_ref().ok().and_then(|l| l.iter().find(|x| x.handle == handles[0]).copied())
            == Some(Listed { handle: handles[0], cap: cap(Kind::Endpoint, eid, rights::SEND, flags::TRANSFERABLE, 1, 42) });
        ok &= a.list().map(|l| l.len()) == Ok(1);
        // Revoked: still listed (the handle exists until closed), as revoked.
        ok &= a.revoke(root) == Ok(1);
        ok &= b.list().ok().and_then(|l| l.iter().find(|x| x.handle == handles[0]).copied()) == Some(Listed { handle: handles[0], cap: None });
        ok &= b.close(handles[0]).is_ok() && b.list().map(|l| l.len()) == Ok(1);
        // Object numbers are small counters, never addresses (KASLR).
        ok &= eid < 1 << 32 && nid < 1 << 32;
        a.close_all();
        b.close_all();
        ok &= a.list() == Ok(alloc::vec![]) && b.list() == Ok(alloc::vec![]);
    }
    ok
}

#[cfg(feature = "selftest")]
pub fn test_caps_smp() -> bool {
    use alloc::vec::Vec;
    use core::sync::atomic::AtomicBool;
    let threads = crate::sched::list().len();
    let base = (live_nodes(), live_endpoints());
    let Ok(t) = Table::new() else { return false };
    let Ok(t) = crate::mm::tryarc::TryArc::new(t) else { return false };
    let Ok(e) = endpoint_root(&t, rights::SEND | rights::REVOKE, 0) else { return false };
    static STOP: AtomicBool = AtomicBool::new(false);
    STOP.store(false, Ordering::Release);
    // At least two workers, also on one core (then preemption interleaves).
    let online = crate::arch::smp::online_count().max(1);
    let mut spawned = Vec::new();
    for worker in 0..online.clamp(2, 8) {
        let cpu = worker % online;
        let t = t.clone();
        // Each worker derives, derives below that, and closes, until told
        // to stop; revoked handles are closed too.
        let r = crate::sched::spawn_on(cpu, "caps-smp", move || {
            while !STOP.load(Ordering::Acquire) {
                if let Ok(c) = t.derive(e, rights::SEND | rights::REVOKE, 0) {
                    let d = t.derive(c, rights::SEND, 0);
                    if worker % 2 == 0 {
                        let _ = t.close(c);
                    }
                    if let Ok(d) = d {
                        let _ = t.close(d);
                    }
                    if worker % 2 == 1 {
                        let _ = t.close(c);
                    }
                }
                core::hint::spin_loop();
            }
        });
        spawned.push(r.is_ok());
    }
    let mut revoked = 0;
    let deadline = crate::sched::deadline_after_ms(300);
    while crate::time::ticks() < deadline {
        revoked += t.revoke(e).unwrap_or(0);
        crate::sched::yield_now();
    }
    STOP.store(true, Ordering::Release);
    let joined = crate::sched::wait_threads(threads, 5000);
    let rest = t.revoke(e);
    let good = joined && spawned.iter().all(|&s| s) && rest.is_ok() && t.budget_used() == 1 && t.handles() == 1;
    if !good {
        crate::test::line(format_args!("caps_smp joined={} rest={:?} used={} handles={} revoked={}", joined, rest, t.budget_used(), t.handles(), revoked));
    }
    drop(t);
    good && (live_nodes(), live_endpoints()) == base
}
