//! Flera processorkärnor (SMP) på x86_64.
//!
//! - **Per-CPU-data** (`PerCpu`): en post per kärna i en statisk tabell.
//!   GS-basen pekar på kärnans egen post, så `cpu_index()` är en enda
//!   minnesläsning (`gs:[0]`). Ingen `swapgs` behövs förrän ring 3 finns.
//! - **Start av övriga kärnor (AP)** via Limines MP-svar: kärnan får en adress
//!   att hoppa till. Den kör då på Limines stack och sidtabeller, i
//!   bootladdarens minne. Första som händer är därför att den byter till våra
//!   sidtabeller och en egen stack. BSP väntar tills alla har lämnat
//!   bootladdarens minne innan det återtas (`mm::reclaim_bootloader`).
//! - **TLB-shootdown:** när en mappning tas bort (`paging::unmap`) måste
//!   andra kärnor glömma den ur sina TLB:er. Avsändaren skickar ett IPI och
//!   väntar tills alla bekräftat. Den som väntar (på bekräftelser eller på
//!   ett lås, se `sync::Mutex`) hanterar samtidigt egna inkommande
//!   förfrågningar (`poll`), annars kunde två kärnor vänta på varandra för
//!   evigt med avbrott avstängda.

use super::{apic, cpu, gdt, idt};
use crate::cpu::Branches;
use core::sync::atomic::{AtomicU8, AtomicBool, AtomicU16, AtomicU32, AtomicU64, Ordering};

/// Samma gräns som låsens per-CPU-tillstånd (`sync`): fler kärnor startas inte (DOS-012).
pub const MAX_CPUS: usize = crate::sync::MAX_CPUS;

/// Räknare för avbrott per kärna (`irq`).
pub const IRQ_KINDS: [&str; 6] = ["timer", "keyboard", "com1", "tlb_ipi", "spurious", "resched_ipi"];
pub const IRQ_TIMER: usize = 0;
pub const IRQ_KEYBOARD: usize = 1;
pub const IRQ_COM1: usize = 2;
pub const IRQ_TLB: usize = 3;
pub const IRQ_SPURIOUS: usize = 4;
pub const IRQ_RESCHED: usize = 5;

#[repr(C)]
pub struct PerCpu {
    /// Måste ligga först: läses som `gs:[0]`.
    index: u32,
    pub online: AtomicBool,
    /// Kärnstacken systemanropet byter till (`gs:[8]`, samma som TSS:ens
    /// `rsp0`). Sätts av schemaläggaren före varje trådbyte.
    pub kernel_rsp: AtomicU64,
    /// Användarens `rsp` under systemanropets första instruktioner (`gs:[16]`).
    pub user_rsp: AtomicU64,
    clear_user_buffers: AtomicBool,
    clear_before_sleep: AtomicBool,
    ibpb: AtomicBool,
    fill_rsb: AtomicBool,
    /// What is done at each way in from a program (`cpu::ENTRY_IBRS` and the others). With IBRS, `spec_program` is what programs have
    /// instead in the same register. `refreshed` counts how often this was decided.
    pub(super) at_entry: AtomicU8,
    pub(super) spec_program: AtomicU32,
    refreshed: AtomicU32,
    /// `cpu::has_stibp`: 0 until this CPU has asked.
    pub(super) stibp: AtomicU8,
    /// The program that ran here last runs foreign code (`Branches::Guard`).
    guarded: AtomicBool,
    last_user: AtomicU64,
    /// The rest is for `isolation`: the value for CR3 that is the kernel's
    /// root of the loaded address space (0 = isolation is off), and the
    /// program's.
    pub(super) kernel_cr3: AtomicU64,
    pub(super) user_cr3: AtomicU64,
    /// The program's TLB entries go at the next return to it.
    pub(super) flush_user: AtomicBool,
    /// Top of the CPU's entry stack.
    pub(super) entry_stack: AtomicU64,
    pub irqs: [AtomicU64; IRQ_KINDS.len()],
}

/// Fältens platser, som systemanropets ingång (`user.rs`) läser via `gs`.
pub const PERCPU_KERNEL_RSP: usize = 8;
pub const PERCPU_USER_RSP: usize = 16;
pub(crate) const PERCPU_CLEAR_USER_BUFFERS: usize = core::mem::offset_of!(PerCpu, clear_user_buffers);
pub(super) const PERCPU_AT_ENTRY: usize = core::mem::offset_of!(PerCpu, at_entry);
pub(super) const PERCPU_SPEC_PROGRAM: usize = core::mem::offset_of!(PerCpu, spec_program);
pub(super) const PERCPU_KERNEL_CR3: usize = core::mem::offset_of!(PerCpu, kernel_cr3);
pub(super) const PERCPU_USER_CR3: usize = core::mem::offset_of!(PerCpu, user_cr3);
pub(super) const PERCPU_FLUSH_USER: usize = core::mem::offset_of!(PerCpu, flush_user);
pub(super) const PERCPU_ENTRY_STACK: usize = core::mem::offset_of!(PerCpu, entry_stack);
const _: () = assert!(core::mem::offset_of!(PerCpu, index) == 0);
const _: () = assert!(core::mem::offset_of!(PerCpu, kernel_rsp) == PERCPU_KERNEL_RSP);
const _: () = assert!(core::mem::offset_of!(PerCpu, user_rsp) == PERCPU_USER_RSP);

impl PerCpu {
    /// The kernel is protected from the program that ran here last, at each way in.
    pub(super) fn guards_entry(&self) -> bool {
        self.at_entry.load(Ordering::Relaxed) != cpu::ENTRY_OPEN
    }

