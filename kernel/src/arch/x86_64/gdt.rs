//! Egen GDT och TSS.
//!
//! Limines GDT ligger i bootladdarens minne, så vi byter till en egen.
//! TSS:en behövs för IST: en separat stack för dubbelfel, så att även ett
//! stackspill (som ju förstör den vanliga stacken) kan rapporteras.

use core::arch::asm;

#[repr(C, packed)]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap: u16,
}

static mut TSS: Tss = Tss { _r0: 0, rsp: [0; 3], _r1: 0, ist: [0; 7], _r2: 0, _r3: 0, iomap: 104 };

pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
const TSS_SEL: u16 = 0x18;

static mut GDT: [u64; 5] = [
    0,
    0x00AF_9A00_0000_FFFF, // kärnkod, 64-bitar
    0x00CF_9200_0000_FFFF, // kärndata
    0,                     // TSS (låg del), fylls i av init
    0,                     // TSS (hög del)
];

#[repr(C, packed)]
struct Pointer {
    limit: u16,
    base: u64,
}

pub fn init() {
    unsafe {
        let tss = &raw const TSS as u64;
        let limit = (core::mem::size_of::<Tss>() - 1) as u64;
        let gdt = &mut *(&raw mut GDT);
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
            "mov gs, {tmp:x}",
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
