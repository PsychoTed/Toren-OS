// SPDX-License-Identifier: MIT OR Apache-2.0

//! What the programs of one test share: files, pipes, the console and each other. On Toren that is
//! the work of services; here it is one lock.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use toren_linux::ram::{PipeTable, ProgramTable, Tree};
use toren_linux::{
    Address, Children, Connect, Connection, Counter, CounterState, End, Entry, Files, HostError,
    Info, Kind, Listener, ListenerState, Lock, LockOwner, Metadata, Node, OpenFile, OpenState,
    Passed, Peer, Pipe, PipeState, Pipes, Processes, Received, Source, Status, Stream, Target,
};

/// The number of the first program.
pub const PID: u32 = 42;
/// A test that waits longer than this has a program that nobody wakes.
const TOO_LONG: Duration = Duration::from_secs(60);

pub struct State {
    pub tree: Tree,
    /// The bytes of files that a program has mapped to share them. The tree knows only their size.
    pages: BTreeMap<Node, Arc<File>>,
    pub pipes: PipeTable,
    pub input: Cursor<Vec<u8>>,
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
    pub threads: Vec<JoinHandle<()>>,
    programs: ProgramTable,
    /// The Linux process of each program, while it exists.
    processes: BTreeMap<u32, i32>,
    changes: u64,
}

pub struct World {
    state: Mutex<State>,
    changed: Condvar,
    started: Instant,
}

/// One program's access to the [`World`].
#[derive(Clone)]
pub struct Shared {
    world: Arc<World>,
    pub pid: u32,
    /// The programs that wait while a child has their memory.
    lenders: Vec<u32>,
}

impl State {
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

    /// The number of a file that is gone can be used again.
    fn forget_pages(&mut self) {
        self.pages.retain(|node, _| self.tree.exists(*node));
    }

    fn pages(&mut self, file: Node) -> Result<Arc<File>, HostError> {
        if let Some(pages) = self.pages.get(&file) {
            return Ok(pages.clone());
        }
        // SAFETY: the name is a string that ends with a zero, and the descriptor is new.
        let pages = unsafe {
            let fd = libc::memfd_create(c"toren-linux".as_ptr(), libc::MFD_CLOEXEC);
            assert!(fd >= 0, "a file in memory");
            File::from_raw_fd(fd)
        };
        let mut data = vec![0; self.tree.metadata(file)?.size as usize];
        let n = self.tree.read_file(file, 0, &mut data)?;
        assert_eq!(n, data.len());
        pages.write_all_at(&data, 0).map_err(|_| HostError::Io)?;
        let pages = Arc::new(pages);
        self.pages.insert(file, pages.clone());
        Ok(pages)
    }

    fn end(&mut self, pid: u32, status: Status) {
        self.tree
            .opens
            .locks
            .release(|holder, owner| holder == pid && owner == LockOwner::Program);
        self.processes.remove(&pid);
        self.programs.end(pid, status);
    }

    /// Interrupt the programs that got a signal.
    fn interrupt(&mut self) {
        for pid in self.programs.signalled() {
            if let Some(process) = self.processes.get(&pid) {
                // SAFETY: takes plain numbers. The process is there: its thread removes it first.
                assert_eq!(unsafe { libc::kill(*process, libc::SIGSTOP) }, 0);
            }
        }
    }

    fn is_ready(&mut self, pid: u32, source: Source) -> bool {
        match source {
            // The end of the input is also something to read.
            Source::ConsoleInput => true,
            Source::Child(which) => self.programs.can_reap(pid, which),
            Source::Unlocked(file, lock) => self.tree.opens.locks.find(pid, file, lock).is_none(),
            pipe => self.pipes.is_ready(pipe),
        }
    }
}

impl Shared {
    /// A world with one program.
    pub fn new(input: &[u8], tree: Tree, user: u32) -> Shared {
        let state = State {
            tree,
            pages: BTreeMap::new(),
            pipes: PipeTable::default(),
            input: Cursor::new(input.to_vec()),
            output: Vec::new(),
            errors: Vec::new(),
            threads: Vec::new(),
            programs: ProgramTable::new(PID, user),
            processes: BTreeMap::new(),
            changes: 0,
        };
        let world = World {
            state: Mutex::new(state),
            changed: Condvar::new(),
            started: Instant::now(),
        };
        Shared {
            world: Arc::new(world),
            pid: PID,
            lenders: Vec::new(),
        }
    }

