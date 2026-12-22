//! aarch64 (ARM64) – stomme.
//!
//! Kompilerar så att arkitekturlagret hålls ärligt, men gör ännu inget
//! riktigt. Nästa steg: PL011-UART (QEMU `virt` / Raspberry Pi 5),
//! undantagsvektorer (VBAR_EL1), egna sidtabeller (TTBR1_EL1, W^X via
//! UXN/PXN, PAN), GIC för avbrott, generisk timer och PSCI för omstart.

use super::{DateTime, Key, Keymap, Protection, Security};

pub const NAME: &str = "aarch64";

pub fn init() {}

/// Stomme: avbrott används inte än på aarch64.
pub fn interrupts_disable() -> bool {
    false
}

pub fn interrupts_restore(_was_on: bool) {}

pub fn interrupts_enabled() -> bool {
    false
}

pub fn cpu_index() -> usize {
    0
}

pub fn timer_latency_us() -> Option<(u64, u64, u64)> {
    None
}

pub fn smp_poll() {}

/// Stomme: en kärna.
pub mod smp {
    pub fn cpu_index() -> usize {
        0
    }
    pub fn online_count() -> usize {
        1
    }
    pub fn start_aps(_single_cpu: bool) -> usize {
        // Affinitetsfälten Aff3..Aff0 ur MPIDR_EL1 (bit 39:32 och 23:0).
        let mpidr: u64;
        // SAFETY: läser bara ett identitetsregister.
        unsafe { core::arch::asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nomem, nostack)) };
        let _ = crate::cpu::register(crate::cpu::CpuInfo::new(0, mpidr & 0xFF_00FF_FFFF));
        1
    }
    pub fn ap_in_scheduler() {}
    /// One core: nothing to wake.
    pub fn kick(_cpu: usize) {}
    /// Stomme: en kärna, inget att stoppa.
    pub fn stop_other_cpus() -> (u32, u32) {
        (0, 0)
    }
    pub fn stop_this_cpu() -> ! {
        super::halt()
    }
    pub fn delay_ms(_ms: u64) {}
    pub fn tlb_shootdown(_start: u64, _pages: u64) {}
    pub fn shootdowns() -> u64 {
        0
    }
    pub fn shootdown_timeout_mask() -> u64 {
        0
    }
    pub fn stall_check() -> bool {
        true
    }
    pub fn parked_count() -> usize {
        0
    }
    pub fn bootloader_memory_unused() -> bool {
        true
    }
    pub const IRQ_KINDS: [&str; 6] = ["timer", "keyboard", "com1", "tlb_ipi", "spurious", "resched_ipi"];
    pub const IRQ_RESCHED: usize = 5;
    pub fn cpus() -> impl Iterator<Item = (usize, [u64; IRQ_KINDS.len()])> {
        core::iter::once((0, [0; IRQ_KINDS.len()]))
    }
}

/// Kontextbyte: inte implementerat än (sparar x19–x30 och sp när porten görs).
pub mod context {
    pub unsafe fn switch(_old: *mut u64, _new: u64) {
        unimplemented!()
    }
    pub unsafe fn init_stack(top: u64, _arg: u64) -> u64 {
        top
    }
    pub fn enable_interrupts() {}
}

pub fn init_late(_acpi: &crate::acpi::Info, _trace: bool, _skip_ps2: bool) {}

pub fn serial_write(_byte: u8) {}

pub fn raw_input() -> Option<super::RawInput> {
    None
}

#[cfg(feature = "selftest")]
pub fn inject_raw_input(_raw: super::RawInput) {}

pub fn decode_key(_code: u8) -> Option<Key> {
    None
}

pub fn decode_key_event(_extended: bool, _code: u8) -> Option<Key> {
    None
}

pub fn poll_serial_key() -> Option<Key> {
    None
}

