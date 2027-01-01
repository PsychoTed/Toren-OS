//! Processer (0.4): ett program i användarläge med egen adressrymd.
//!
//! En process är i 0.4 en adressrymd (`mm::addrspace::AddressSpace`) med
//! en eller flera trådar (`thread_create`). Varje tråd är en vanlig kärntråd som hoppar till användarläge
//! (`arch::user::enter`) och därefter bara kommer tillbaka till kärnan via
//! systemanrop och avbrott.
//!
//! **Ett fel i ett program stoppar aldrig kärnan.** Ett undantag i
//! användarläge (felaktig minnesåtkomst, privilegierad instruktion, ogiltig
//! instruktion) avslutar processen (`user_fault`) och loggas som
//! `USER_FAULT`. Kärnan och andra processer fortsätter.
//!
//! **Inga ägda värden på stacken när tråden går till användarläge.** Den
//! hoppar aldrig tillbaka, så allt som låg på kärnstacken då skulle aldrig
//! släppas. Processen (`Arc<Process>`) hålls därför av tråden i schemaläggaren
//! och släpps när tråden städas bort, och starttråden fångar inga värden.
#![cfg_attr(not(feature = "selftest"), deny(clippy::arithmetic_side_effects))] // DOS-229

use crate::programs::spawn::Label;
use crate::mm::addrspace::AddressSpace;
use crate::mm::frame::{self, Account};
use crate::mm::{self, MapError, MapFlags, PAGE_SIZE};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};

/// Pages of the first thread's stack. It grows down; the page below it is
/// never mapped (an overflow page-faults and ends the process).
pub const USER_STACK_PAGES: u64 = 4;

/// Where position-independent programs are loaded (DOS-228): 48 TiB, so a
/// page-aligned image has about 2^33 possible places. Everything below is
/// left to the program's own `mem_map` addresses.
pub const IMAGE_REGION: core::ops::Range<u64> = 0x4000_0000_0000..0x7000_0000_0000;

/// Where the first thread's stack and the startup page are placed, at a
/// random address for every process (`StackPlace`). No segment may lie here.
/// The last 2 MiB of user space are not part of it: nothing is placed next to
/// the end of the user half.
pub const STACK_REGION: core::ops::Range<u64> = IMAGE_REGION.end..crate::arch::paging::USER_END - StackPlace::WINDOW;

/// The random place of a process's first stack and its startup page. Both
/// lie in one 2 MiB window, so they share their page tables: the startup page
/// in the lower half, the stack and its guard page in the upper half, each at
/// a random page. The stack has about 2^31 possible places.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StackPlace {
    /// The first thread's `rsp`; the page at `top` is never mapped at start.
    pub top: u64,
    /// The read-only page with the startup block (`map_startup`).
    pub startup: u64,
}

impl StackPlace {
    const WINDOW: u64 = 2 << 20;
    const HALF: u64 = Self::WINDOW / PAGE_SIZE / 2;

    /// The place that three random values pick.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "the places lie within `STACK_REGION`"))]
    pub fn pick([window, stack, startup]: [u64; 3]) -> StackPlace {
        let windows = (STACK_REGION.end - STACK_REGION.start) / Self::WINDOW;
        let base = STACK_REGION.start + window % windows * Self::WINDOW;
        // The guard page and the stack below the top, one page free above.
        let below = USER_STACK_PAGES + 1;
        let top = Self::HALF + below + stack % (Self::HALF - below);
        StackPlace { top: base + top * PAGE_SIZE, startup: base + startup % Self::HALF * PAGE_SIZE }
    }

    fn random() -> StackPlace {
        StackPlace::pick([crate::entropy::random_u64(), crate::entropy::random_u64(), crate::entropy::random_u64()])
    }
}

/// Hur en process slutade.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitStatus {
    /// `exit(code)`.
    Exited(u32),
    /// Dödad av ett undantag i användarläge (vektor).
    Faulted(u8),
    /// Ett systemanrop skulle ha returnerat till en adress utanför
    /// användarhalvan (se `arch::user`).
    BadReturnAddress,
    /// Ended by its parent through a `process` capability (`process_ctl`
    /// kill, or `KILL_ON_CLOSE`; ADR-0030).
    Killed,
}

impl ExitStatus {
    // Kodning i ett u64: typ i bit 32-39, värde i bit 0-31. 0 = kör.
    fn encode(self) -> u64 {
        match self {
            ExitStatus::Exited(c) => (1 << 32) | c as u64,
            ExitStatus::Faulted(v) => (2 << 32) | v as u64,
            ExitStatus::BadReturnAddress => 3 << 32,
            ExitStatus::Killed => 4 << 32,
        }
    }

    /// The stable encoding `process_ctl` status reports (docs/ABI.md):
    /// kind in bits 32-39, value in bits 0-31.
    pub fn code(self) -> u64 {
        self.encode()
    }

    fn decode(v: u64) -> Option<ExitStatus> {
        match v >> 32 {
            1 => Some(ExitStatus::Exited(v as u32)),
            2 => Some(ExitStatus::Faulted(v as u8)),
            3 => Some(ExitStatus::BadReturnAddress),
            4 => Some(ExitStatus::Killed),
            _ => None,
        }
    }
}

/// Which ABI the process's syscalls follow (ADR-0017 requirement 1). Set
/// when the process is created and never changed. The personality never
/// changes which capabilities the process has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Personality {
    /// The native ABI (docs/ABI.md).
    Native = 0,
    /// The process may redirect the syscalls of the program in it to its own
    /// code (`redirect_syscalls`), which answers them as Linux does. The
    /// kernel itself has no Linux calls.
    Linux = 1,
}

impl Personality {
    /// From a number (e.g. from a program file or a command). An unknown
    /// value gives `NotSupported`, and no process is created.
    pub fn from_raw(raw: u32) -> Result<Personality, SpawnError> {
        match raw {
            0 => Ok(Personality::Native),
            1 => Ok(Personality::Linux),
            _ => Err(SpawnError::NotSupported),
        }
    }
}

/// Where a process with the Linux personality gets the system calls of its
/// program (ABI 0.46, ADR-0042). `entry` is 0 while it has not asked; the
/// other two are written before it and nothing changes afterwards.
struct Redirect {
    entry: AtomicU64,
    /// The code whose own calls the kernel answers.
    start: AtomicU64,
    end: AtomicU64,
}