    /// Look at or change what is shared, and let everybody who waits look again.
    pub fn with<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.everything();
        let result = change(&mut state);
        state.interrupt();
        state.changes += 1;
        drop(state);
        self.world.changed.notify_all();
        result
    }

    fn everything(&self) -> MutexGuard<'_, State> {
        self.world
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn time(&self) -> u64 {
        self.world.started.elapsed().as_nanos() as u64
    }

    /// The bytes of a file, to map them.
    pub fn pages(&self, file: Node) -> Result<Arc<File>, HostError> {
        self.with(|state| state.pages(file))
    }

    /// Access for a new child of this program.
    pub fn fork(&self) -> Shared {
        let pid = self.with(|state| state.programs.fork(self.pid));
        Shared {
            world: self.world.clone(),
            pid,
            lenders: Vec::new(),
        }
    }

    /// Access for the program that now acts through this one, in its own process.
    pub fn split(&self) -> Shared {
        Shared {
            world: self.world.clone(),
            pid: self.pid,
            lenders: Vec::new(),
        }
    }

    /// From now on, signals from others interrupt this Linux process.
    pub fn runs_as(&self, process: i32) {
        self.with(|state| state.processes.insert(self.pid, process));
    }

    pub fn end(&self, status: Status) {
        self.with(|state| state.end(self.pid, status));
    }

    pub fn write_console(&self, stream: Stream, data: &[u8]) {
        self.with(|state| match stream {
            Stream::Output => state.output.extend_from_slice(data),
            Stream::Error => state.errors.extend_from_slice(data),
        });
    }

    pub fn read_console(&self, buf: &mut [u8]) -> usize {
        self.with(|state| state.input.read(buf).unwrap())
    }

    pub fn is_ready(&self, source: Source) -> bool {
        self.everything().is_ready(self.pid, source)
    }

    /// Changes when something happens that somebody may wait for.
    pub fn changes(&self) -> u64 {
        self.everything().changes
    }

    /// Wait until `deadline`, or until [`Shared::changes`] is not `seen` any more.
    pub fn wait(&self, seen: u64, deadline: u64) {
        let begin = Instant::now();
        let mut state = self.everything();
        loop {
            let left = deadline.saturating_sub(self.time());
            if left == 0 || state.changes != seen {
                return;
            }
            assert!(
                begin.elapsed() < TOO_LONG,
                "program {} waits forever",
                self.pid
            );
            let step = Duration::from_nanos(left).min(TOO_LONG);
            let waited = self.world.changed.wait_timeout(state, step);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The number of a new thread.
    pub fn new_thread(&self) -> u32 {
        self.with(|state| state.programs.new_number())
    }
}

macro_rules! delegate {
    ($field:ident: $(fn $name:ident($($arg:ident: $type:ty),*) $(-> $result:ty)?;)*) => {
        $(fn $name(&mut self, $($arg: $type),*) $(-> $result)? {
            self.with(|state| state.$field.$name($($arg),*))
        })*
    };
}

impl Files for Shared {
    fn lock(&mut self, file: Node, lock: Lock) -> Result<bool, HostError> {
        Ok(self.with(|state| state.tree.opens.locks.lock(self.pid, file, lock)))
    }

    fn unlock(
        &mut self,
        file: Node,
        owner: LockOwner,
        start: u64,
        end: u64,
    ) -> Result<(), HostError> {
        self.with(|state| {
            state
                .tree
                .opens
                .locks
                .unlock(self.pid, file, owner, start, end)
        });
        Ok(())
    }

    fn find_lock(&mut self, file: Node, lock: Lock) -> Option<(Lock, u32)> {
        self.with(|state| state.tree.opens.locks.find(self.pid, file, lock))
    }

    fn read_file(&mut self, file: Node, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        self.with(|state| state.read_file(file, offset, buf))
    }

    fn write_file(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<usize, HostError> {
        self.with(|state| state.write_file(file, offset, data))
    }

    fn set_size(&mut self, file: Node, size: u64) -> Result<(), HostError> {
        self.with(|state| state.set_size(file, size))
    }

    fn read_next(
        &mut self,
        open: OpenFile,
        file: Node,
        buf: &mut [u8],
    ) -> Result<usize, HostError> {
        self.with(|state| {
            let mut at = state.tree.open_state(open);
            let n = state.read_file(file, at.position, buf)?;
            at.position += n as u64;
            state.tree.set_open_state(open, at);
            Ok(n)
        })
    }

    fn write_next(&mut self, open: OpenFile, file: Node, data: &[u8]) -> Result<usize, HostError> {
        self.with(|state| {
            let mut at = state.tree.open_state(open);
            let n = state.write_file(file, at.position, data)?;
            at.position += n as u64;
            state.tree.set_open_state(open, at);
            Ok(n)
        })
    }

    fn append(&mut self, file: Node, data: &[u8]) -> Result<(usize, u64), HostError> {
        self.with(|state| {
            let end = state.tree.metadata(file)?.size;
            let n = state.write_file(file, end, data)?;
            Ok((n, end + n as u64))
        })
    }

    fn remove(&mut self, folder: Node, name: &[u8]) -> Result<(), HostError> {
        self.with(|state| {
            let result = state.tree.remove(folder, name);
            state.forget_pages();
            result
        })
    }

    fn rename(&mut self, folder: Node, name: &[u8], to: Node, new: &[u8]) -> Result<(), HostError> {
        self.with(|state| {
            let result = state.tree.rename(folder, name, to, new);
            state.forget_pages();
            result
        })
    }

    fn release(&mut self, node: Node) {
        self.with(|state| {
            state.tree.release(node);
            state.forget_pages();
        });
    }

    delegate! { tree:
        fn root() -> Node;
        fn lookup(folder: Node, name: &[u8]) -> Result<Node, HostError>;
        fn metadata(node: Node) -> Result<Metadata, HostError>;
        fn list(folder: Node) -> Result<Vec<Entry>, HostError>;
        fn read_link(link: Node) -> Result<Vec<u8>, HostError>;
        fn create(folder: Node, name: &[u8], kind: Kind, permissions: u16) -> Result<Node, HostError>;
        fn create_link(folder: Node, name: &[u8], target: &[u8]) -> Result<(), HostError>;
        fn add_name(file: Node, folder: Node, name: &[u8]) -> Result<(), HostError>;
        fn set_permissions(node: Node, permissions: u16) -> Result<(), HostError>;
        fn set_modified(node: Node, time: u64) -> Result<(), HostError>;
        fn hold(node: Node);
        fn open(flags: u32) -> OpenFile;
        fn open_state(open: OpenFile) -> OpenState;
        fn set_open_state(open: OpenFile, state: OpenState);
        fn hold_open(open: OpenFile);
        fn release_open(open: OpenFile);
        fn sync() -> Result<(), HostError>;
        fn space() -> (u64, u64);
    }
}

impl Pipes for Shared {
    delegate! { pipes:
        fn create() -> Result<Pipe, HostError>;
        fn state(pipe: Pipe) -> PipeState;
        fn read(pipe: Pipe, buf: &mut [u8]) -> Result<Option<Received>, HostError>;
        fn write(pipe: Pipe, data: &[u8], passed: &mut Vec<Passed>) -> Result<Option<usize>, HostError>;
        fn lost() -> Vec<Passed>;
        fn hold(pipe: Pipe, end: End);
        fn release(pipe: Pipe, end: End);
        fn peek(pipe: Pipe, buf: &mut [u8]) -> usize;
        fn shut(pipe: Pipe, end: End);
        fn create_counter(value: u64) -> Result<Counter, HostError>;
        fn counter(counter: Counter) -> CounterState;
        fn add(counter: Counter, value: u64) -> bool;
        fn take(counter: Counter, one: bool) -> Option<u64>;
        fn bind(address: Address) -> Result<Listener, HostError>;
        fn listen(listener: Listener, backlog: u32, peer: Peer);
        fn stop_listening(listener: Listener);
        fn listener(listener: Listener) -> ListenerState;
        fn connect(address: &Address, from: Peer) -> Result<Connect, HostError>;
        fn accept(listener: Listener) -> Option<Connection>;
        fn hold_listener(listener: Listener);
        fn release_listener(listener: Listener);
        fn hold_counter(counter: Counter);
        fn release_counter(counter: Counter);
    }
}

impl Processes for Shared {
    fn parent(&mut self) -> u32 {
        self.with(|state| state.programs.parent(self.pid))
    }

    fn group(&mut self, pid: u32) -> Result<u32, HostError> {
        self.with(|state| state.programs.group(pid))
    }

    fn set_group(&mut self, pid: u32, group: u32) -> Result<(), HostError> {
        self.with(|state| state.programs.set_group(self.pid, pid, group))
    }

    fn send(&mut self, target: Target, info: Info) -> Result<(), HostError> {
        self.with(|state| state.programs.send(self.pid, target, info))
    }

    fn next_signal(&mut self) -> Option<Info> {
        self.everything().programs.next_signal(self.pid)
    }

    fn borrow(&mut self) -> Result<u32, HostError> {
        let child = self.with(|state| {
            let child = state.programs.fork(self.pid);
            if let Some(process) = state.processes.get(&self.pid) {
                state.processes.insert(child, *process);
            }
            child
        });
        self.lenders.push(std::mem::replace(&mut self.pid, child));
        Ok(child)
    }

    fn give_back(&mut self, ended: Option<Status>) {
        // Without a status it runs in a process of its own, which has said so already (`runs_as`).
        if let Some(status) = ended {
            self.end(status);
        }
        self.pid = self.lenders.pop().expect("a program that lent its memory");
    }

    fn prepare(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    fn reap(&mut self, which: Children) -> Result<Option<(u32, Status)>, HostError> {
        self.with(|state| state.programs.reap(self.pid, which))
    }
}