    const fn new(index: u32) -> PerCpu {
        PerCpu {
            index,
            online: AtomicBool::new(false),
            kernel_rsp: AtomicU64::new(0),
            user_rsp: AtomicU64::new(0),
            clear_user_buffers: AtomicBool::new(false),
            clear_before_sleep: AtomicBool::new(false),
            ibpb: AtomicBool::new(false),
            fill_rsb: AtomicBool::new(false),
            at_entry: AtomicU8::new(cpu::ENTRY_OPEN),
            spec_program: AtomicU32::new(0),
            refreshed: AtomicU32::new(0),
            stibp: AtomicU8::new(0),
            guarded: AtomicBool::new(false),
            last_user: AtomicU64::new(0),
            kernel_cr3: AtomicU64::new(0),
            user_cr3: AtomicU64::new(0),
            flush_user: AtomicBool::new(false),
            entry_stack: AtomicU64::new(0),
            irqs: [const { AtomicU64::new(0) }; IRQ_KINDS.len()],
        }
    }
}

/// On pages of its own: a program's page tables have it too (`isolation`).
#[repr(C, align(4096))]
struct PerCpuTable([PerCpu; MAX_CPUS]);

/// The per-CPU table as a page-aligned range, for `paging::expose`.
pub(super) fn percpu_range() -> (u64, u64) {
    let start = &raw const PERCPU_TABLE as u64;
    (start, start + size_of::<PerCpuTable>() as u64)
}

static PERCPU: &[PerCpu; MAX_CPUS] = &PERCPU_TABLE.0;
static PERCPU_TABLE: PerCpuTable = PerCpuTable({
    let mut a = [const { PerCpu::new(0) }; MAX_CPUS];
    let mut i = 0;
    while i < MAX_CPUS {
        a[i] = PerCpu::new(i as u32);
        i += 1;
    }
    a
});

/// Antal kärnor som startats (inklusive BSP).
static ONLINE: AtomicU32 = AtomicU32::new(1);
/// Antal AP:er som lämnat bootladdarens minne (stack och sidtabeller).
static LEFT_BOOTLOADER: AtomicU32 = AtomicU32::new(0);
/// Antal AP:er som gått in i schemaläggaren (har sin tomgångstråd).
static IN_SCHED: AtomicU32 = AtomicU32::new(0);

/// Anropas av schemaläggaren när en AP har sin tomgångstråd. Efter det
/// allokerar AP:n inget mer på egen hand under uppstarten.
pub fn ap_in_scheduler() {
    IN_SCHED.fetch_add(1, Ordering::Release);
}

const GS_BASE: u32 = 0xC000_0101;

/// Sätt BSP:ns per-CPU-post. Körs tidigt (före allt som frågar `cpu_index`).
pub fn init_bsp() {
    cpu::wrmsr(GS_BASE, &PERCPU[0] as *const PerCpu as u64);
    PERCPU[0].online.store(true, Ordering::Relaxed);
    GS_READY.store(true, Ordering::Release);
}

/// Är GS-basen satt? Låsen (`sync`) frågar efter kärnans index redan innan
/// `init_bsp` körts, och då finns bara BSP.
static GS_READY: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "selftest")]
pub(super) fn entry_stack(cpu: usize) -> u64 {
    PERCPU[cpu].entry_stack.load(Ordering::Relaxed)
}

/// Den här kärnans index (0 = BSP).
#[inline]
pub fn cpu_index() -> usize {
    if !GS_READY.load(Ordering::Relaxed) {
        return 0;
    }
    let i: u32;
    // SAFETY: GS-basen pekar på en PerCpu-post (init_bsp / ap_main).
    unsafe { core::arch::asm!("mov {:e}, gs:[0]", out(reg) i, options(nostack, readonly, preserves_flags)) };
    i as usize
}

pub fn this_cpu() -> &'static PerCpu {
    &PERCPU[cpu_index()]
}

pub(crate) fn init_user_speculation() {
    let policy = cpu::user_speculation_policy();
    let local = this_cpu();
    local.ibpb.store(policy.ibpb, Ordering::Relaxed);
    local.fill_rsb.store(policy.fill_rsb, Ordering::Relaxed);
    local.clear_user_buffers.store(policy.clear_buffers, Ordering::Relaxed);
    local.clear_before_sleep.store(policy.clear_before_sleep, Ordering::Relaxed);
}

/// Clears the CPUs' buffers or does not, to measure what it costs. Only where they need it.
#[cfg(feature = "selftest")]
pub fn test_clearing(on: bool) {
    let policy = cpu::user_speculation_policy();
    for p in PERCPU {
        p.clear_user_buffers.store(on && policy.clear_buffers, Ordering::Relaxed);
        p.clear_before_sleep.store(on && policy.clear_before_sleep, Ordering::Relaxed);
    }
}

/// Whether this CPU clears its buffers before it sleeps.
#[inline]
pub(super) fn clears_before_sleep() -> bool {
    // The self-tests go this way on other CPUs too.
    this_cpu().clear_before_sleep.load(Ordering::Relaxed) || (cfg!(feature = "selftest") && cpu::pretends_ibrs())
}

/// The user has chosen speed before the barrier between programs (`barrier = "off"`).
static BARRIER_UNWANTED: AtomicBool = AtomicBool::new(false);

/// Whether CPUs that have the barrier issue it (IBPB, and the fill of the return buffer that goes with it). Before the other CPUs
/// start, or by `sched::set_barrier`.
pub fn want_barrier(on: bool) {
    BARRIER_UNWANTED.store(!on, Ordering::Relaxed);
}

pub fn barrier_unwanted() -> bool {
    BARRIER_UNWANTED.load(Ordering::Relaxed)
}

/// What the user has chosen, as `Branches`.
static BRANCHES: AtomicU8 = AtomicU8::new(Branches::Guard as u8);