impl Redirect {
    const fn none() -> Redirect {
        Redirect { entry: AtomicU64::new(0), start: AtomicU64::new(0), end: AtomicU64::new(0) }
    }

    fn set(&self, [entry, start, end]: [u64; 3]) {
        self.entry.store(0, Ordering::Release);
        self.start.store(start, Ordering::Relaxed);
        self.end.store(end, Ordering::Relaxed);
        self.entry.store(entry, Ordering::Release);
    }

    fn get(&self) -> [u64; 3] {
        let entry = self.entry.load(Ordering::Acquire);
        [entry, self.start.load(Ordering::Relaxed), self.end.load(Ordering::Relaxed)]
    }
}

/// The redirection of the thread running on each CPU, set by the scheduler
/// before every switch to a user thread (`set_current_redirect`), so the
/// syscall path needs no scheduler lock. Only its own CPU uses a slot. Kernel
/// threads make no syscalls, so the value is left as it is while one runs.
static CURRENT_REDIRECT: [Redirect; crate::sync::MAX_CPUS] = [const { Redirect::none() }; crate::sync::MAX_CPUS];

/// The scheduler, under its lock: CPU `cpu` is about to run a thread of `p`.
pub fn set_current_redirect(cpu: usize, p: &Process) {
    if let Some(slot) = CURRENT_REDIRECT.get(cpu) {
        slot.set(p.redirect.get());
    }
    if let Some(slot) = CURRENT_GIVEN_UP.get(cpu) {
        slot.store(p.given_up.load(Ordering::Relaxed), Ordering::Relaxed);
    }
}

/// This CPU's copy of the running process's given-up mask (`given_up`), set by the scheduler before every
/// switch to a user thread, like the redirection. 0 while a native process or a kernel thread runs, so the
/// syscall path reads it with one relaxed load and no scheduler lock.
static CURRENT_GIVEN_UP: [AtomicU64; crate::sync::MAX_CPUS] =
    [const { AtomicU64::new(0) }; crate::sync::MAX_CPUS];

/// The given-up mask of the process running on this CPU, for `syscall::dispatch`. The caller has interrupts off, and
/// has not had them on since the program's call: otherwise the thread can move between the two steps here, and gets the
/// mask of whatever runs on the CPU that it left (DOS-341).
pub fn given_up_here() -> u64 {
    let cpu = crate::arch::cpu_index();
    crate::testhook::moved();
    CURRENT_GIVEN_UP.get(cpu).map_or(0, |slot| slot.load(Ordering::Relaxed))
}

/// Self-test: as if a program that has given up `mask` ran on `cpu` now. The scheduler puts the next one's there.
#[cfg(feature = "selftest")]
pub fn test_given_up(cpu: usize, mask: u64) {
    CURRENT_GIVEN_UP[cpu].store(mask, Ordering::Relaxed);
}

/// `give_up_syscalls(mask)`: the running process gives up every call whose bit is set, for good and for
/// every copy it makes from now on (ADR-0063 step 6). Only a Linux-personality process; a native one gets
/// `Err`. The mask only grows, and nothing takes a call back. Calls N >= 64 cannot be given up;
/// `vm_unmap` (64) and `protection_set` (65) need capabilities that no such process has.
///
/// Refused unless the process is alone (`threads() == 1`), the same rule `redirect_syscalls` keeps and for
/// the same reason: each CPU reads a per-CPU copy of the mask that the scheduler refreshes only at a
/// switch, so a thread running on another CPU would keep a stale copy and could still make a given-up call
/// after this returned. With one thread only this CPU runs the process, so its copy is the only one, and it
/// is refreshed below before this returns. Copies (`copy`) and threads made later inherit `given_up` and so
/// get the mask when the scheduler first runs them. The honest runtime gives up calls only while alone
/// (`namespaces::chroot`), and the kernel does not trust it to: a multi-threaded caller is refused here.
pub fn give_up_syscalls(mask: u64) -> Result<(), ()> {
    let p = crate::sched::current_process().ok_or(())?;
    if p.personality != Personality::Linux || p.threads() != 1 {
        return Err(());
    }
    let now = p.given_up.fetch_or(mask, Ordering::Relaxed) | mask;
    // A program that locks itself in has no 32-bit code from then on either.
    #[cfg(target_arch = "x86_64")]
    crate::sched::set_compat(None);
    // This thread goes on running on this CPU, so hold it to the mask at once; no other CPU runs the
    // process (it is alone), so no other per-CPU copy can be stale.
    crate::sync::without_interrupts(|| {
        if let Some(slot) = CURRENT_GIVEN_UP.get(crate::arch::cpu_index()) {
            slot.store(now, Ordering::Relaxed);
        }
    });
    crate::syslog::kernel(format_args!("guard: {} {} locked in\n", p.id, p.name));
    Ok(())
}

/// Whether the thread running on each CPU has another GS base in the program than in the runtime
/// (`sched::enter_runtime`). Only its own CPU uses a slot.
#[cfg(target_arch = "x86_64")]
static OTHER_GS: [core::sync::atomic::AtomicBool; crate::sync::MAX_CPUS] =
    [const { core::sync::atomic::AtomicBool::new(false) }; crate::sync::MAX_CPUS];

/// The scheduler, under its lock, for the thread that this CPU runs or is about to run.
#[cfg(target_arch = "x86_64")]
pub fn set_other_gs(other: bool) {
    OTHER_GS[crate::arch::cpu_index()].store(other, Ordering::Relaxed);
}

/// Interrupts are off.
#[cfg(target_arch = "x86_64")]
pub fn other_gs() -> bool {
    OTHER_GS[crate::arch::cpu_index()].load(Ordering::Relaxed)
}

/// Where the syscall that returns to `rip` goes instead of the kernel, if it
/// was not made by the code that the process registered. Interrupts are off.
#[cfg(target_arch = "x86_64")]
pub fn redirect(rip: u64) -> Option<u64> {
    let [entry, start, end] = CURRENT_REDIRECT.get(crate::arch::cpu_index())?.get();
    // The instruction is the two bytes before `rip`.
    let own = rip > start && rip <= end;
    (entry != 0 && !own).then_some(entry)
}

