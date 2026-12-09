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

use crate::mm::addrspace::AddressSpace;
use crate::mm::{self, MapError, MapFlags, PAGE_SIZE, frame};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Användarstackens topp. Stacken växer nedåt, med en omappad sida under
/// som skydd (ett spill ger sidfel och avslutar processen).
pub const USER_STACK_TOP: u64 = 0x0000_7FFF_FFF0_0000;
pub const USER_STACK_PAGES: u64 = 4;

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
}

impl ExitStatus {
    // Kodning i ett u64: typ i bit 32-39, värde i bit 0-31. 0 = kör.
    fn encode(self) -> u64 {
        match self {
            ExitStatus::Exited(c) => (1 << 32) | c as u64,
            ExitStatus::Faulted(v) => (2 << 32) | v as u64,
            ExitStatus::BadReturnAddress => 3 << 32,
        }
    }

    fn decode(v: u64) -> Option<ExitStatus> {
        match v >> 32 {
            1 => Some(ExitStatus::Exited(v as u32)),
            2 => Some(ExitStatus::Faulted(v as u8)),
            3 => Some(ExitStatus::BadReturnAddress),
            _ => None,
        }
    }
}

pub struct Process {
    pub id: u64,
    space: Arc<AddressSpace>,
    status: AtomicU64,
    /// Trådar som inte avslutats än. Processen är slut när status är satt
    /// och den här är 0.
    threads: AtomicU32,
}

/// Högst så många trådar per process.
pub const MAX_THREADS_PER_PROCESS: u32 = 16;
/// Högst så många sidor (kod, stackar och `mem_map`) per process: 64 MiB.
pub const MAX_PAGES_PER_PROCESS: u64 = 16 * 1024;
/// Högst så många sidor i ett `mem_map`.
pub const MAX_MAP_PAGES: u64 = 4096;

impl Process {
    pub fn space(&self) -> &Arc<AddressSpace> {
        &self.space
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

    /// Första avslutet gäller (två trådar kan avsluta samtidigt). Övriga
    /// trådar ser statusen och avslutas vid nästa systemanrop eller avbrott
    /// i användarläge (`check_killed`).
    fn finish(&self, s: ExitStatus) {
        let _ = self.status.compare_exchange(0, s.encode(), Ordering::AcqRel, Ordering::Acquire);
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
    /// Segmentet ryms inte i sina sidor eller ligger inte sidjusterat.
    BadSegment,
    Thread(crate::sched::SpawnError),
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Skapa en process: ny adressrymd, segmenten och en stack, och en tråd som
/// startar på `entry` i användarläge (på kärnan `cpu` om den anges).
///
/// Sidorna fylls via HHDM innan de mappas, så användarkod är aldrig
/// skrivbar i användarrymden (W^X; HHDM-aliaset är bara kärnans, se
/// docs/MEMORY.md). Vid fel släpps allt som hunnit skapas.
pub fn spawn(name: &'static str, segments: &[Segment], entry: u64, cpu: Option<usize>) -> Result<Arc<Process>, SpawnError> {
    let space = AddressSpace::new().map_err(SpawnError::Map)?;
    for s in segments {
        if s.vaddr % PAGE_SIZE != 0 || s.bytes.len() as u64 > s.pages * PAGE_SIZE {
            return Err(SpawnError::BadSegment);
        }
        for i in 0..s.pages {
            let page = frame::alloc().ok_or(SpawnError::NoMemory)?;
            let off = (i * PAGE_SIZE) as usize;
            let chunk = s.bytes.get(off..s.bytes.len().min(off + PAGE_SIZE as usize)).unwrap_or(&[]);
            // SAFETY: sidan är nyss allokerad (nollad), ägs av oss och nås
            // skrivbart via HHDM; inget annat ser den än.
            unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), mm::phys_to_virt(page.phys()), chunk.len()) };
            space.map(s.vaddr + i * PAGE_SIZE, page, s.flags).map_err(|(e, page)| {
                frame::free_block(page);
                SpawnError::Map(e)
            })?;
        }
    }
    for i in 1..=USER_STACK_PAGES {
        let page = frame::alloc().ok_or(SpawnError::NoMemory)?;
        space.map(USER_STACK_TOP - i * PAGE_SIZE, page, MapFlags::RW).map_err(|(e, page)| {
            frame::free_block(page);
            SpawnError::Map(e)
        })?;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let p = Arc::new(Process { id, space, status: AtomicU64::new(0), threads: AtomicU32::new(1) });
    crate::sched::spawn_user(p.clone(), cpu, name, (entry, USER_STACK_TOP, 0), start).map_err(SpawnError::Thread)?;
    Ok(p)
}

/// En ny tråd i den nuvarande processen (systemanropet `thread_create`), som
/// startar på `entry` med `stack` som stackpekare och `arg` i första
/// argumentregistret. Programmet äger stacken (mappad med `mem_map`).
pub fn spawn_thread(entry: u64, stack: u64, arg: u64) -> Result<u64, ThreadError> {
    use crate::arch::paging::USER_END;
    use crate::mm::addrspace::USER_MIN;
    let p = crate::sched::current_process().ok_or(ThreadError::NoProcess)?;
    if !(USER_MIN..USER_END).contains(&entry) || !(USER_MIN..=USER_END).contains(&stack) || stack % 16 != 0 {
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
        p.finish(status);
    }
    leave_thread()
}

/// Avsluta bara den nuvarande tråden (systemanropet `thread_exit`). Var
/// den den sista, slutar processen med kod 0.
pub fn exit_thread() -> ! {
    if let Some(p) = crate::sched::current_process()
        && p.threads() == 1
    {
        p.finish(ExitStatus::Exited(0));
    }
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
fn leave_thread() -> ! {
    if let Some(p) = crate::sched::current_process() {
        p.threads.fetch_sub(1, Ordering::AcqRel);
    }
    crate::sched::exit()
}

/// Ett undantag i användarläge: logga och avsluta processen. Anropas från
/// undantagshanteraren (avbrott avstängda) på trådens kärnstack, aldrig
/// för undantag med egen IST-stack (NMI, dubbelfel, maskinkontroll), som
/// inte får lämnas genom ett trådbyte. Returnerar om det inte finns någon
/// process (då är felet kärnans).
pub fn user_fault(vector: u64, rip: u64, address: Option<(u64, &'static str)>) {
    let Some(p) = crate::sched::current_process() else { return };
    {
        use crate::event::{Event, EventId, Key, Severity};
        let mut ev = Event::new(EventId::UserFault, Severity::Warning)
            .with(Key::Pid, p.id)
            .with(Key::Vector, vector)
            .addr(Key::Rip, rip);
        if let Some((addr, reason)) = address {
            ev = ev.addr(Key::Address, addr).with(Key::Reason, reason);
        }
        ev.emit();
    }
    p.finish(ExitStatus::Faulted(vector as u8));
    drop(p);
    leave_thread()
}