/// The generic timer's virtual count (CNTVCT_EL0) in nanoseconds since reset, or 0 if
/// firmware left CNTFRQ_EL0 unset. `time::ticks` is derived from this (DOS-222).
pub fn monotonic_ns() -> u64 {
    let (count, hz): (u64, u64);
    // SAFETY: both registers are readable at EL1 and reading them has no side effect.
    // The ISB keeps the counter read from being taken early.
    unsafe {
        core::arch::asm!("isb", "mrs {}, cntvct_el0", out(reg) count, options(nomem, nostack));
        core::arch::asm!("mrs {}, cntfrq_el0", out(reg) hz, options(nomem, nostack));
    }
    if hz == 0 {
        return 0;
    }
    u64::try_from(u128::from(count) * 1_000_000_000 / u128::from(hz)).unwrap_or(u64::MAX)
}

/// Stomme: inget användarläge på aarch64 än.
pub fn set_kernel_stack(_top: u64) {}

/// Stub: the thread pointer (TPIDR_EL0) comes with the aarch64 port.
pub fn set_user_tls(_fs: u64, _gs: u64) {}

/// Stub: the FP/SIMD registers (V0-V31) come with the aarch64 port.
pub mod fpu {
    pub struct State;
    impl State {
        pub fn initial() -> State {
            State
        }
        pub fn save(&mut self) {}
        pub fn load(&self) {}
    }
}

pub mod user {
    /// Stomme: användarläge (EL0) kommer med aarch64-porten.
    ///
    /// # Safety
    /// Samma kontrakt som på x86_64.
    pub unsafe fn enter(_entry: u64, _stack: u64, _arg: u64) -> ! {
        unimplemented!("aarch64 user mode")
    }
    pub fn user_irqs() -> u64 {
        0
    }
}

pub fn wait_for_interrupt() {
    unsafe { core::arch::asm!("wfi") };
}

pub fn halt() -> ! {
    loop {
        unsafe { core::arch::asm!("wfi") };
    }
}

/// Testläget: inte implementerat än (blir semihosting eller PSCI i QEMU `virt`).
pub fn exit_emulator(_code: u8) {}

/// No user-space drivers on this architecture yet.
pub fn stop_drivers() {}

pub fn reboot() -> ! {
    halt()
}

pub fn poweroff() -> ! {
    halt()
}

pub fn rtc() -> Option<DateTime> {
    None
}

pub fn cpu_model(buf: &mut [u8; 48]) -> &str {
    let s = b"ARM64 (okand modell)";
    buf[..s.len()].copy_from_slice(s);
    core::str::from_utf8(&buf[..s.len()]).unwrap_or("?")
}

pub fn set_keymap(_map: Keymap) {}

/// No keypad decoding on this architecture yet.
pub fn num_lock() -> bool {
    false
}

pub fn keymap() -> Keymap {
    Keymap::Us
}

pub fn trigger_exception() {
    unsafe { core::arch::asm!("udf #0") };
}

pub fn switch_stack(top: u64, f: extern "C" fn() -> !) -> ! {
    unsafe { core::arch::asm!("mov sp, {0}", "br {1}", in(reg) top, in(reg) f, options(noreturn)) }
}

pub fn random_u64() -> u64 {
    // TODO: RNDR (ARMv8.5) finns inte på Pi 5:s Cortex-A76; använd generiska timern + hårdvaru-RNG.
    0
}

/// No hardware seed source yet (RNDR is not on the Pi 5's Cortex-A76; its RNG comes later).
pub fn hw_seed(_out: &mut [u64]) -> usize {
    0
}

/// The generic timer's virtual count, for timing jitter in `crate::entropy`.
pub fn cycle_counter() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack)) };
    v
}

pub fn read_fault_address() -> u64 {
    0
}

pub fn security() -> Security {
    Security {
        nx: Protection::Unsupported,
        kernel_wp: Protection::Unsupported,
        smep: Protection::Unsupported,
        smap: Protection::Unsupported,
        umip: Protection::Unsupported,
        // Cortex-A75 has it (CVE-2017-5754): to be checked per CPU with the
        // first program on ARM. Cortex-A76 (Raspberry Pi 5) does not.
        meltdown: false,
        isolation: false,
        hw_random: false,
        mem_encryption: None,
    }
}