/// `syscall_redirect(entry, code, len)`: from now on every syscall of this
/// process from outside `code..code + len` continues at `entry` in user mode.
/// `Err(NotSupported)` for a native process.
///
/// Once, while the process has one thread: no other CPU can then be running
/// it with the old answer, and only that thread could make a second one. A
/// thread made later gets the redirection when the scheduler first runs it.
#[cfg(target_arch = "x86_64")]
pub fn redirect_syscalls(entry: u64, code: u64, len: u64) -> Result<(), RedirectError> {
    let p = crate::sched::current_process().ok_or(RedirectError::NotSupported)?;
    if p.personality != Personality::Linux {
        return Err(RedirectError::NotSupported);
    }
    let end = crate::mm::addrspace::user_range_end(code, len).ok_or(RedirectError::Invalid)?;
    if !(code..end).contains(&entry) || p.threads() != 1 || p.redirect.get() != [0; 3] {
        return Err(RedirectError::Invalid);
    }
    p.redirect.set([entry, code, end]);
    // A switch before this line already loaded it.
    crate::sync::without_interrupts(|| set_current_redirect(crate::arch::cpu_index(), &p));
    Ok(())
}

#[cfg(target_arch = "x86_64")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectError {
    NotSupported,
    Invalid,
}

pub struct Process {
    pub id: u64,
    /// The name it was started with (the first thread's name).
    name: &'static str,
    personality: Personality,
    /// Set once by the process itself (`redirect_syscalls`).
    redirect: Redirect,
    /// System calls this process has given up for good (`give_up_syscalls`, ADR-0063 step 6): bit N, for
    /// N < 64, means call N returns `NOT_SUPPORTED` without doing anything. Only grows. A copy inherits it,
    /// so a confined program cannot shed the restriction by making a copy.
    given_up: AtomicU64,
    /// It has made code after it locked itself in, or is a copy of one that had (`makes_code`).
    makes_code: core::sync::atomic::AtomicBool,
    space: Arc<AddressSpace>,
    /// Where its first stack and startup page are (never changes).
    place: StackPlace,
    /// First and end address of its position-independent image, empty for a
    /// program loaded at its link address (`fault_rip`; never changes).
    image: core::ops::Range<u64>,
    status: AtomicU64,
    /// Trådar som inte avslutats än. Processen är slut när status är satt
    /// och den här är 0.
    threads: AtomicU32,
    /// How many places its threads, and those of every process that is a copy of it or that it is a copy of, have in the scheduler's
    /// table. A Linux app starts its processes as copies, so this is the whole app. Counted by the scheduler.
    pub family: Arc<AtomicI32>,
    /// The group of the whole app once a part of it runs foreign code, and 0 until then. It has the service that started it too.
    pub app: Arc<AtomicU64>,
    exit_waiter: AtomicU64,
    /// The process's capabilities (0.5, ADR-0023). Closed when the last
    /// thread ends, not when the last `Arc` goes (the shell may hold one).
    caps: crate::cap::Table,
    /// Calls this process received and has not answered (IPC).
    ipc: crate::ipc::Pending,
    /// Where the fault that ended the process happened (DOS-186), so whoever
    /// reports the end can say more than the vector.
    fault: crate::sync::Mutex<Option<Fault>>,
    /// What people see it as (`spawn::Label`); nothing in the kernel decides from it.
    label: crate::sync::Mutex<Label>,
    /// Set when a user-space parent created the process (`process_spawn`,
    /// ADR-0030): told when the process has fully ended.
    child: crate::sync::Mutex<Option<crate::mm::tryarc::TryArc<crate::programs::spawn::ChildRecord>>>,
    /// The terminal window's console this process writes its `debug_write`
    /// text to (ABI 0.33): set before it runs, when the kernel gives it a
    /// pseudo-console or its parent has one; dropped when it has ended.
    tty: crate::sync::Mutex<Option<crate::mm::tryarc::TryArc<crate::terminal::Terminal>>>,
    /// Most pages the process may hold (code, stacks, `mem_map`, memory
    /// objects): [`default_page_limit`] unless the kernel raised it for a
    /// program it starts ([`Process::raise_page_limit`]).
    page_limit: AtomicU64,
}

/// The addresses a position-independent image covers (DOS-228); empty for one
/// loaded at its link address. `check_image` checked the segments.
fn random_image(segments: &[Segment]) -> core::ops::Range<u64> {
    let start = segments.iter().map(|s| s.vaddr).min().unwrap_or(0);
    let end = segments.iter().map(|s| s.vaddr.saturating_add(s.pages.saturating_mul(PAGE_SIZE))).max().unwrap_or(0);
    if IMAGE_REGION.contains(&start) { start..end } else { 0..0 }
}

/// The CPU exception that ended a process: instruction pointer (`fault_rip`)
/// and, for a page fault, the address and its reason code.
#[derive(Clone, Copy, Debug)]
pub struct Fault {
    pub rip: u64,
    pub address: Option<(u64, &'static str)>,
}

/// The most threads in one process. All programs together, and one with its copies, have fewer on a small computer (`sched::limit`).
pub const MAX_THREADS_PER_PROCESS: u32 = 1024;
/// The largest program image, with the first stack: 128 MiB. The installer carries a whole system,
/// which can fill a system slot of at most 110 MiB (docs/INSTALLER.md). `tools/system_size.py` has
/// the same number (`IMAGE_MAX`).
pub const MAX_IMAGE_PAGES: u64 = 32 * 1024;
/// What a program of `Account::Trusted` may have: 64 MiB, and more only where
/// the kernel says so ([`Process::raise_page_limit`]). The reserve
/// (`mm::reserve`) counts with it, and one that wants more has a bug.
pub const TRUSTED_PAGES: u64 = 16 * 1024;

/// The page limit a process starts with. An ordinary program may have all the
/// memory that the reserve leaves (ADR-0039, section 2), so its limit is all
/// that there is, with the disk to swap to ([`Process::page_limit`]), and the
/// allocator says no before that.
pub fn default_page_limit(account: Account) -> u64 {
    match account {
        Account::Trusted => TRUSTED_PAGES.saturating_add(crate::display::frame_pages()),
        Account::Kernel | Account::Apps => frame::stats().0,
    }
}

/// Whether somebody has ended the process that this thread belongs to. For long
/// system calls: the thread leaves as soon as the call is over.
pub fn ending() -> bool {
    crate::sched::current_process().is_some_and(|p| p.status().is_some())
}

impl Process {
    /// With one thread, which the caller starts, and no capabilities.
    fn new(name: &'static str, personality: Personality, space: Arc<AddressSpace>, place: StackPlace, image: core::ops::Range<u64>, family: Arc<AtomicI32>, app: Arc<AtomicU64>) -> Result<Arc<Process>, SpawnError> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let caps = crate::cap::Table::for_process(id, space.account()).map_err(|_| SpawnError::NoMemory)?;
        crate::mm::try_arc(Process {
            id,
            name,
            personality,
            redirect: Redirect::none(),
            given_up: AtomicU64::new(0),
            makes_code: core::sync::atomic::AtomicBool::new(false),
            page_limit: AtomicU64::new(default_page_limit(space.account())),
            space,
            place,
            image,
            status: AtomicU64::new(0),
            threads: AtomicU32::new(1),
            family,
            app,
            exit_waiter: AtomicU64::new(0),
            caps,
            ipc: crate::ipc::Pending::new(),
            fault: crate::sync::Mutex::new(None),
            label: crate::sync::Mutex::new(Label::NONE),
            child: crate::sync::Mutex::new(None),
            tty: crate::sync::Mutex::new(None),
        })
        .map_err(|_| SpawnError::NoMemory)
    }

