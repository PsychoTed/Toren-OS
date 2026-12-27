//! Egen GDT och TSS, en uppsättning per processorkärna.
//!
//! Limines GDT ligger i bootladdarens minne, så vi byter till en egen. Den har
//! kärnans segment, användarlägets segment (ring 3) och kärnans TSS.
//!
//! **TSS per kärna.** TSS:en säger vilken stack processorn byter till:
//! - `rsp0`: när ett avbrott eller undantag kommer i användarläge. Sätts av
//!   schemaläggaren till den körande trådens kärnstack (`set_kernel_stack`).
//! - IST 1: dubbelfel (ett stackspill förstör den vanliga stacken).
//! - IST 2: NMI (DOS-025). Ett NMI kan komma var som helst, även i
//!   systemanropets första instruktioner, innan kärnstacken laddats, eller
//!   precis före `sysret` när `rsp` redan är användarens. Därför aldrig på den
//!   stack som råkar vara aktiv.
//! - IST 3: maskinkontroll (#MC), av samma skäl.
//!
//! Every CPU has an **entry page** (`EntryPage`) with its GDT, its TSS and, in
//! the rest of the page, its entry stack: what a program's page tables must
//! have when those lack the kernel (`isolation`). There `rsp0` is the top of
//! that stack, always, and the entry code moves on to the thread's kernel
//! stack by itself. The BSP starts on a static GDT and TSS, until there is
//! memory management.
//!
//! **The order of the selectors** is bound by `syscall`/`sysret` (the STAR
//! register): kernel data directly after kernel code, and for `sysret` a base
//! where base + 0 is 32-bit user code, base + 8 user data and base + 16
//! 64-bit user code.
//!
//! **The user's selectors are the ones of Linux** (0x23, 0x2b and 0x33 with
//! RPL 3): programs can see and store them, and programs that have both 32-bit
//! and 64-bit code jump between the two by number. The slot for 32-bit user
//! code (0x20) and the one for its data segment (0x60) are empty, so that a
//! selector there raises #GP, except while a thread that has asked for 32-bit
//! code runs on the CPU (`compat`). Slots 0x18 and 0x48-0x58 are not used.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap: u16,
}

/// Ingen I/O-bitmapp (`iomap` efter TSS:ens slut): användarläget får aldrig
/// röra I/O-portar.
const TSS_EMPTY: Tss = Tss { _r0: 0, rsp: [0; 3], _r1: 0, ist: [0; 7], _r2: 0, _r3: 0, iomap: 104 };
static mut TSS: Tss = TSS_EMPTY;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
/// 32-bit user code (`compat`). Empty for every thread that has not asked for it.
pub const USER_CS32: u16 = 0x20 | 3;
/// Användarlägets data/stack (RPL 3).
pub const USER_DS: u16 = 0x28 | 3;
/// Användarlägets kod, 64-bitar (RPL 3).
pub const USER_CS: u16 = 0x30 | 3;
const TSS_SEL: u16 = 0x38;
/// A 32-bit data segment with a base that the thread has chosen (`compat`), empty like `USER_CS32`.
/// Entry 12 is the first of the three that Linux gives out for this.
pub const USER_TLS32: u16 = 0x60 | 3;

/// IST-platser (1-baserade, som i IDT:n).
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;
pub const IST_MACHINE_CHECK: u8 = 3;
/// Antal IST-stackar varje kärna har.
pub const IST_COUNT: usize = 3;

const GDT_LEN: usize = 13;
const _: () = assert!(USER_TLS32 as usize / 8 + 1 == GDT_LEN);
/// `USER_CS32` while it is there: 32-bit code, DPL 3.
const CODE32: u64 = 0x00CF_FB00_0000_FFFF;
const USER_DATA: u64 = 0x00CF_F300_0000_FFFF;
/// The accessed bits are set already, so the CPU never writes to the table to
/// set them.
const GDT_TEMPLATE: [u64; GDT_LEN] = [
    0,
    0x00AF_9B00_0000_FFFF, // kärnkod, 64-bitar, DPL 0
    0x00CF_9300_0000_FFFF, // kärndata, DPL 0
    0,                     // not used
    0,                     // 32-bit user code (USER_CS32), see `set_compat`
    USER_DATA,             // användardata, DPL 3
    0x00AF_FB00_0000_FFFF, // användarkod, 64-bitar, DPL 3
    0,                     // TSS (låg del), fylls i av load
    0,                     // TSS (hög del)
    0,                     // not used
    0,                     // not used
    0,                     // not used
    0,                     // data for 32-bit code (USER_TLS32), see `set_compat`
];
static mut GDT: [u64; GDT_LEN] = GDT_TEMPLATE;

/// Adressen till varje kärnas TSS (0 = inte laddad än), för `set_kernel_stack`.
static TSS_OF: [AtomicU64; super::smp::MAX_CPUS] = [const { AtomicU64::new(0) }; super::smp::MAX_CPUS];

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

/// BSP:s GDT och TSS (statiska). IST-stackarna sätts i `set_ist_bsp` när
/// minneshanteringen finns.
pub fn init() {
    TSS_OF[0].store(&raw const TSS as u64, Ordering::Release);
    // SAFETY: körs en gång på BSP vid start; GDT och TSS är statiska.
    unsafe { load(&mut *(&raw mut GDT), &raw const TSS as u64) };
}