pub fn branches() -> Branches {
    Branches::from_number(BRANCHES.load(Ordering::SeqCst).into()).unwrap_or(Branches::All)
}

/// Before the other CPUs start, and before the first program.
pub fn start_branches(who: Branches) {
    BRANCHES.store(who as u8, Ordering::SeqCst);
    crate::sync::without_interrupts(refresh_branches);
}

/// Whether `local` is to guard each entry, for the program that ran there last.
fn wants_guard(local: &PerCpu) -> bool {
    // Without the barrier, what a program taught the CPU is still there when the next one has it. Then it takes all of them.
    let has_barrier = local.ibpb.load(Ordering::Relaxed) || (cfg!(feature = "selftest") && cpu::pretends_ibrs());
    let barrier = has_barrier && !barrier_unwanted();
    match branches() {
        Branches::Off => false,
        Branches::All => true,
        Branches::Guard => local.guarded.load(Ordering::Relaxed) || !barrier,
    }
}

/// From now on the kernel is protected from these. When it returns true, that holds on every CPU: each changes its own when it gets a
/// `kick`.
pub fn set_branches(who: Branches) -> bool {
    BRANCHES.store(who as u8, Ordering::SeqCst);
    refresh_all_branches()
}

/// After a change of the choice, or of the barrier.
pub fn refresh_all_branches() -> bool {
    if cpu::way_in() == cpu::ENTRY_OPEN {
        return true;
    }
    let before: [u32; MAX_CPUS] = core::array::from_fn(|cpu| PERCPU[cpu].refreshed.load(Ordering::Acquire));
    crate::sync::without_interrupts(|| {
        refresh_branches();
        (0..MAX_CPUS).filter(|&cpu| cpu != cpu_index()).for_each(kick);
    });
    let me = cpu_index();
    let done = || {
        PERCPU.iter().zip(before).enumerate().all(|(cpu, (p, before))| {
            cpu == me || !p.online.load(Ordering::Acquire) || p.refreshed.load(Ordering::Acquire) != before
        })
    };
    let deadline = crate::arch::monotonic_ns() + 1_000_000_000;
    while !done() && crate::arch::monotonic_ns() < deadline {
        crate::sched::sleep_ms(1);
    }
    done()
}

/// This CPU's part. Interrupts are off.
pub(super) fn refresh_branches() {
    let local = this_cpu();
    if cpu::way_in() != cpu::ENTRY_OPEN {
        let wants = wants_guard(local);
        if !wants && local.guards_entry() && local.ibpb.load(Ordering::Relaxed) {
            // The barrier may have been off until now.
            cpu::ibpb(local.fill_rsb.load(Ordering::Relaxed));
        }
        super::user::guard_branches(local, wants);
    }
    local.refreshed.fetch_add(1, Ordering::Release);
}

/// A guest is about to run on this CPU: it gets no more to see of the kernel than a program does. Interrupts are off.
#[cfg(feature = "hypervisor")]
pub(crate) fn before_guest() {
    if this_cpu().clear_user_buffers.load(Ordering::Relaxed) {
        cpu::clear_buffers();
    }
}

/// A guest has just stopped running on this CPU, and may have taught it branches. Interrupts are off.
#[cfg(feature = "hypervisor")]
pub(crate) fn after_guest() {
    let way = this_cpu().at_entry.load(Ordering::Relaxed);
    if way != cpu::ENTRY_OPEN {
        cpu::restrict_branches(way);
    }
}

/// What a guarded system call does more than another one, in and out, whatever is chosen: to measure what a program loses by it, also after
/// the call. Nothing on a CPU without.
#[cfg(feature = "selftest")]
pub fn test_guarded_call() {
    let way = cpu::way_in();
    if way == cpu::ENTRY_OPEN {
        return;
    }
    crate::sync::without_interrupts(|| {
        cpu::restrict_branches(way);
        if !this_cpu().guards_entry() {
            cpu::free_branches(way);
        }
    });
}

/// Whether this CPU guards each entry now.
#[cfg(feature = "selftest")]
pub fn guards_entry() -> bool {
    this_cpu().guards_entry()
}

const fn user_domain_changed(previous: u64, next: u64) -> bool {
    previous != 0 && previous != next
}

#[cfg(feature = "selftest")]
const _: () = {
    assert!(!user_domain_changed(0, 1));
    assert!(!user_domain_changed(1, 1));
    assert!(user_domain_changed(1, 2));
};

/// Hardware test: what one IBPB (with the return-buffer fill where it goes with it) costs
/// on this CPU, in TSC ticks, averaged over 16; `None` when the policy issues none. The
/// HP 17-ak0xx (AMD E2-9000e) took 111 us per same-CPU IPC round trip (DOS-209).
#[cfg(feature = "selftest")]
pub(crate) fn ibpb_cost() -> Option<(bool, u64)> {
    crate::sync::without_interrupts(|| {
        let local = this_cpu();
        if !local.ibpb.load(Ordering::Relaxed) || barrier_unwanted() {
            return None;
        }
        let fill = local.fill_rsb.load(Ordering::Relaxed);
        let start = cpu::rdtsc();
        for _ in 0..16 {
            cpu::ibpb(fill);
        }
        Some((fill, cpu::rdtsc().wrapping_sub(start) / 16))
    })
}

