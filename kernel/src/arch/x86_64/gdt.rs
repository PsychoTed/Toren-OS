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
//! Varje kärna har en egen TSS och en egen GDT (TSS-posten pekar på den):
//! BSP använder de statiska, övriga kärnor får sina från heapen (`init_ap`).
//!
//! **Selektorernas ordning är bunden av `syscall`/`sysret`** (STAR-registret):
//! kernel data directly after kernel code, and for `sysret` a base where base
//! + 0 is 32-bit user code, base + 8 user data and base + 16 64-bit user
//! code. The slot for 32-bit user code (0x18) is reserved but empty
//! (ADR-0017 requirement 6): a selector there raises #GP, so no 32-bit
//! program can run, but a syscall path from 32-bit mode can be added later
//! without moving the selectors.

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
/// Reserved for 32-bit user code (ADR-0017 requirement 6). Empty in 0.4.
pub const USER_CS32: u16 = 0x18 | 3;
/// Användarlägets data/stack (RPL 3).
pub const USER_DS: u16 = 0x20 | 3;
/// Användarlägets kod, 64-bitar (RPL 3).
pub const USER_CS: u16 = 0x28 | 3;
const TSS_SEL: u16 = 0x30;

/// IST-platser (1-baserade, som i IDT:n).
pub const IST_DOUBLE_FAULT: u8 = 1;
pub const IST_NMI: u8 = 2;
pub const IST_MACHINE_CHECK: u8 = 3;
/// Antal IST-stackar varje kärna har.
pub const IST_COUNT: usize = 3;

const GDT_LEN: usize = 8;
const _: () = assert!(TSS_SEL as usize / 8 + 2 == GDT_LEN);
const GDT_TEMPLATE: [u64; GDT_LEN] = [
    0,
    0x00AF_9A00_0000_FFFF, // kärnkod, 64-bitar, DPL 0
    0x00CF_9200_0000_FFFF, // kärndata, DPL 0
    0,                     // 32-bit user code: reserved, empty (USER_CS32)
    0x00CF_F200_0000_FFFF, // användardata, DPL 3
    0x00AF_FA00_0000_FFFF, // användarkod, 64-bitar, DPL 3
    0,                     // TSS (låg del), fylls i av load
    0,                     // TSS (hög del)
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

/// Sätt BSP:s IST-stackar (toppar, i ordningen `IST_*`).
pub fn set_ist_bsp(tops: [u64; IST_COUNT]) {
    // SAFETY: BSP:s TSS, ändras bara här vid start innan stackarna används.
    unsafe {
        let tss = &mut *(&raw mut TSS);
        for (i, t) in tops.iter().enumerate() {
            tss.ist[i] = *t;
        }
    }
}

/// GDT och TSS för en annan kärna (AP), med egna IST-stackar.
pub fn init_ap(index: usize, tops: [u64; IST_COUNT]) {
    let tss = alloc::boxed::Box::leak(alloc::boxed::Box::new(TSS_EMPTY));
    for (i, t) in tops.iter().enumerate() {
        tss.ist[i] = *t;
    }
    TSS_OF[index].store(tss as *const Tss as u64, Ordering::Release);
    let gdt = alloc::boxed::Box::leak(alloc::boxed::Box::new(GDT_TEMPLATE));
    // SAFETY: nyss allokerade, läckta (lever för alltid), bara den här kärnan.
    unsafe { load(gdt, tss as *const Tss as u64) };
}

/// Stacken processorn byter till när ett avbrott, undantag eller
/// systemanrop kommer i användarläge på kärnan `cpu`. Anropas av
/// schemaläggaren med avbrott avstängda, före varje trådbyte.
pub fn set_kernel_stack(cpu: usize, top: u64) {
    let tss = TSS_OF[cpu].load(Ordering::Acquire) as *mut Tss;
    if !tss.is_null() {
        // SAFETY: den här kärnans TSS, som bara den här kärnan skriver
        // (avbrott avstängda). Fältet är packat: skriv utan referens.
        unsafe { core::ptr::write_unaligned(core::ptr::addr_of_mut!((*tss).rsp[0]), top) };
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
