// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the programs of one test share: a [`Group`], the console, and the threads of this program that run
//! them. On Toren the group is in a service; here it is behind one lock.

use super::card::TestCard;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Cursor, Read};
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use toren_linux::ram::{OpenFiles, Tree};
use toren_linux::shared::ring::{WORDS, Words};
use toren_linux::shared::{Channel, Direct, Group, HasOpenFiles, Member, Memory, is_in_memory};
use toren_linux::{
    Entry, FastClock, Files, HostError, Kind, Lock, LockOwner, Metadata, Node, OpenFile, OpenState,
    Opened, Pipe, ProcessorCounter, Stream,
};

/// The number of the first program.
pub const PID: u32 = 42;
/// A test that waits longer than this has a program that nobody wakes.
const TOO_LONG: Duration = Duration::from_secs(60);

pub struct State {
    pub group: Group<MappedFiles, MemoryFile>,
    pub input: Cursor<Vec<u8>>,
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
    pub threads: Vec<JoinHandle<()>>,
    /// The Linux process for each of the group's, while it exists.
    processes: BTreeMap<u32, i32>,
    /// These of the group's processes got a signal, and have not looked for it since.
    signalled: BTreeSet<u32>,
    /// The same for those that others woke without the group.
    woken: BTreeSet<u32>,
}

pub struct World {
    state: Mutex<State>,
    changed: Condvar,
    started: Instant,
}

/// One process's access to the [`World`], and its number in the group.
#[derive(Clone)]
pub struct Shared {
    world: Arc<World>,
    process: u32,
}

impl Channel for Shared {
    fn call(&mut self, request: &[u8], answer: &mut Vec<u8>) {
        let mut state = self.state();
        *answer = state
            .group
            .call(self.process, request)
            .expect("the library asks only for what is its own");
        state.after_change(&self.world);
    }

    type Asking = ();

    fn start(&mut self, _: Vec<u8>, _: Vec<u8>) {
        unreachable!("this host asks everything with its lock");
    }

    fn finish(&mut self) -> (Vec<u8>, Vec<u8>) {
        unreachable!("this host asks everything with its lock");
    }

    type Direct = SharedRing;

    fn join(&mut self, pipe: Pipe) -> Option<SharedRing> {
        let mut state = self.state();
        let (words, other) = state.group.join(self.process, pipe).ok()?;
        let words = words.clone();
        state.after_change(&self.world);
        let world = self.world.clone();
        let other = other.map(|process| Shared { world, process });
        Some(SharedRing { words, other })
    }
}

/// The memory of a pipe between two processes, which are threads here.
#[derive(Clone)]
pub struct RingWords(Arc<[AtomicU64; WORDS]>);

impl Words for RingWords {
    fn words(&self) -> &[AtomicU64; WORDS] {
        &self.0
    }
}

pub struct SharedRing {
    words: RingWords,
    /// The process at the other end, if that is another one.
    other: Option<Shared>,
}

impl Words for SharedRing {
    fn words(&self) -> &[AtomicU64; WORDS] {
        self.words.words()
    }
}

impl Direct for SharedRing {
    fn wake(&self) {
        if let Some(other) = &self.other {
            other.state().woken.insert(other.process);
            other.world.changed.notify_all();
        }
    }

    fn leave(self) {}
}

impl State {
    fn sleeps(&self, process: u32) -> bool {
        let is_woken = self.signalled.contains(&process) || self.woken.contains(&process);
        self.group.sleeps(process) && !is_woken
    }

    /// Wake those who wait, and interrupt the programs that got a signal.
    fn after_change(&mut self, world: &World) {
        let signalled = self.group.signalled();
        let is_news = !signalled.is_empty();
        for process in signalled {
            self.signalled.insert(process);
            if let Some(process) = self.processes.get(&process) {
                // SAFETY: takes plain numbers. The process is there: its thread removes it first.
                assert_eq!(unsafe { libc::kill(*process, libc::SIGSTOP) }, 0);
            }
        }
        // The group does not say again whom it has woken.
        let woken = self.group.woken();
        if is_news | !woken.is_empty() {
            self.woken.extend(woken);
            world.changed.notify_all();
        }
    }
}