/// Called by the scheduler with interrupts off. An intervening kernel or idle
/// thread leaves the last user domain recorded on this CPU. Under the scheduler's lock.
/// `guarded`: it runs foreign code.
pub(crate) fn switch_user_domain(pid: u64, guarded: bool) {
    let local = this_cpu();
    if local.ibpb.load(Ordering::Relaxed) && !barrier_unwanted() {
        let previous = local.last_user.load(Ordering::Relaxed);
        if user_domain_changed(previous, pid) {
            cpu::ibpb(local.fill_rsb.load(Ordering::Relaxed));
        }
        local.last_user.store(pid, Ordering::Relaxed);
    }
    // After the barrier: what the last program taught the CPU must be gone before the kernel goes unguarded.
    local.guarded.store(guarded, Ordering::Relaxed);
    if cpu::way_in() != cpu::ENTRY_OPEN && local.guards_entry() != wants_guard(local) {
        super::user::guard_branches(local, wants_guard(local));
    }
}

/// The next program on `cpu` gets the barrier whoever it is. Under the scheduler's lock, when no program runs there or
/// interrupts are off on it.
pub(crate) fn forget_user_domain(cpu: usize) {
    if let Some(p) = PERCPU.get(cpu) {
        p.last_user.store(u64::MAX, Ordering::Relaxed);
    }
}

pub fn count_irq(kind: usize) {
    this_cpu().irqs[kind].fetch_add(1, Ordering::Relaxed);
}

pub fn online_count() -> usize {
    ONLINE.load(Ordering::Acquire) as usize
}

/// Make core `cpu` reschedule now instead of at its next timer tick (a
/// thread it may run became ready). This core does so when it takes interrupts
/// again. Only for a core that is online. Takes no lock.
pub fn kick(cpu: usize) {
    if !PERCPU.get(cpu).is_some_and(|p| p.online.load(Ordering::Acquire)) {
        return;
    }
    if let Some(info) = crate::cpu::info(cpu) {
        apic::send_ipi(info.hw_id as u32, super::irq::VEC_RESCHED);
    }
}

/// Kärnor som är igång: (index, avbrott per slag i `IRQ_KINDS`). Identitet
/// och topologi finns i `crate::cpu::info`.
pub fn cpus() -> impl Iterator<Item = (usize, [u64; IRQ_KINDS.len()])> {
    PERCPU
        .iter()
        .enumerate()
        .filter(|(_, p)| p.online.load(Ordering::Acquire))
        .map(|(i, p)| (i, core::array::from_fn(|k| p.irqs[k].load(Ordering::Relaxed))))
}