    /// Most pages the process may hold (see the field).
    pub fn page_limit(&self) -> u64 {
        let swap = if self.space.account() == Account::Apps { frame::swap() } else { 0 };
        self.page_limit.load(Ordering::Relaxed).saturating_add(swap)
    }

    /// Let the process hold up to `pages` pages. Only ever raises the limit,
    /// and only the kernel calls it, for programs it starts itself (today:
    /// `tfs-server`'s Argon2id memory, crate::fs). Never reachable from user
    /// space.
    pub fn raise_page_limit(&self, pages: u64) {
        self.page_limit.fetch_max(pages, Ordering::Relaxed);
    }

    /// Whom its memory is for.
    pub fn account(&self) -> Account {
        self.space.account()
    }

    /// It has locked itself in and made code since, as what runs a web page does. Then it gets a core for itself
    /// (`cpu::Threads::Guard`). One that only reads what others wrote, such as the decoder of a film, never does.
    #[allow(dead_code)]
    pub fn runs_foreign_code(&self) -> bool {
        self.makes_code.load(Ordering::Acquire)
    }

    /// Called before the process gets pages of code that it wrote itself. From then on its threads share no core with others.
    pub fn about_to_make_code(&self, how: &str) {
        if self.locked_in() && !self.makes_code.swap(true, Ordering::AcqRel) {
            crate::syslog::kernel(format_args!("guard: {} {} makes code ({how})\n", self.id, self.name));
            if self.app.compare_exchange(0, 1 << 59 | self.id, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                crate::sched::guard_app();
            }
        }
    }

    /// It has given up system calls for good, or is a copy of one that had.
    pub fn locked_in(&self) -> bool {
        self.given_up.load(Ordering::Relaxed) != 0
    }

    /// Its code comes from others: every Linux and Windows program. Then the kernel is protected from it (`cpu::Branches::Guard`). Whoever
    /// starts it decides that, before its first instruction, and nothing that it does changes it: a program that need only ask could also
    /// leave it be.
    pub fn foreign(&self) -> bool {
        self.personality == Personality::Linux
    }

