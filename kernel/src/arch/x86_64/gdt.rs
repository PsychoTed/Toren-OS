//! Egen GDT och TSS, en uppsättning per processorkärna.
//!
//! Limines GDT ligger i bootladdarens minne, så vi byter till en egen.
//! TSS:en behövs för IST: en separat stack för dubbelfel, så att även ett
//! stackspill (som ju förstör den vanliga stacken) kan rapporteras. Varje
//! kärna måste ha en egen TSS (och därmed en egen GDT-post för den): BSP
//! använder de statiska, övriga kärnor får sina från heapen (`init_ap`).

use core::arch::asm;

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

const TSS_EMPTY: Tss = Tss { _r0: 0, rsp: [0; 3], _r1: 0, ist: [0; 7], _r2: 0, _r3: 0, iomap: 104 };
static mut TSS: Tss = TSS_EMPTY;

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
const TSS_SEL: u16 = 0x18;

const GDT_TEMPLATE: [u64; 5] = [
    0,
    0x00AF_9A00_0000_FFFF, // kärnkod, 64-bitar
    0x00CF_9200_0000_FFFF, // kärndata
    0,                     // TSS (låg del), fylls i av init
    0,                     // TSS (hög del)
];
static mut GDT: [u64; 5] = GDT_TEMPLATE;

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

pub fn init() {
    unsafe { load(&mut *(&raw mut GDT), &raw const TSS as u64) };
}

/// GDT och TSS för en annan kärna (AP), med egen IST-stack för dubbelfel.
pub fn init_ap(ist_top: u64) {
    let tss = alloc::boxed::Box::leak(alloc::boxed::Box::new(TSS_EMPTY));
    tss.ist[0] = ist_top;
    let gdt = alloc::boxed::Box::leak(alloc::boxed::Box::new(GDT_TEMPLATE));
    unsafe { load(gdt, tss as *const Tss as u64) };
}

/// Fyll i TSS-posten och ladda GDT, segmentregister och TSS.
unsafe fn load(gdt: &'static mut [u64; 5], tss: u64) {
    unsafe {
        let limit = (core::mem::size_of::<Tss>() - 1) as u64;
        gdt[3] = (limit & 0xFFFF)
            | ((tss & 0xFF_FFFF) << 16)
            | (0x89 << 40) // närvarande, 64-bitars TSS (ledig)
            | (((limit >> 16) & 0xF) << 48)
            | (((tss >> 24) & 0xFF) << 56);
        gdt[4] = tss >> 32;

        let ptr = Pointer { limit: (core::mem::size_of::<[u64; 5]>() - 1) as u16, base: gdt.as_ptr() as u64 };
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

/// Sätt stacken som används för IST-plats 1 (dubbelfel).
pub fn set_ist1(top: u64) {
    unsafe { (*(&raw mut TSS)).ist[0] = top };
}