/// Starta alla övriga kärnor och vänta (högst ~1 s) tills de lämnat
/// bootladdarens minne. Returnerar antal kärnor som är igång.
///
/// The first thread of every core gets the lowest indices, and the others come after them. So whoever looks for an idle
/// CPU from 0 finds a core of its own first. What they may do at the same time is the scheduler's business (`crate::sched::Sharing`).
pub fn start_aps(single_cpu: bool) -> usize {
    let topology = cpu::topology();
    let bits = topology.map_or(0, |t| t.thread_bits);
    let describe = |index: usize, apic: u32| {
        let mut info = crate::cpu::CpuInfo::new(index as u32, apic.into());
        if let Some(t) = topology {
            let below = |bits: u32| 1u32.checked_shl(bits).map_or(u32::MAX, |bit| bit - 1);
            info.thread_id = Some(apic & below(bits));
            info.core_id = Some((apic & t.package_bits.map_or(u32::MAX, below)) >> bits);
            info.package_id = t.package_bits.map(|bits| apic.checked_shr(bits).unwrap_or(0));
        }
        info
    };
    // CpuInfo registreras av BSP innan kärnan startas (se crate::cpu).
    // Registrering kan bara misslyckas vid fel index eller dubbel
    // registrering, och index delas ut här i ordning.
    let _ = crate::cpu::register(describe(0, apic::lapic_id()));
    let Some(mp) = crate::limine::MP.request.response() else { return 1 };
    let clock_available = apic::tsc_per_ms() != 0;
    if !clock_available && !single_cpu {
        crate::println!("Boot: AP startup skipped because the TSC is uncalibrated");
    }
    let core = |apic: u32| apic >> bits;
    let first_of_core = |info: &crate::limine::MpInfo| {
        let earlier = mp.cpus().map(|other| other.lapic_id).take_while(|&id| id != info.lapic_id);
        core(info.lapic_id) != core(mp.bsp_lapic_id) && !earlier.into_iter().any(|id| core(id) == core(info.lapic_id))
    };
    let others = || mp.cpus().filter(|info| info.lapic_id != mp.bsp_lapic_id);
    let order = others().filter(|info| first_of_core(info)).chain(others().filter(|info| !first_of_core(info)));
    let mut started = 0u32;
    let mut next = 1usize;
    for info in order {
        if single_cpu || !clock_available || next >= MAX_CPUS {
            park(info);
            continue;
        }
        // Resurserna först, registreringen sist (DOS-023): misslyckas något
        // parkeras kärnan utan att index `next` förbrukas, och nästa kärna får
        // samma index. Stackarna används så länge kärnan kör (startstacken
        // blir kärnans tomgångstråd), därför `leak` när allt lyckats.
        let Ok(stack) = crate::mm::stack::alloc(crate::sched::STACK_PAGES) else {
            park(info);
            continue;
        };
        // IST stacks (double fault, NMI, machine check) and last the entry
        // page (`gdt::init_cpu`). Held in a fixed
        // array, not a Vec: start_aps must not allocate from the heap for
        // bookkeeping, since that allocation had no failure path (DOS-036).
        // Fault injection for the `ap-alloc-fail` case: the first AP's second
        // IST stack, so that one already allocated must be given back too.
        let mut ist: [Option<crate::mm::stack::KernelStack>; gdt::IST_COUNT + 1] = [const { None }; gdt::IST_COUNT + 1];
        let mut complete = true;
        for (k, slot) in ist.iter_mut().enumerate() {
            let r = if crate::test::ap_alloc_fault() && next == 1 && k == 1 && PARKED.load(Ordering::Relaxed) == 0 {
                Err(crate::mm::stack::StackError::OutOfMemory)
            } else {
                crate::mm::stack::alloc(if k < gdt::IST_COUNT { IST_PAGES } else { 1 })
            };
            match r {
                Ok(s) => *slot = Some(s),
                Err(_) => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete || crate::cpu::register(describe(next, info.lapic_id)).is_err() {
            // Registration can only fail on a wrong index or a double
            // registration, and indices are handed out here in order. Give
            // everything back and park the CPU.
            crate::mm::stack::free(stack);
            for s in ist.into_iter().flatten() {
                crate::mm::stack::free(s);
            }
            park(info);
            continue;
        }
        AP_ARGS[next].stack.store(stack.leak(), Ordering::Relaxed);
        for (slot, s) in AP_ARGS[next].ist.iter().zip(ist.into_iter().flatten()) {
            let top = s.leak();
            super::paging::expose_stack(top);
            slot.store(top, Ordering::Relaxed);
        }
        for (other, slot) in SIBLINGS.iter().enumerate().take(next) {
            if crate::cpu::info(other).is_some_and(|other| core(other.hw_id as u32) == core(info.lapic_id)) {
                slot.fetch_or(1 << next, Ordering::Relaxed);
                SIBLINGS[next].fetch_or(1 << other, Ordering::Relaxed);
            }
        }
        // extra_argument är vårt att använda enligt protokollet. Kärnan läser
        // det först efter goto_address (release nedan).
        info.extra_argument.store(next as u64, Ordering::Relaxed);
        info.goto_address.store(ap_entry as *const () as u64, Ordering::Release);
        next += 1;
        started += 1;
    }
    // Vänta tills alla lämnat bootladdarens minne.
    // This wait must expire even if timer interrupts stop arriving.
    let deadline = super::monotonic_ns().saturating_add(1_000_000_000);
    while LEFT_BOOTLOADER.load(Ordering::Acquire) < started && super::monotonic_ns() < deadline {
        apic::check_step();
    }
    // Parkerade kärnor står kvar på Limines stack, GDT och IDT (DOS-015), och
    // ett NMI kan använda dem trots `cli`. Då återtas inget av bootladdarens
    // minne (alternativ B i granskningen).
    let departed = LEFT_BOOTLOADER.load(Ordering::Acquire);
    if departed < started {
        crate::println!("Boot: AP bootloader exit timed out: {departed}/{started}");
    }
    let parked = PARKED.load(Ordering::Acquire);
    BOOTLOADER_UNUSED.store(LEFT_BOOTLOADER.load(Ordering::Acquire) >= started && parked == 0, Ordering::Release);
    // Och tills de som startade är klara (uppstarten ska vara avslutad när
    // `BOOT_COMPLETE` loggas och testerna mäter minnet). Jämför med antalet vi
    // startade, inte med `ONLINE`: en AP kan ha lämnat bootladdaren men ännu
    // inte räknat upp `ONLINE`, och då skulle vi sluta vänta för tidigt.
    while IN_SCHED.load(Ordering::Acquire) < started && super::monotonic_ns() < deadline {
        apic::check_step();
    }
    let ready = IN_SCHED.load(Ordering::Acquire);
    if ready < started {
        crate::println!("Boot: AP scheduler entry timed out: {ready}/{started}");
    }
    online_count()
}

/// Sant om alla AP:er hann lämna bootladdarens minne (stack, sidtabeller, GDT
/// och IDT) före tidsgränsen och ingen kärna parkerades. Annars får minnet
/// inte återtas: en sen eller parkerad AP kan fortfarande använda det.
pub fn bootloader_memory_unused() -> bool {
    BOOTLOADER_UNUSED.load(Ordering::Acquire)
}

static BOOTLOADER_UNUSED: AtomicBool = AtomicBool::new(true);

/// En kärna vi inte använder (fler än `MAX_CPUS`, eller ingen plats för
/// stackar) stannar med avbrott avstängda. Den står kvar på Limines stack, GDT
/// och IDT, så bootladdarens minne återtas inte alls när någon kärna
/// parkerats (DOS-015, se `bootloader_memory_unused`). Att ge parkerade
/// kärnor egen stack och egna tabeller (alternativ A) är en senare förbättring.
fn park(info: &'static crate::limine::MpInfo) {
    PARKED.fetch_add(1, Ordering::Release);
    info.goto_address.store(ap_park as *const () as u64, Ordering::Release);
}

static PARKED: AtomicU32 = AtomicU32::new(0);
/// Per CPU, the others that are threads of the same core, as bits. Written before the
/// later one of each pair starts.
static SIBLINGS: [AtomicU16; MAX_CPUS] = [const { AtomicU16::new(0) }; MAX_CPUS];
const _: () = assert!(MAX_CPUS <= u16::BITS as usize);

/// The CPUs that share a core with `cpu`, as bits, without itself.
pub fn siblings(cpu: usize) -> u16 {
    SIBLINGS.get(cpu).map_or(0, |mask| mask.load(Ordering::Relaxed))
}

/// Antal parkerade kärnor (för självtest och `SMP_STARTED`).
/// How many cores the machine has, also those that do not run.
pub fn present_count() -> usize {
    crate::acpi::info().cpus as usize
}

pub fn parked_count() -> usize {
    PARKED.load(Ordering::Acquire) as usize
}

extern "C" fn ap_park(_info: &'static crate::limine::MpInfo) -> ! {
    loop {
        // SAFETY: stoppar bara den här kärnan.
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack)) };
    }
}

struct ApArgs {
    stack: AtomicU64,
    /// The IST stacks, and last the entry page.
    ist: [AtomicU64; gdt::IST_COUNT + 1],
}