    /// The personality the process was created with (never changes).
    pub fn personality(&self) -> Personality {
        self.personality
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Only for people to read: whoever started the process, or the program itself, chose it. The
    /// name that the kernel knows is [`Process::name`].
    pub fn label(&self) -> Label {
        *self.label.lock()
    }

    pub(crate) fn set_label(&self, label: Label) {
        *self.label.lock() = label;
    }

    pub fn caps(&self) -> &crate::cap::Table {
        &self.caps
    }

    pub fn ipc(&self) -> &crate::ipc::Pending {
        &self.ipc
    }

    pub fn space(&self) -> &Arc<AddressSpace> {
        &self.space
    }

    /// The code that keeps its system calls after `redirect_syscalls`: the runtime of a Linux
    /// program. `None` before that, and in every native process.
    #[cfg(target_arch = "x86_64")]
    pub fn own_code(&self) -> Option<core::ops::Range<u64>> {
        let [entry, start, end] = self.redirect.get();
        (entry != 0).then_some(start..end)
    }

    /// The instruction pointer as reports show it: inside a randomly placed
    /// image the offset from its start, which is the address in the ELF file
    /// (`addr2line` takes it as it is) and says nothing about where the
    /// process was loaded; elsewhere the address itself.
    #[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "`rip` is in the image"))]
    fn fault_rip(&self, rip: u64) -> u64 {
        if self.image.contains(&rip) { rip - self.image.start } else { rip }
    }

    /// The exception that ended the process, if a fault did.
    pub fn fault(&self) -> Option<Fault> {
        *self.fault.lock()
    }

    /// `None` så länge processen kör.
    pub fn status(&self) -> Option<ExitStatus> {
        ExitStatus::decode(self.status.load(Ordering::Acquire))
    }

    /// Trådar som fortfarande kör.
    pub fn threads(&self) -> u32 {
        self.threads.load(Ordering::Acquire)
    }

    /// Vänta tills processen slutat och alla dess trådar avslutats, högst
    /// `ms` millisekunder.
    pub fn wait(&self, ms: u64) -> Option<ExitStatus> {
        let deadline = crate::sched::deadline_after_ms(ms);
        loop {
            if let Some(s) = self.status()
                && self.threads() == 0
            {
                return Some(s);
            }
            if crate::time::ticks() >= deadline {
                return None;
            }
            crate::sched::sleep_ms(1);
        }
    }

    /// Keep `text` for the parent if it spawned this process with
    /// `CAPTURE_OUTPUT` (ABI 0.30): `None` if the text is for the console.
    pub(crate) fn capture_output(&self, text: &str) -> Option<()> {
        let record = self.child.lock().clone()?;
        record.capture(text)
    }

    /// Mark the process as created by a user-space parent (before its first
    /// thread starts; `process_spawn`).
    pub(crate) fn set_child(&self, record: crate::mm::tryarc::TryArc<crate::programs::spawn::ChildRecord>) {
        *self.child.lock() = Some(record);
    }

    /// The pseudo-console this process writes to, if any.
    pub(crate) fn tty(&self) -> Option<crate::mm::tryarc::TryArc<crate::terminal::Terminal>> {
        self.tty.lock().clone()
    }

    /// Write to `t` (before the process runs). Only a pseudo-console is
    /// kept; the first process the kernel gives it to becomes its leader.
    pub(crate) fn set_tty(&self, t: &crate::mm::tryarc::TryArc<crate::terminal::Terminal>) {
        if t.is_pty() {
            t.attach(self);
            *self.tty.lock() = Some(t.clone());
        }
    }

    /// End the process on its parent's request (ADR-0030): its threads
    /// leave at their next syscall or user-mode interrupt, through the
    /// normal teardown. A process that already ended keeps its status.
    pub(crate) fn kill(&self) {
        self.finish(ExitStatus::Killed);
    }

    /// Request termination of a startup helper. Its threads leave at the
    /// next user-mode interrupt or syscall, using normal process teardown.
    pub(crate) fn cancel_startup_helper(&self) {
        self.finish(ExitStatus::Exited(124));
    }

    /// Wait for teardown in the session supervisor without polling.
    pub(crate) fn wait_for_exit(&self) -> ExitStatus {
        self.exit_waiter.store(crate::sched::current_id(), Ordering::SeqCst);
        loop {
            if self.threads.load(Ordering::SeqCst) == 0 {
                return self.status().expect("a reaped process has an exit status");
            }
            crate::sched::block(u64::MAX);
        }
    }

    /// En tråd lämnar processen (se `leave_thread`, DOS-030). Sant om det
    /// var den sista.
    fn leave(&self) -> bool {
        let mut n = self.threads.load(Ordering::Acquire);
        loop {
            // Är vi den enda tråden kan ingen annan skapa nya (det görs bara
            // av en tråd i processen), så n ändras inte mellan avslutet och
            // nedräkningen nedan.
            if n == 1 {
                self.finish(ExitStatus::Exited(0));
                // No thread is left to use them. Before the count reaches
                // 0, so whoever waits for the process sees them gone.
                // Callers waiting for this process's replies get PEER_DEAD.
                self.ipc.fail_all();
                self.caps.close_all();
                crate::arch::pci::process_gone(self);
                crate::display::process_gone(self.id, self.status() == Some(ExitStatus::Exited(2)));
                // Last: the parent's budget unit returns only once nothing
                // of the process holds capabilities any more (ADR-0030).
                let child = self.child.lock().take();
                if let (Some(c), Some(s)) = (child, self.status()) {
                    c.ended(s);
                }
                if let Some(t) = self.tty.lock().take() {
                    t.process_left(self);
                }
            }
            // 0 här vore ett fel i kärnan (fler avslut än trådar): stoppa
            // hellre än att räkna runt.
            let next = n.checked_sub(1).expect("process: thread counter already 0");
            match self.threads.compare_exchange(n, next, Ordering::SeqCst, Ordering::Acquire) {
                Ok(_) => {
                    if n == 1 {
                        let waiter = self.exit_waiter.load(Ordering::SeqCst);
                        if waiter != 0 {
                            crate::sched::wake(waiter);
                        }
                    }
                    return n == 1;
                }
                Err(now) => n = now,
            }
        }
    }

    /// Första avslutet gäller (två trådar kan avsluta samtidigt). Övriga
    /// trådar ser statusen och avslutas vid nästa systemanrop eller avbrott
    /// i användarläge (`check_killed`).
    fn finish(&self, s: ExitStatus) -> bool {
        if self.status.compare_exchange(0, s.encode(), Ordering::AcqRel, Ordering::Acquire).is_ok() {
            // Threads blocked in the kernel (IPC) must notice and leave.
            crate::sched::wake_process(self);
            true
        } else {
            false
        }
    }
}

/// Ett område i programmets avbild: `bytes` kopieras till början, resten av
/// `pages` sidor är nollor.
pub struct Segment<'a> {
    pub vaddr: u64,
    pub bytes: &'a [u8],
    pub pages: u64,
    pub flags: MapFlags,
}

#[derive(Debug)]
#[allow(dead_code)] // fälten läses genom `Debug`
pub enum SpawnError {
    Map(MapError),
    NoMemory,
    /// Segmentet ligger inte sidjusterat, har 0 sidor, har fler byte än
    /// sidor, eller är både skrivbart och körbart.
    BadSegment,
    /// Segmentet ligger (helt eller delvis) utanför `USER_MIN..USER_END`,
    /// eller adress + storlek flödar över.
    BadRange,
    /// Två segment, eller ett segment och stacken med sin skyddssida,
    /// täcker samma sida.
    Overlap,
    /// Fler än `MAX_SEGMENTS` segment, eller fler sidor totalt (med stacken)
    /// än `MAX_IMAGE_PAGES`.
    TooLarge,
    /// Ingångspunkten ligger inte i ett körbart segment (DOS-028).
    BadEntry,
    /// Unknown personality (ADR-0017 requirement 1).
    NotSupported,
    Thread(crate::sched::SpawnError),
}

/// Högst så många segment i en programavbild.
pub const MAX_SEGMENTS: usize = 16;

/// Kontrollera en hel programavbild innan något allokeras eller mappas
/// (DOS-027, DOS-028). Returnerar antal sidor processen får från start
/// (segment och stack).
///
/// - Varje segment: sidjusterat, minst en sida, `bytes` ryms i sidorna,
///   inte både skrivbart och körbart, och hela `[vaddr, vaddr + sidor *
///   PAGE_SIZE)` i `USER_MIN..USER_END`. All aritmetik är kontrollerad:
///   ett segment vars storlek eller slut flödar över avvisas, det får aldrig
///   slå runt till en liten giltig siffra.
/// - Segmenten överlappar inte varandra eller stackens område (`STACK_REGION`).
///   Direkt angränsande segment är tillåtna.
/// - Totalt högst `MAX_IMAGE_PAGES` sidor, stacken inräknad.
/// - Ingångspunkten ligger i ett körbart segment, och därmed i
///   användarhalvan och kanonisk. Att hoppa dit kan alltså aldrig ge ett
///   undantag i kärnan (`iretq` till en icke-kanonisk adress ger #GP i
///   ring 0) eller börja i kärnans adressrymd.
#[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "the segments before this one are checked"))]
pub fn check_image(segments: &[Segment], entry: u64) -> Result<u64, SpawnError> {
    use crate::arch::paging::USER_END;
    use mm::addrspace::USER_MIN;
    if segments.len() > MAX_SEGMENTS {
        return Err(SpawnError::TooLarge);
    }
    let mut total = USER_STACK_PAGES;
    let mut entry_ok = false;
    for (i, s) in segments.iter().enumerate() {
        let size = s.pages.checked_mul(PAGE_SIZE).ok_or(SpawnError::BadRange)?;
        if s.vaddr % PAGE_SIZE != 0 || s.pages == 0 || s.bytes.len() as u64 > size || (s.flags.write && s.flags.exec) {
            return Err(SpawnError::BadSegment);
        }
        let end = s.vaddr.checked_add(size).ok_or(SpawnError::BadRange)?;
        if s.vaddr < USER_MIN || end > USER_END {
            return Err(SpawnError::BadRange);
        }
        if s.vaddr < STACK_REGION.end && STACK_REGION.start < end {
            return Err(SpawnError::Overlap);
        }
        // Föregående segment är redan kontrollerade, så deras slut flödar
        // inte över.
        for t in &segments[..i] {
            if s.vaddr < t.vaddr + t.pages * PAGE_SIZE && t.vaddr < end {
                return Err(SpawnError::Overlap);
            }
        }
        total = total.checked_add(s.pages).ok_or(SpawnError::TooLarge)?;
        if total > MAX_IMAGE_PAGES {
            return Err(SpawnError::TooLarge);
        }
        entry_ok |= s.flags.exec && (s.vaddr..end).contains(&entry);
    }
    if !entry_ok || !(USER_MIN..USER_END).contains(&entry) {
        return Err(SpawnError::BadEntry);
    }
    Ok(total)
}

/// Map `block` (at most one page) read-only at the process's random startup
/// address (`StackPlace`) while the process is being created (from
/// `spawn_with`'s `init`, before its first thread runs). Returns the address
/// for the first thread's `rdi`; programs must not assume it (docs/ABI.md,
/// "Process startup"). The page is counted in the process's pages and freed
/// with its address space.
pub fn map_startup(p: &Process, block: &[u8]) -> Result<u64, SpawnError> {
    if block.len() > PAGE_SIZE as usize {
        return Err(SpawnError::BadSegment);
    }
    let page = when_there_is_memory(p.account(), 1, || frame::alloc_for(p.account()).ok_or(SpawnError::NoMemory))?;
    // SAFETY: the page is newly allocated (zeroed) and ours, reached
    // writably through the HHDM; nothing else sees it yet.
    unsafe { core::ptr::copy_nonoverlapping(block.as_ptr(), mm::phys_to_virt(page.phys()), block.len()) };
    let mut page = Some(page);
    when_there_is_memory(p.account(), 1, || {
        // `map` gives it back when it fails.
        let Some(given) = page.take() else { return Ok(()) };
        p.space.map(p.place.startup, given, MapFlags::READ).map_err(|(e, back)| {
            page = Some(back);
            SpawnError::Map(e)
        })
    })
    .inspect_err(|_| {
        if let Some(page) = page.take() {
            frame::free_block(page);
        }
    })?;
    Ok(p.place.startup)
}

/// What `make` makes of `pages` pages for a new program. An ordinary one waits for memory that others can do without (`given_back`).
/// `make` changes nothing when it fails.
fn when_there_is_memory<T>(account: Account, pages: u64, make: impl FnMut() -> Result<T, SpawnError>) -> Result<T, SpawnError> {
    use crate::mm::given_back::{Need, wait_for};
    let short = |e: &SpawnError| account == Account::Apps && matches!(e, SpawnError::NoMemory | SpawnError::Map(mm::MapError::OutOfMemory));
    wait_for(Need::Pages(pages), short, &ending, make)
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Skapa en process: ny adressrymd, segmenten och en stack, och en tråd som
/// startar på `entry` i användarläge (på kärnan `cpu` om den anges).
///
/// Hela avbilden och ingångspunkten kontrolleras först (`check_image`),
/// innan något allokeras. Sidorna fylls via HHDM innan de mappas, så
/// användarkod är aldrig skrivbar i användarrymden (W^X; HHDM-aliaset är
/// bara kärnans, se docs/MEMORY.md). Vid fel släpps allt som hunnit skapas.
/// Only the self-tests start raw code this way; programs are ELF files.
#[cfg(feature = "selftest")]
pub fn spawn(name: &'static str, personality: Personality, segments: &[Segment], entry: u64, cpu: Option<usize>) -> Result<Arc<Process>, SpawnError> {
    spawn_with(Identity { name, personality, account: Account::Apps }, segments, entry, cpu, &|_| Ok(0))
}

/// What a new process is, besides its program.
#[derive(Clone, Copy)]
pub struct Identity {
    pub name: &'static str,
    pub personality: Personality,
    /// Whom its memory is for.
    pub account: Account,
}

#[cfg(feature = "selftest")]
impl Identity {
    /// An ordinary native program.
    pub fn native(name: &'static str) -> Identity {
        Identity { name, personality: Personality::Native, account: Account::Apps }
    }
}

/// Like `spawn`, but `init` runs on the new process before its first thread
/// starts (e.g. to give it capabilities) and returns the first thread's
/// argument (`rdi`).
pub fn spawn_with(
    identity: Identity,
    segments: &[Segment],
    entry: u64,
    cpu: Option<usize>,
    init: &dyn Fn(&Process) -> Result<u64, SpawnError>,
) -> Result<Arc<Process>, SpawnError> {
    spawn_filled(identity, segments, entry, cpu, init, None)
}

/// Fills page `page` (counted from 0) of segment `segment` after the
/// segment's own `bytes` were copied there: `process_spawn` copies the
/// image straight from a memory object (ADR-0030 section 2). The pointer is
/// a freshly allocated, zeroed page that only the kernel sees.
pub type Fill<'a> = &'a dyn Fn(usize, u64, *mut u8);

/// `spawn_with`, with segment contents from `fill` as well.
#[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "`check_image` has checked the range"))]
pub fn spawn_filled(
    identity: Identity,
    segments: &[Segment],
    entry: u64,
    cpu: Option<usize>,
    init: &dyn Fn(&Process) -> Result<u64, SpawnError>,
    fill: Option<Fill>,
) -> Result<Arc<Process>, SpawnError> {
    let Identity { name, personality, account } = identity;
    let pages = check_image(segments, entry)? + USER_STACK_PAGES;
    let place = StackPlace::random();
    let space = when_there_is_memory(account, pages, || fill_space(account, segments, place, fill))?;
    let family = crate::mm::try_arc(AtomicI32::new(0)).map_err(|_| SpawnError::NoMemory)?;
    let app = match crate::sched::current_process() {
        Some(starter) if personality == Personality::Linux => {
            crate::syslog::kernel(format_args!("guard: {} starts a Linux program {name}\n", starter.name));
            starter.app.clone()
        }
        _ => crate::mm::try_arc(AtomicU64::new(0)).map_err(|_| SpawnError::NoMemory)?,
    };
    let p = Process::new(name, personality, space, place, random_image(segments), family, app)?;
    let arg = init(&p)?;
    crate::sched::spawn_user(p.clone(), cpu, name, (entry, place.top, arg), start).map_err(SpawnError::Thread)?;
    Ok(p)
}

/// The memory of a new program: its image and a stack.
#[cfg_attr(not(feature = "selftest"), expect(clippy::arithmetic_side_effects, reason = "`check_image` has checked the range"))]
fn fill_space(account: Account, segments: &[Segment], place: StackPlace, fill: Option<Fill>) -> Result<Arc<AddressSpace>, SpawnError> {
    let space = AddressSpace::new_for(account).map_err(SpawnError::Map)?;
    for (k, s) in segments.iter().enumerate() {
        // Kontrollerat i `check_image`: `i * PAGE_SIZE` och `vaddr + i *
        // PAGE_SIZE` flödar inte över.
        for i in 0..s.pages {
            let page = frame::alloc_for(account).ok_or(SpawnError::NoMemory)?;
            let off = (i * PAGE_SIZE) as usize;
            let chunk = s.bytes.get(off..s.bytes.len().min(off + PAGE_SIZE as usize)).unwrap_or(&[]);
            // SAFETY: sidan är nyss allokerad (nollad), ägs av oss och nås
            // skrivbart via HHDM; inget annat ser den än.
            unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), mm::phys_to_virt(page.phys()), chunk.len()) };
            if let Some(f) = fill {
                f(k, i, mm::phys_to_virt(page.phys()));
            }
            space.map(s.vaddr + i * PAGE_SIZE, page, s.flags).map_err(|(e, page)| {
                frame::free_block(page);
                SpawnError::Map(e)
            })?;
        }
    }
    for i in 1..=USER_STACK_PAGES {
        let page = frame::alloc_for(account).ok_or(SpawnError::NoMemory)?;
        space.map(place.top - i * PAGE_SIZE, page, MapFlags::RW).map_err(|(e, page)| {
            frame::free_block(page);
            SpawnError::Map(e)
        })?;
    }
    Ok(space)
}