pub mod paging {
    use crate::mm::{MapError, MapFlags};

    pub fn init() {
        unimplemented!("aarch64 page tables")
    }
    pub fn map(_virt: u64, _phys: u64, _size: u64, _flags: MapFlags) -> Result<(), MapError> {
        unimplemented!()
    }
    pub fn unmap(_virt: u64) -> Option<u64> {
        None
    }
    pub fn unmap_range(_virt: u64, _pages: u64, _freed: impl FnMut(u64)) {}
    pub fn translate(_virt: u64) -> Option<(u64, u64)> {
        None
    }
    pub fn mapping(_virt: u64) -> Option<(u64, MapFlags)> {
        None
    }
    pub fn page_rights(_virt: u64) -> Option<(bool, bool)> {
        None
    }
    /// No relocated read-only range on aarch64 yet (DOS-188 is x86_64 only).
    pub fn relro_range() -> (u64, u64) {
        (0, 0)
    }
    pub fn audit() -> crate::mm::WxAudit {
        crate::mm::WxAudit::default()
    }
    pub fn audit_with_capacity(_initial: usize) -> crate::mm::WxAudit {
        crate::mm::WxAudit::default()
    }
    pub fn stats() -> (u64, u64) {
        (0, 0)
    }
    pub const USER_END: u64 = 0x0000_8000_0000_0000;
    pub fn freeze_kernel_half() {}
    #[cfg(feature = "selftest")]
    pub fn root_pages() -> u64 {
        1
    }
    pub fn root_phys() -> u64 {
        0
    }
    pub fn active_root() -> u64 {
        0
    }
    pub unsafe fn load_root(_root: u64) {}
    pub fn decode(_e: u64) -> MapFlags {
        MapFlags::READ
    }
    pub fn borrowed(_e: u64) -> bool {
        false
    }
    /// Stomme: TTBR0_EL1 per process när porten görs.
    pub struct UserTables;
    /// What a program may do with a page of its own (`mem_protect`).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Access {
        None,
        Read,
        ReadWrite,
    }
    /// What `UserTables::unmap` took away.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Removed {
        Owned(u64),
        Borrowed(u64),
        Untouched,
    }
    impl UserTables {
        pub fn new() -> Result<UserTables, MapError> {
            Err(MapError::OutOfMemory)
        }
        pub fn root(&self) -> u64 {
            0
        }
        pub fn map(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
            Err(MapError::OutOfMemory)
        }
        pub fn map_borrowed(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
            Err(MapError::OutOfMemory)
        }
        pub fn unmap(&mut self, _virt: u64) -> Option<Removed> {
            None
        }
        pub fn promise(&mut self, _pages: u64) -> bool {
            false
        }
        pub fn give_back(&mut self, _pages: u64) {}
        pub fn map_untouched(&mut self, _virt: u64, _write: bool) -> Result<(), MapError> {
            Err(MapError::OutOfMemory)
        }
        pub fn untouched(&self, _virt: u64) -> bool {
            false
        }
        pub fn allows(&self, _virt: u64, _write: bool) -> bool {
            false
        }
        pub fn touch(&mut self, _virt: u64) -> Option<u64> {
            None
        }
        pub fn swap_borrowed_readonly(&mut self, _virt: u64, _phys: u64) -> Option<u64> {
            None
        }
        pub fn owned(&self, _virt: u64) -> bool {
            false
        }
        pub fn remove_write(&mut self, _virt: u64) {}
        pub fn map_changeable(&mut self, _virt: u64, _phys: u64, _flags: MapFlags) -> Result<(), MapError> {
            Err(MapError::OutOfMemory)
        }
        pub fn changeable(&self, _virt: u64) -> bool {
            false
        }
        pub fn protect(&mut self, _virt: u64, _access: Access) {}
        pub fn table_pages(&self) -> u64 {
            0
        }
        pub fn tables_needed(&self, _virt: u64, _pages: u64) -> u64 {
            0
        }
        pub fn translate(&self, _virt: u64) -> Option<(u64, u64)> {
            None
        }
    }
}