/// Sidor per IST-stack (dubbelfel, NMI, maskinkontroll).
pub const IST_PAGES: u64 = 4;

static AP_ARGS: [ApArgs; MAX_CPUS] =
    [const { ApArgs { stack: AtomicU64::new(0), ist: [const { AtomicU64::new(0) }; gdt::IST_COUNT + 1] } }; MAX_CPUS];

/// Här börjar en AP, på Limines stack och sidtabeller. Byt till våra så fort
/// som möjligt och lämna aldrig något kvar i bootladdarens minne.
extern "C" fn ap_entry(info: &'static crate::limine::MpInfo) -> ! {
    let index = info.extra_argument.load(Ordering::Acquire) as usize;
    // Samma CPU-inställningar som BSP före bytet: NX (sidtabellerna använder
    // den) och PAT (bildbufferten är write-combining).
    cpu::enable_nx();
    cpu::set_pat(super::paging::PAT_VALUE);
    cpu::write_cr3(super::paging::root_phys());
    cpu::wrmsr(GS_BASE, &PERCPU[index] as *const PerCpu as u64);
    let top = AP_ARGS[index].stack.load(Ordering::Relaxed);
    super::switch_stack(top, ap_main)
}

extern "C" fn ap_main() -> ! {
    let index = cpu_index();
    // Egen GDT och IDT innan kärnan räknas som fri från bootladdaren: fram
    // till dess skulle ett NMI använda Limines tabeller (DOS-015).
    let ist = core::array::from_fn(|k| AP_ARGS[index].ist[k].load(Ordering::Relaxed));
    let entry = AP_ARGS[index].ist[gdt::IST_COUNT].load(Ordering::Relaxed);
    gdt::init_cpu(index, entry, ist);
    idt::load();
    cpu::enable_protections();
    super::isolation::init_cpu(entry);
    let same = super::user::init_cpu(false);
    LEFT_BOOTLOADER.fetch_add(1, Ordering::Release);
    if !same {
        // It never counts as online, so nobody waits for it or gives it work.
        crate::println!("Boot: CPU {index} is not used: its vector registers are not as the first one's");
        IN_SCHED.fetch_add(1, Ordering::Release);
        loop {
            // SAFETY: interrupts are off on this CPU, and nothing will need it again.
            unsafe { core::arch::asm!("hlt", options(nomem, nostack, preserves_flags)) };
        }
    }
    apic::init_ap();
    // The first core does the same meanwhile (`start_aps`).
    let until = cpu::rdtsc().saturating_add(apic::tsc_per_ms());
    while cpu::rdtsc() < until {
        apic::check_step();
    }
    super::clock_speed::start(index);
    PERCPU[index].online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
    crate::sched::ap_idle()
}

// ---- Tidsgränser utan avbrott ----

/// En tidsgräns som fungerar med avbrott avstängda (timerns tick räknas inte
/// då, åtminstone inte på den här kärnan): TSC, mätt mot PIT vid start. Innan
/// TSC mätts räknas varv i stället (grovt, bara tidig uppstart).
struct Deadline {
    tsc_end: u64,
    spins_left: u64,
}

impl Deadline {
    fn after_ms(ms: u64) -> Deadline {
        let per_ms = apic::tsc_per_ms();
        let tsc_end = if per_ms == 0 { 0 } else { cpu::rdtsc().saturating_add(per_ms.saturating_mul(ms)) };
        Deadline { tsc_end, spins_left: ms.saturating_mul(100_000) }
    }

    fn passed(&mut self) -> bool {
        if self.tsc_end != 0 {
            return cpu::rdtsc() >= self.tsc_end;
        }
        self.spins_left = self.spins_left.saturating_sub(1);
        self.spins_left == 0
    }
}

/// Vänta ungefär `ms` millisekunder utan avbrott och utan lås (panik, test).
pub fn delay_ms(ms: u64) {
    let mut d = Deadline::after_ms(ms);
    while !d.passed() {
        core::hint::spin_loop();
    }
}

/// Upptäcker att något *står still*, inte att det tar tid: tidsgränsen börjar
/// om varje gång det observerade läget ändras. Med många virtuella kärnor på
/// få värdkärnor (CI) kan en kö av shootdowns ta många sekunder utan att
/// något är fel. Bara ett läge som inte ändrats på hela tidsgränsen räknas
/// som att en kärna inte svarar.
struct Stall {
    /// Tidsgränsen i klockans enheter (TSC-steg, eller anrop före kalibrering).
    limit: u64,
    seen: (u64, u64),
    changed_at: u64,
    /// Ingen TSC-kalibrering än: räkna anrop i stället (grovt, tidig uppstart).
    calls: Option<u64>,
}

impl Stall {
    fn new(ms: u64, state: (u64, u64)) -> Stall {
        let per_ms = apic::tsc_per_ms();
        if per_ms == 0 {
            Stall { limit: ms.saturating_mul(100_000), seen: state, changed_at: 0, calls: Some(0) }
        } else {
            Stall { limit: per_ms.saturating_mul(ms), seen: state, changed_at: cpu::rdtsc(), calls: None }
        }
    }

    /// Sant om `state` varit oförändrat i hela tidsgränsen.
    fn stalled(&mut self, state: (u64, u64)) -> bool {
        let now = match &mut self.calls {
            Some(n) => {
                *n += 1;
                *n
            }
            None => cpu::rdtsc(),
        };
        self.stalled_at(state, now)
    }

    /// Samma sak med en given tidpunkt (för självtestet, som då inte beror
    /// på hur värden schemalägger den virtuella kärnan).
    fn stalled_at(&mut self, state: (u64, u64), now: u64) -> bool {
        if state != self.seen {
            self.seen = state;
            self.changed_at = now;
            return false;
        }
        now.saturating_sub(self.changed_at) >= self.limit
    }
}