/// The start of a CPU's entry page. The entry stack grows down from its end,
/// and needs a frame with all registers, twice at most.
#[repr(C, align(16))]
struct EntryPage {
    gdt: [u64; GDT_LEN],
    tss: Tss,
}

/// The CPU's own GDT and TSS, in its entry page (one page, `entry_top` is its
/// end), with its IST stacks (tops, in the order of `IST_*`). Once per CPU, on
/// that CPU, interrupts off.
pub fn init_cpu(index: usize, entry_top: u64, tops: [u64; IST_COUNT]) {
    let page = (entry_top - crate::mm::PAGE_SIZE) as *mut EntryPage;
    let mut tss = TSS_EMPTY;
    for (i, top) in tops.into_iter().enumerate() {
        tss.ist[i] = top;
    }
    if super::isolation::on() {
        tss.rsp[0] = entry_top;
    }
    // SAFETY: the page is this CPU's, mapped, leaked (never freed) and not in
    // use yet; the entry stack is used only once the TSS is loaded.
    unsafe {
        page.write(EntryPage { gdt: GDT_TEMPLATE, tss });
        let tss = &raw const (*page).tss as u64;
        TSS_OF[index].store(tss, Ordering::Release);
        load(&mut *(&raw mut (*page).gdt), tss);
    }
}

/// Stacken processorn byter till när ett avbrott, undantag eller
/// systemanrop kommer i användarläge på kärnan `cpu`. Anropas av
/// schemaläggaren med avbrott avstängda, före varje trådbyte.
/// With isolation the CPU always changes to its entry stack instead.
pub fn set_kernel_stack(cpu: usize, top: u64) {
    if super::isolation::on() {
        return;
    }
    let tss = TSS_OF[cpu].load(Ordering::Acquire) as *mut Tss;
    if !tss.is_null() {
        // SAFETY: den här kärnans TSS, som bara den här kärnan skriver
        // (avbrott avstängda). Fältet är packat: skriv utan referens.
        unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!((*tss).rsp[0]), top) };
    }
}

/// The two descriptors for 32-bit code on this CPU: with a data segment that starts at `base` and wraps
/// around at 4 GiB, or neither. Interrupts are off.
pub fn set_compat(base: Option<u32>) {
    // The table is at the start of the page that has the TSS (`EntryPage`), once `init_cpu` has run.
    let tss = TSS_OF[super::cpu_index()].load(Ordering::Acquire);
    let gdt = (tss & !(crate::mm::PAGE_SIZE - 1)) as *mut u64;
    let (code, data) = base.map_or((0, 0), |base| {
        let base = u64::from(base);
        (CODE32, USER_DATA | (base & 0xFF_FFFF) << 16 | (base >> 24) << 56)
    });
    // SAFETY: this CPU's own table, which it reads only when it loads a selector: not here. Threads run
    // only after `init_cpu`.
    unsafe {
        gdt.add(usize::from(USER_CS32 / 8)).write_volatile(code);
        gdt.add(usize::from(USER_TLS32 / 8)).write_volatile(data);
    }
}

/// IST-stackarnas toppar för kärnan `cpu` (för självtestet).
#[cfg(feature = "selftest")]
pub fn ist_tops(cpu: usize) -> Option<[u64; IST_COUNT]> {
    let tss = TSS_OF[cpu].load(Ordering::Acquire) as *const Tss;
    if tss.is_null() {
        return None;
    }
    // SAFETY: TSS:en lever för alltid; läsning av packade fält utan referens.
    let ist = unsafe { core::ptr::read_unaligned(core::ptr::addr_of!((*tss).ist)) };
    Some([ist[0], ist[1], ist[2]])
}

/// Fyll i TSS-posten och ladda GDT, segmentregister och TSS.
unsafe fn load(gdt: &'static mut [u64; GDT_LEN], tss: u64) {
    unsafe {
        let limit = (core::mem::size_of::<Tss>() - 1) as u64;
        let i = (TSS_SEL / 8) as usize;
        gdt[i] = (limit & 0xFFFF)
            | ((tss & 0xFF_FFFF) << 16)
            | (0x89 << 40) // närvarande, 64-bitars TSS (ledig)
            | (((limit >> 16) & 0xF) << 48)
            | (((tss >> 24) & 0xFF) << 56);
        gdt[i + 1] = tss >> 32;

        let ptr = Pointer { limit: (core::mem::size_of::<[u64; GDT_LEN]>() - 1) as u16, base: gdt.as_ptr() as u64 };
        asm!(
            "lgdt [{ptr}]",
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ds, {ds:x}",
            "mov es, {ds:x}",
            "mov ss, {ds:x}",
            "xor {tmp:e}, {tmp:e}",
            "mov fs, {tmp:x}",
            // Inte `mov gs`: det nollställer GS-basen, som pekar på per-CPU-data.
            "ltr {tss:x}",
            ptr = in(reg) &ptr,
            cs = in(reg) KERNEL_CS as u64,
            ds = in(reg) KERNEL_DS as u64,
            tss = in(reg) TSS_SEL as u64,
            tmp = out(reg) _,
        );
    }
}