/// Where the first thread of a copied process starts ([`copy`]).
#[derive(Clone, Copy, Debug)]
pub struct Start {
    pub entry: u64,
    pub stack: u64,
    pub arg: u64,
}

impl Start {
    fn valid(self) -> bool {
        use crate::arch::paging::USER_END;
        use crate::mm::addrspace::USER_MIN;
        (USER_MIN..USER_END).contains(&self.entry) && (USER_MIN..=USER_END).contains(&self.stack) && self.stack.is_multiple_of(16)
    }
}

/// A process with the memory that `original` has now (`AddressSpace::copy`), and nothing else of it: no
/// capabilities, no redirection of system calls, one thread. `init` runs before that thread starts.
#[cfg(target_arch = "x86_64")]
pub fn copy(original: &Process, name: &'static str, start_at: Start, init: impl FnOnce(&Process) -> Result<(), SpawnError>) -> Result<Arc<Process>, SpawnError> {
    use crate::mm::addrspace::MapNewError;
    use crate::mm::given_back::Need;
    if !start_at.valid() {
        return Err(SpawnError::BadEntry);
    }
    // The copy may need a page of its own for each that the original can write to.
    let short = |e: &MapNewError| matches!(e, MapNewError::NoMemory | MapNewError::Map(crate::mm::MapError::OutOfMemory));
    let copied = crate::mm::given_back::wait_for(Need::AtMost(original.space.pages()), short, &|| original.status().is_some(), || original.space.copy(original.page_limit()));
    let space = copied.map_err(|e| match e {
        MapNewError::Map(e) => SpawnError::Map(e),
        MapNewError::Quota => SpawnError::TooLarge,
        MapNewError::BadRange | MapNewError::NoMemory => SpawnError::NoMemory,
    })?;
    let p = Process::new(name, original.personality, space, original.place, original.image.clone(), original.family.clone(), original.app.clone())?;
    // A copy of a confined process is confined the same way, before it runs its first instruction.
    p.given_up.store(original.given_up.load(Ordering::Relaxed), Ordering::Relaxed);
    p.makes_code.store(original.makes_code.load(Ordering::Acquire), Ordering::Release);
    init(&p)?;
    crate::sched::spawn_user(p.clone(), None, name, (start_at.entry, start_at.stack, start_at.arg), start).map_err(SpawnError::Thread)?;
    Ok(p)
}