/// Självtest av `Stall` (som shootdownens tidsgränser bygger på).
///
/// Logiken provas med en påhittad klocka, så att resultatet inte beror på
/// värden: i QEMU kan den virtuella kärnan stå still i flera millisekunder
/// mellan två instruktioner, och ett test som krävde att *mindre* än
/// tidsgränsen förflutit mellan två rader underkändes ibland i CI. Kraven:
/// ett läge som ändras hela tiden ger aldrig stopp, även när den totala
/// väntan är många gånger tidsgränsen; ett läge som står still ger stopp
/// precis vid tidsgränsen men inte ett steg före. Med riktig klocka provas
/// bara riktningen som en fördröjning inte kan göra falsk: står läget still
/// längre än tidsgränsen blir det stopp.
#[cfg(feature = "selftest")]
pub fn stall_check() -> bool {
    const LIMIT: u64 = 100;
    let mut s = Stall { limit: LIMIT, seen: (0, 0b10), changed_at: 0, calls: None };
    let mut moving = true;
    for i in 1..=8u64 {
        moving &= !s.stalled_at((i, 0b10), i * (LIMIT - 1));
    }
    let last = 8 * (LIMIT - 1);
    let not_yet = !s.stalled_at((8, 0b10), last + LIMIT - 1);
    let still = s.stalled_at((8, 0b10), last + LIMIT);
    // Ändrad bitmask räknas också som rörelse.
    let mask_moves = !s.stalled_at((8, 0b00), last + 10 * LIMIT);
    let mut real = Stall::new(5, (0, 0b10));
    delay_ms(6);
    let real_still = real.stalled((0, 0b10));
    moving && not_yet && still && mask_moves && real_still
}

// ---- TLB-shootdown ----

/// Pågående förfrågan: adressintervall och vilka kärnor som inte bekräftat.
static TLB_BUSY: AtomicBool = AtomicBool::new(false);
static TLB_START: AtomicU64 = AtomicU64::new(0);
static TLB_PAGES: AtomicU64 = AtomicU64::new(0);
static TLB_PENDING: AtomicU64 = AtomicU64::new(0);
/// Löpnummer för förfrågningar: ändras det har kön kommit framåt.
static TLB_SEQ: AtomicU64 = AtomicU64::new(0);
/// Kärnorna som inte svarade när en shootdown gav upp (för testet och
/// felmeddelandet). 0 = har inte hänt.
static TLB_TIMEOUT_MASK: AtomicU64 = AtomicU64::new(0);

/// Så länge får en shootdown stå helt still (ingen ny bekräftelse, ingen ny
/// förfrågan i kön) innan kärnan stoppas. Ingen kärna har normalt avbrotten
/// avstängda i närheten av så länge: lås hålls kort och alla väntslingor
/// svarar (`poll`).
pub const SHOOTDOWN_TIMEOUT_MS: u64 = 2000;

/// Låt alla kärnor glömma `pages` sidor från `start` ur sina TLB:er, den egna
/// också, innan funktionen returnerar.
///
/// **Ingen flytt mellan kärnor (DOS-020).** Hela operationen, från den egna
/// invalideringen till sista bekräftelsen, körs med avbrott avstängda
/// (`IrqGuard`), så tråden kan inte byta kärna mitt i: kärnan som räknas som
/// "jag" i masken är den som invaliderat sin egen TLB och den som skickar IPI:t.
/// Anroparen (`paging::unmap`) håller dessutom samma skydd runt både
/// borttagningen och shootdownen.
///
/// **Tidsgräns (DOS-024).** Står det still i `SHOOTDOWN_TIMEOUT_MS` stoppas
/// kärnan (`tlb_shootdown_timeout`, med de kärnor som inte svarat). "Still"
/// betyder: i kön ingen ny förfrågan och ingen ny bekräftelse, i väntan på
/// bekräftelser ingen ny bekräftelse. Tidigare räknades hela väntan, och med
/// 16 kärnor som turades om (låset är inte rättvist) kunde en kärna vänta mer
/// än 2 s i kön fast alla svarade, och stoppa systemet och peka ut kärnor
/// som inte gjort något fel.
/// Funktionen returnerar aldrig utan att alla bekräftat, så anroparen kan
/// aldrig frigöra en sida som någon kärna fortfarande kan nå. Felvägen tar
/// inga lås (se `panic`), eftersom kärnan som inte svarar kan hålla vilket
/// lås som helst.
/// Shootdowns started since boot (all cores), for tests (DOS-037).
static SHOOTDOWNS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "selftest")]
pub fn shootdowns() -> u64 {
    SHOOTDOWNS.load(core::sync::atomic::Ordering::Relaxed)
}

pub fn tlb_shootdown(start: u64, pages: u64) {
    tlb_shootdown_on(u64::MAX, start, pages);
}