impl Shared {
    /// A world with one program.
    pub fn new(input: &[u8], tree: Tree, user: u32) -> Shared {
        let files = MappedFiles {
            tree,
            pages: BTreeMap::new(),
        };
        let mut group = Group::new(files, PID, user);
        group.set_clock(|| {
            std::time::UNIX_EPOCH
                .elapsed()
                .unwrap_or_default()
                .as_nanos() as u64
        });
        let state = State {
            group,
            input: Cursor::new(input.to_vec()),
            output: Vec::new(),
            errors: Vec::new(),
            threads: Vec::new(),
            processes: BTreeMap::new(),
            signalled: BTreeSet::new(),
            woken: BTreeSet::new(),
        };
        let world = World {
            state: Mutex::new(state),
            changed: Condvar::new(),
            started: Instant::now(),
        };
        Shared {
            world: Arc::new(world),
            process: 0,
        }
    }

    /// Its programs find a graphics card.
    pub fn add_card(&self) {
        let card = TestCard(Arc::downgrade(&self.world));
        self.state().group.set_graphics(Box::new(card));
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.world
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn time(&self) -> u64 {
        match fast_clock() {
            // What the programs compute themselves.
            Some(FastClock { counter, .. }) => {
                let counted = processor_counter().saturating_sub(counter.at_zero);
                (u128::from(counted) * 1_000_000_000 / u128::from(counter.rate)) as u64
            }
            None => self.world.started.elapsed().as_nanos() as u64,
        }
    }

    /// Whether programs may change the file in their memory.
    pub fn may_change(&self, file: Node) -> bool {
        is_in_memory(file) || self.state().group.files().pages.contains_key(&file)
    }

    /// What a program maps when it maps `len` bytes of a file from `offset`: files of this system, where in
    /// them, and how many bytes.
    pub fn pages(
        &self,
        file: Node,
        offset: u64,
        len: u64,
        writable: bool,
    ) -> Result<Vec<(Arc<File>, u64, u64)>, HostError> {
        let mut state = self.state();
        if !is_in_memory(file) {
            return Ok(vec![(state.group.files().pages(file)?, offset, len)]);
        }
        let (mut at, end) = (offset, offset + len);
        let mut parts = Vec::new();
        while at < end {
            let group = &mut state.group;
            let (start, size, memory) =
                group.map_memory(self.process, file, at, end - at, writable)?;
            let next = end.min(start + size);
            parts.push((memory.0.clone(), at - start, next - at));
            at = next;
        }
        Ok(parts)
    }

    /// Access for another program, in another process of the group.
    pub fn process(&self, process: u32, pid: u32) -> Member<Shared> {
        let world = self.world.clone();
        Member::new(Shared { world, process }, pid)
    }

    /// From now on, signals from others interrupt this Linux process.
    pub fn runs_as(&self, process: i32) {
        self.state().processes.insert(self.process, process);
    }

    /// The Linux process is gone, and gave everything back before.
    pub fn ended(&self) {
        let mut state = self.state();
        assert_eq!(state.group.holds(self.process), 0);
        state.processes.remove(&self.process);
        state.signalled.remove(&self.process);
        state.woken.remove(&self.process);
        state.group.process_ended(self.process);
        state.after_change(&self.world);
    }

    pub fn write_console(&self, stream: Stream, data: &[u8]) {
        let mut state = self.state();
        match stream {
            Stream::Output => state.output.extend_from_slice(data),
            Stream::Error => state.errors.extend_from_slice(data),
        }
    }

    pub fn read_console(&self, buf: &mut [u8]) -> usize {
        self.state().input.read(buf).unwrap()
    }

    /// Before this process looks for signals: one that comes from now on wakes it. [`Member::look`] comes later, and
    /// would not tell of a signal that comes in between.
    pub fn looks_for_signals(&self) {
        let mut state = self.state();
        state.signalled.remove(&self.process);
        state.woken.remove(&self.process);
    }

    /// Whether nobody has woken this process since it last looked ([`Member::look`], and for signals).
    pub fn sleeps(&self) -> bool {
        self.state().sleeps(self.process)
    }

    /// Wait until `deadline`, or until somebody wakes this process.
    pub fn wait(&self, deadline: u64) {
        let begin = Instant::now();
        let mut state = self.state();
        while state.sleeps(self.process) {
            let left = deadline.saturating_sub(self.time());
            if left == 0 {
                return;
            }
            assert!(begin.elapsed() < TOO_LONG, "nobody wakes a program");
            let step = Duration::from_nanos(left).min(TOO_LONG);
            let waited = self.world.changed.wait_timeout(state, step);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

impl World {
    /// The card has done something.
    pub fn look_at_cards(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.group.look_at_cards();
        state.after_change(self);
    }
}

/// A part of a program's file that is only memory.
pub struct MemoryFile(Arc<File>);

impl MemoryFile {
    pub fn file(&self) -> Arc<File> {
        self.0.clone()
    }
}

fn memory_file() -> File {
    // SAFETY: the name is a string that ends with a zero, and the descriptor is new.
    unsafe {
        let fd = libc::memfd_create(c"toren-linux".as_ptr(), libc::MFD_CLOEXEC);
        assert!(fd >= 0, "a file in memory");
        File::from_raw_fd(fd)
    }
}

impl Memory for MemoryFile {
    type Ring = RingWords;

    fn new_ring() -> Option<RingWords> {
        Some(RingWords(Arc::new([const { AtomicU64::new(0) }; WORDS])))
    }

    fn new(len: u64) -> Option<MemoryFile> {
        let file = memory_file();
        file.set_len(len).ok()?;
        Some(MemoryFile(file.into()))
    }

    fn read(&self, at: u64, out: &mut [u8]) -> Result<(), HostError> {
        self.0.read_exact_at(out, at).map_err(|_| HostError::Io)
    }

    fn write(&self, at: u64, data: &[u8]) -> Result<(), HostError> {
        self.0.write_all_at(data, at).map_err(|_| HostError::Io)
    }

    /// Not possible here, so no test may count on it.
    fn take_writers(&mut self) {}
}

/// Files in memory that programs can map, to share their bytes.
pub struct MappedFiles {
    pub tree: Tree,
    /// The bytes of files that a program has mapped. The tree knows only their size.
    pages: BTreeMap<Node, Arc<File>>,
}

impl MappedFiles {
    /// The number of a file that is gone can be used again.
    fn forget_pages(&mut self) {
        self.pages.retain(|node, _| self.tree.exists(*node));
    }

    fn pages(&mut self, file: Node) -> Result<Arc<File>, HostError> {
        if let Some(pages) = self.pages.get(&file) {
            return Ok(pages.clone());
        }
        let pages = memory_file();
        let mut data = vec![0; self.tree.metadata(file)?.size as usize];
        let n = self.tree.read_file(file, 0, &mut data)?;
        assert_eq!(n, data.len());
        pages.write_all_at(&data, 0).map_err(|_| HostError::Io)?;
        let pages = Arc::new(pages);
        self.pages.insert(file, pages.clone());
        Ok(pages)
    }
}

impl HasOpenFiles for MappedFiles {
    fn open_files(&mut self) -> &mut OpenFiles {
        &mut self.tree.opens
    }
}

macro_rules! delegate {
    ($(fn $name:ident($($arg:ident: $type:ty),*) $(-> $result:ty)?;)*) => {
        $(fn $name(&mut self, $($arg: $type),*) $(-> $result)? {
            self.tree.$name($($arg),*)
        })*
    };
}

impl Files for MappedFiles {
    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        match self.pages.get(&file) {
            Some(pages) => pages.read_at(buf, offset).map_err(|_| HostError::Io),
            None => self.tree.read_file(file, offset, buf),
        }
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        let n = self.tree.write_file(file, offset, data)?;
        if let Some(pages) = self.pages.get(&file) {
            pages
                .write_all_at(&data[..n], offset)
                .map_err(|_| HostError::Io)?;
        }
        Ok(n)
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.tree.set_size(file, size)?;
        match self.pages.get(&file) {
            Some(pages) => pages.set_len(size).map_err(|_| HostError::Io),
            None => Ok(()),
        }
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.read_file(file, position, buf)?;
        self.tree.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        let position = self.open_state(open).position;
        let n = self.write_file(file, position, data)?;
        self.tree.opens.state(open).position += n as u64;
        Ok(n)
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        let end = self.tree.metadata(file)?.size;
        let n = self.write_file(file, end, data)?;
        Ok((n, end + n as u64))
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        let result = self.tree.remove(folder, name);
        self.forget_pages();
        result
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        let result = self.tree.rename(folder, name, to, new);
        self.forget_pages();
        result
    }

    fn release(&mut self, node: Node) {
        self.tree.release(node);
        self.forget_pages();
    }

    delegate! {
        fn root() -> Node;
        fn lookup(folder: Node, name: &[u8]) -> Result<(Node, Metadata), HostError>;
        fn metadata(node: Node) -> Result<Metadata, HostError>;
        fn list(folder: Node) -> Result<Vec<Entry>, HostError>;
        fn read_link(link: Node) -> Result<Vec<u8>, HostError>;
        fn create(folder: Node, name: &[u8], kind: Kind, permissions: u16) -> Result<Node, HostError>;
        fn create_link(folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError>;
        fn add_name(file: Node, folder: Node, name: &[u8]) -> Result<(), HostError>;
        fn set_permissions(node: Node, permissions: u16) -> Result<(), HostError>;
        fn set_modified(node: Node, time: u64) -> Result<(), HostError>;
        fn hold(node: Node);
        fn open(flags: u32, file: Option<Opened>) -> OpenFile;
        fn open_state(open: OpenFile) -> OpenState;
        fn set_open_state(open: OpenFile, state: OpenState);
        fn hold_open(open: OpenFile);
        fn release_open(open: OpenFile);
        fn lock(file: Node, lock: Lock) -> Result<bool, HostError>;
        fn unlock(file: Node, owner: LockOwner, start: u64, end: u64) -> Result<(), HostError>;
        fn find_lock(file: Node, lock: Lock) -> Option<(Lock, u32)>;
        fn sync() -> Result<(), HostError>;
        fn space() -> (u64, u64);
    }
}

std::arch::global_asm!(include_str!("../../src/vdso.s"));

fn processor_counter() -> u64 {
    // SAFETY: every x86-64 processor has these.
    unsafe {
        std::arch::x86_64::_mm_lfence();
        std::arch::x86_64::_rdtsc()
    }
}

/// The clock for programs, if this processor's counter always goes at the same rate.
pub fn fast_clock() -> Option<FastClock> {
    static CLOCK: OnceLock<Option<FastClock>> = OnceLock::new();
    *CLOCK.get_or_init(|| {
        unsafe extern "C" {
            static linux_vdso_start: u8;
            static linux_vdso_end: u8;
        }
        let known = std::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0007;
        if !known || std::arch::x86_64::__cpuid(0x8000_0007).edx & 1 << 8 == 0 {
            return None;
        }
        let (at, start) = (Instant::now(), processor_counter());
        std::thread::sleep(Duration::from_millis(50));
        let (took, end) = (at.elapsed(), processor_counter());
        let rate = u128::from(end - start) * 1_000_000_000 / took.as_nanos();
        // SAFETY: the assembler put both there, one after the other.
        let code = unsafe {
            let start = &raw const linux_vdso_start;
            std::slice::from_raw_parts(
                start,
                (&raw const linux_vdso_end).offset_from(start) as usize,
            )
        };
        let counter = ProcessorCounter {
            at_zero: start,
            rate: rate as u64,
        };
        Some(FastClock { code, counter })
    })
}