/// En ny tråd i den nuvarande processen (systemanropet `thread_create`), som
/// startar på `entry` med `stack` som stackpekare och `arg` i första
/// argumentregistret. Programmet äger stacken (mappad med `mem_map`).
pub fn spawn_thread(entry: u64, stack: u64, arg: u64) -> Result<u64, ThreadError> {
    let p = crate::sched::current_process().ok_or(ThreadError::NoProcess)?;
    if !(Start { entry, stack, arg }).valid() {
        return Err(ThreadError::BadArgument);
    }
    // Platsen reserveras först, så att två samtidiga anrop inte båda kommer
    // förbi gränsen.
    if p.threads.fetch_add(1, Ordering::AcqRel) >= MAX_THREADS_PER_PROCESS {
        p.threads.fetch_sub(1, Ordering::AcqRel);
        return Err(ThreadError::TooMany);
    }
    match crate::sched::spawn_user(p.clone(), None, "user-thread", (entry, stack, arg), start) {
        Ok(id) => Ok(id),
        Err(_) => {
            p.threads.fetch_sub(1, Ordering::AcqRel);
            Err(ThreadError::TooMany)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThreadError {
    NoProcess,
    BadArgument,
    TooMany,
}

/// Processtrådens första kod i kärnan. Fångar inga värden (se modulens
/// kommentar): ingången hämtas från tråden i schemaläggaren.
fn start() {
    let Some((entry, stack, arg)) = crate::sched::current_user_start() else { return };
    // DOS-204 self-test: this one process enters user mode with a bad SS.
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if crate::sched::current_process().is_some_and(|p| p.name == crate::usertest::BAD_IRET) {
        // SAFETY: as `enter` below.
        unsafe { crate::arch::user::enter_with_bad_ss(entry, stack, arg) }
    }
    // SAFETY: tråden kör i processens rymd (schemaläggaren laddade CR3),
    // ingången ligger i användarhalvan (kontrollerat i `spawn`/
    // `spawn_thread`; är den inte mappad blir det ett sidfel i ring 3 som
    // avslutar processen), och schemaläggaren har satt trådens kärnstack.
    unsafe { crate::arch::user::enter(entry, stack, arg) }
}

/// Avsluta den nuvarande processen (systemanropet `exit`, eller kärnan när
/// ett systemanrop inte kan returnera). Övriga trådar avslutas vid sitt nästa
/// systemanrop eller avbrott i användarläge.
pub fn exit_current(status: ExitStatus) -> ! {
    if let Some(p) = crate::sched::current_process() {
        if p.finish(status) {
            crate::syslog::program_ended(&p, status);
            if status == ExitStatus::BadReturnAddress {
                bad_return(&p);
            }
        }
    }
    leave_thread()
}

/// The event for a program that ended with [`ExitStatus::BadReturnAddress`]: a fault without a
/// vector or a place.
fn bad_return(p: &Process) {
    use crate::event::{Event, EventId, Key, Severity};
    Event::new(EventId::UserFault, Severity::Warning)
        .with(Key::Pid, p.id)
        .with(Key::Program, p.name())
        .with(Key::Reason, "bad_return_address")
        .emit();
    // As in `user_fault`: no line for a fault the self-test announced.
    #[cfg(feature = "selftest")]
    if crate::usertest::quiet_fault() {
        return;
    }
    crate::syslog::kernel(format_args!("Process {} ({}) faulted: bad return address\n", p.id, p.name()));
}

/// Avsluta bara den nuvarande tråden (systemanropet `thread_exit`). Var
/// den den sista, slutar processen med kod 0 (se `leave_thread`).
pub fn exit_thread() -> ! {
    leave_thread()
}

/// Om den nuvarande processen har avslutats av en annan tråd: avsluta
/// den här tråden också. Anropas vid systemanrop och vid avbrott som
/// kom i användarläge, på trådens egen kärnstack.
pub fn check_killed() {
    if let Some(p) = crate::sched::current_process()
        && p.status().is_some()
    {
        drop(p);
        leave_thread()
    }
}

/// Räkna ned processens trådar och avsluta tråden. Ingen `Arc` på stacken.
///
/// **Den sista tråden sätter status (DOS-030).** Vem som är sist avgörs av
/// själva nedräkningen (compare-exchange), inte av en separat läsning före:
/// annars kunde två trådar båda läsa 2, båda hoppa över avslutet och lämna
/// processen med 0 trådar men utan status. Den sista sätter `Exited(0)`
/// *innan* den räknar ned till 0, så "0 trådar" betyder alltid att status är
/// satt. `finish` är först-till-kvarn, så en tidigare status (`exit` med kod,
/// fel i programmet) bevaras. Alla vägar ut ur en process går hit:
/// `thread_exit`, `exit`, `check_killed` och `user_fault`.
fn leave_thread() -> ! {
    if let Some(p) = crate::sched::current_process() {
        p.leave();
    }
    crate::sched::exit()
}

/// An exception in a program, for [`user_fault`].
#[derive(Clone, Copy)]
pub struct UserFault {
    pub vector: u64,
    /// The address itself, not what reports show.
    pub rip: u64,
    /// For a page fault: the address and the reason (a stable code).
    pub address: Option<(u64, &'static str)>,
}

/// Ett undantag i användarläge: logga och avsluta processen. Anropas från
/// undantagshanteraren (avbrott avstängda) på trådens kärnstack, aldrig
/// för undantag med egen IST-stack (NMI, dubbelfel, maskinkontroll), som
/// inte får lämnas genom ett trådbyte. Returnerar om det inte finns någon
/// process (då är felet kärnans).
pub fn user_fault(UserFault { vector, rip, address }: UserFault) {
    let Some(p) = crate::sched::current_process() else { return };
    let rip = p.fault_rip(rip);
    {
        use crate::event::{Event, EventId, Key, Severity};
        let mut ev = Event::new(EventId::UserFault, Severity::Warning)
            .with(Key::Pid, p.id)
            .with(Key::Program, p.name())
            .with(Key::Vector, vector)
            .addr(Key::Rip, rip);
        if let Some((addr, reason)) = address {
            ev = ev.addr(Key::Address, addr).with(Key::Reason, reason);
        }
        ev.emit();
    }
    // One console line, so a crash shows on the screen and in a serial or
    // CI log, not only in the 32-entry event log (DOS-202). No addresses:
    // those stay in the event (`log`). One line per process, since the
    // fault ends it. Self-test faults it provoked on purpose stay quiet.
    #[cfg(feature = "selftest")]
    if address.is_some() {
        *crate::usertest::LAST_FAULT.lock() = address;
    }
    #[cfg(feature = "selftest")]
    let quiet = crate::usertest::quiet_fault();
    #[cfg(not(feature = "selftest"))]
    let quiet = false;
    if !quiet {
        let name = crate::panic::exception_name(vector);
        match address {
            Some((_, reason)) => crate::println!("Process {} ({}) faulted: {} ({})", p.id, p.name(), name, reason),
            None => crate::println!("Process {} ({}) faulted: {}", p.id, p.name(), name),
        }
    }
    // Recorded before this thread leaves, so it is in place when the last
    // thread reports the end (`pci::process_gone`). Only the fault that set
    // the status; never waits (interrupts are off here).
    if p.finish(ExitStatus::Faulted(vector as u8))
        && let Some(mut slot) = p.fault.try_lock()
    {
        *slot = Some(Fault { rip, address });
    }
    drop(p);
    leave_thread()
}