/// `tlb_shootdown` for the CPUs in `cpus` (bit = index) and this one. The caller knows that no other can
/// have these translations.
pub fn tlb_shootdown_on(cpus: u64, start: u64, pages: u64) {
    SHOOTDOWNS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let _irq = crate::sync::IrqGuard::new();
    let me = cpu_index();
    invalidate(start, pages);
    if online_count() < 2 || cpus & !(1 << me) == 0 {
        return;
    }
    let queue = || (TLB_SEQ.load(Ordering::Acquire), TLB_PENDING.load(Ordering::Acquire));
    let mut stall = Stall::new(SHOOTDOWN_TIMEOUT_MS, queue());
    while TLB_BUSY.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        poll();
        let now = queue();
        if stall.stalled(now) {
            // Förfrågan som står först svarar inte: alla som väntar på den.
            shootdown_timeout(now.1);
        }
        core::hint::spin_loop();
    }
    let mut mask = 0u64;
    for (i, p) in PERCPU.iter().enumerate() {
        if i != me && cpus & (1 << i) != 0 && p.online.load(Ordering::Acquire) {
            mask |= 1 << i;
        }
    }
    TLB_START.store(start, Ordering::Relaxed);
    TLB_PAGES.store(pages, Ordering::Relaxed);
    TLB_PENDING.store(mask, Ordering::Release);
    TLB_SEQ.fetch_add(1, Ordering::AcqRel);
    if cpus == u64::MAX {
        apic::send_ipi_all_but_self(super::irq::VEC_TLB);
    } else {
        for info in (0..PERCPU.len()).filter(|i| mask & (1 << i) != 0).filter_map(crate::cpu::info) {
            apic::send_ipi(info.hw_id as u32, super::irq::VEC_TLB);
        }
    }
    // Varje bekräftelse startar om tidsgränsen; en kärna som aldrig svarar
    // stoppar systemet senast `SHOOTDOWN_TIMEOUT_MS` efter den sista som gjorde det.
    let mut stall = Stall::new(SHOOTDOWN_TIMEOUT_MS, (0, mask));
    loop {
        let pending = TLB_PENDING.load(Ordering::Acquire);
        if pending == 0 {
            break;
        }
        if stall.stalled((0, pending)) {
            shootdown_timeout(pending);
        }
        core::hint::spin_loop();
    }
    // Avbrotten har varit avstängda hela tiden: samma kärna. Kontrollen är
    // billig och gör antagandet synligt.
    if cpu_index() != me {
        crate::panic::bug(crate::panic::Bug::ShootdownMigrated);
    }
    TLB_BUSY.store(false, Ordering::Release);
}

/// Stoppa kärnan: någon kärna bekräftade inte en shootdown. Fortsätter aldrig
/// (minnet som skulle frigöras får aldrig återanvändas).
fn shootdown_timeout(missing: u64) -> ! {
    TLB_TIMEOUT_MASK.store(missing, Ordering::SeqCst);
    crate::panic::bug_with(crate::panic::Bug::TlbShootdownTimeout, format_args!("cpus_not_responding={:#x}", missing))
}

/// Kärnorna som inte svarade senast en shootdown gav upp (0 = aldrig).
pub fn shootdown_timeout_mask() -> u64 {
    TLB_TIMEOUT_MASK.load(Ordering::SeqCst)
}

/// This CPU forgets `pages` pages from `start`. Interrupts off.
fn invalidate(start: u64, pages: u64) {
    for i in 0..pages {
        cpu::invlpg(start + i * 4096);
    }
    if start < super::paging::USER_END {
        super::isolation::forget_user();
    }
}

/// Hantera en väntande shootdown-förfrågan till den här kärnan, om det finns
/// en. Anropas från IPI:t och från alla väntslingor med avbrott avstängda.
/// Läsning, invalidering och bekräftelse sker utan avbrott (DOS-020): ett
/// avbrott kan inte komma emellan, och tråden kan inte byta kärna så att en
/// annan kärnas bit bekräftas.
pub fn poll() {
    let _irq = crate::sync::IrqGuard::new();
    let bit = 1u64 << cpu_index();
    if TLB_PENDING.load(Ordering::Acquire) & bit == 0 {
        return;
    }
    invalidate(TLB_START.load(Ordering::Relaxed), TLB_PAGES.load(Ordering::Relaxed));
    TLB_PENDING.fetch_and(!bit, Ordering::AcqRel);
}

/// Den här kärnan slutar för gott (`halt`, panik): den använder inga
/// mappningar mer, så den räknas inte längre och en väntande shootdown
/// behöver inte vänta på den.
pub fn go_offline() {
    let i = cpu_index();
    PERCPU[i].online.store(false, Ordering::Release);
    TLB_PENDING.fetch_and(!(1u64 << i), Ordering::AcqRel);
}

// ---- Panik: stoppa övriga kärnor (DOS-021) ----

/// Kärnor som stoppats av panik-NMI:t.
static STOPPED: AtomicU32 = AtomicU32::new(0);

/// Skicka NMI till alla andra kärnor som är igång och vänta (högst 100 ms)
/// tills de stoppat. Bara riktade NMI till kärnor vi själva startat (inte
/// parkerade, som står på Limines tabeller). Tar inga lås. Returnerar
/// (stoppade, förväntade).
pub fn stop_other_cpus() -> (u32, u32) {
    let me = cpu_index();
    let mut expected = 0;
    for (i, p) in PERCPU.iter().enumerate() {
        if i == me || !p.online.load(Ordering::Acquire) {
            continue;
        }
        if let Some(info) = crate::cpu::info(i) {
            apic::send_nmi(info.hw_id as u32);
            expected += 1;
        }
    }
    let mut d = Deadline::after_ms(100);
    while STOPPED.load(Ordering::Acquire) < expected && !d.passed() {
        core::hint::spin_loop();
    }
    (STOPPED.load(Ordering::Acquire).min(expected), expected)
}

/// Stoppa den här kärnan för gott (en annan kärna har panik). Från NMI:t:
/// fler NMI blockeras tills `iretq`, som aldrig kommer.
pub fn stop_this_cpu() -> ! {
    // SAFETY: stänger bara av avbrotten på den här kärnan.
    unsafe { core::arch::asm!("cli", options(nomem, nostack)) };
    go_offline();
    STOPPED.fetch_add(1, Ordering::AcqRel);
    loop {
        // SAFETY: stoppar bara den här kärnan.
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack)) };
    }
}
