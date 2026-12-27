// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fixed guests that check the CPU's virtualization by themselves (`make test-virtual-guest-emulated`), with no
//! device mappings.

use core::sync::atomic::{AtomicBool, Ordering};

use super::lapic::LocalApic;
use super::runner::{CR0_LEGACY_FPU_DISABLE, CR4_OSFXSR, GUEST_PAGE, Host, guest_entry, with_guest_controls};
use super::{ADDRESS_MASK, table_flags};
use crate::arch::cpu::{self as host_cpu, Control};
use crate::mm::{PAGE_SIZE, frame, phys_to_virt};
use x86_vcpu::{
    X86GuestPhysAddr, X86HostPhysAddr, X86NestedPagingConfig, X86NestedPagingFormat, X86PerCpuState, X86Vcpu,
    X86VcpuError, X86VcpuResult, X86VcpuSetupConfig, X86VmExit,
};

const TABLE_LEVELS: usize = 4;
const GUEST_RESULT: u64 = 0x544f_524e;

/// Where the guest starts, in its only page. The first entry of the page is also its page table.
const ENTRY: usize = 16;
/// Present, writable, accessed and dirty, physical address 0: used as the first entry at all four
/// levels, it maps the page at virtual address 0 onto itself.
const SELF_MAP: u64 = 0x63;

/// 64-bit code: return the check value with a hypercall.
fn program(format: X86NestedPagingFormat) -> [u8; 8] {
    let [a, b, c, d] = (GUEST_RESULT as u32).to_le_bytes();
    let call = match format {
        X86NestedPagingFormat::Ept => 0xc1,
        X86NestedPagingFormat::Npt => 0xd9,
    };
    // mov eax, imm32; vmcall or vmmcall
    [0xb8, a, b, c, d, 0x0f, 0x01, call]
}

// x87: load 1, wait for a host interrupt, then return the same check value
// as the short test.
fn long_program(format: X86NestedPagingFormat) -> [u8; 19] {
    let mut image = [0; 19];
    image[..11].copy_from_slice(&[
        0xd9, 0xe8,                   // fld1
        0xb9, 0x00, 0x00, 0x00, 0x08, // mov ecx, 0x08000000
        0xff, 0xc9, 0x75, 0xfc,       // dec ecx; jnz back
    ]);
    image[11..].copy_from_slice(&program(format));
    image
}

/// Owns the four page table pages and the single guest page.
struct GuestMemory {
    tables: [Option<frame::PhysicalBlock>; TABLE_LEVELS],
    code: Option<frame::PhysicalBlock>,
    format: X86NestedPagingFormat,
}

impl GuestMemory {
    fn new(format: X86NestedPagingFormat) -> Option<Self> {
        Self::with_program(format, &program(format))
    }

    fn with_program(format: X86NestedPagingFormat, program: &[u8]) -> Option<Self> {
        if program.len() > PAGE_SIZE as usize - ENTRY {
            return None;
        }
        let mut memory = Self { tables: [const { None }; TABLE_LEVELS], code: None, format };
        for table in &mut memory.tables {
            *table = Some(frame::alloc()?);
        }
        let code = frame::alloc()?;
        // SAFETY: The allocator returned an owned, zeroed page with room for both (checked above).
        unsafe {
            let page = phys_to_virt(code.phys());
            page.cast::<u64>().write(SELF_MAP);
            core::ptr::copy_nonoverlapping(program.as_ptr(), page.add(ENTRY), program.len());
        }
        memory.code = Some(code);

        for (index, table) in memory.tables.iter().enumerate() {
            let is_leaf = index + 1 == TABLE_LEVELS;
            let next = if is_leaf { memory.code.as_ref()? } else { memory.tables[index + 1].as_ref()? };
            let flags = table_flags(format, is_leaf);
            // SAFETY: The table is an owned, zeroed, page-aligned page.
            // No vCPU uses the table while it is being built.
            unsafe { phys_to_virt(table.as_ref()?.phys()).cast::<u64>().write(next.phys() | flags) };
        }
        Some(memory)
    }

    fn check(&self) -> bool {
        for (index, table) in self.tables.iter().enumerate() {
            let Some(table) = table else { return false };
            let is_leaf = index + 1 == TABLE_LEVELS;
            let next = if is_leaf { self.code.as_ref() } else { self.tables[index + 1].as_ref() };
            let flags = table_flags(self.format, is_leaf);
            let Some(next) = next else { return false };
            // SAFETY: The page is owned here and remains accessible through the direct map.
            let entries = unsafe {
                core::slice::from_raw_parts(
                    phys_to_virt(table.phys()).cast::<u64>(), PAGE_SIZE as usize / size_of::<u64>(),
                )
            };
            if next.phys() & !ADDRESS_MASK != 0
                || entries[0] != next.phys() | flags
                || entries[1..].iter().any(|&entry| entry != 0)
            {
                return false;
            }
        }
        true
    }
}

impl Drop for GuestMemory {
    fn drop(&mut self) {
        for page in self.tables.iter_mut().filter_map(Option::take) {
            frame::free_block(page);
        }
        if let Some(page) = self.code.take() {
            frame::free_block(page);
        }
    }
}

/// Repeatedly allocate and drop guest memory without starting a guest.
/// Run on one CPU so the frame count only tracks this test.
pub(crate) fn memory_selftest() -> bool {
    if crate::arch::smp::online_count() != 1 {
        return false;
    }
    crate::sync::without_interrupts(|| {
        let (_, before) = frame::stats();
        [X86NestedPagingFormat::Ept, X86NestedPagingFormat::Npt]
            .into_iter()
            .all(|format| (0..16).all(|_| {
                let ok = GuestMemory::new(format).is_some_and(|memory| memory.check());
                ok && frame::stats().1 == before
            }))
    })
}

fn check_stage<T>(stage: &str, result: X86VcpuResult<T>) -> X86VcpuResult<T> {
    if let Err(error) = &result {
        crate::test::line(format_args!("virtual_guest stage={stage} fail error={error:?}"));
    }
    result
}

pub(crate) fn run_selftest(extended: bool, restrictions: bool) -> X86VcpuResult {
    if crate::arch::smp::online_count() != 1 {
        return Err(X86VcpuError::Unsupported);
    }
    if extended {
        let features = core::arch::x86_64::__cpuid(1).edx;
        const LEGACY_FPU: u32 = (1 << 0) | (1 << 24) | (1 << 25);
        if features & LEGACY_FPU != LEGACY_FPU {
            return check_stage("extended_requires_fxsave", Err(X86VcpuError::Unsupported));
        }
        check_stage("host_control_scope", test_host_control_scope())?;
        crate::test::line(format_args!("virtual_guest stage=host_control_scope pass"));
    }
    x86_vcpu::initialize_hardware_support()?;
    let format = x86_vcpu::selected_nested_paging_format()?;
    let supported = match format {
        X86NestedPagingFormat::Ept => crate::arch::virtual_guest_firmware_enabled(),
        X86NestedPagingFormat::Npt => crate::arch::virtual_guest_npt_supported(),
    };
    if !supported {
        let stage = match format {
            X86NestedPagingFormat::Ept => "vmx_firmware",
            X86NestedPagingFormat::Npt => "svm_npt_or_asid",
        };
        return check_stage(stage, Err(X86VcpuError::Unsupported));
    }
    if format == X86NestedPagingFormat::Ept && !host_cpu::vmx_preserves_pins() {
        return check_stage("vmx_host_protection_bits", Err(X86VcpuError::Unsupported));
    }
    crate::test::line(format_args!("virtual_guest format={format:?}"));
    if restrictions {
        let features = core::arch::x86_64::__cpuid(1).ecx;
        if features & ((1 << 26) | (1 << 28)) != ((1 << 26) | (1 << 28)) {
            return check_stage("restrictions_requires_host_avx", Err(X86VcpuError::Unsupported));
        }
        for probe in [Probe::Cpuid, Probe::Cr4, Probe::Xsetbv, Probe::XsetbvExit, Probe::Avx, Probe::Msr, Probe::Monitor, Probe::Timer] {
            check_stage(probe.name(), crate::sync::without_interrupts(|| run_once(format, false, Some(probe))))?;
            crate::test::line(format_args!("virtual_guest stage={} pass", probe.name()));
        }
        return Ok(());
    }

    if extended {
        // Start the idle thread and warm up the allocator before measuring.
        crate::sched::sleep_ms(20);
        run_once(format, true, None)?;
        crate::sched::reap();
    }
    let before = memory_usage();
    for attempt in 1..=4 {
        crate::test::line(format_args!("virtual_guest attempt={attempt}"));
        if extended {
            run_once(format, true, None)?;
            crate::sched::reap();
        } else {
            crate::sync::without_interrupts(|| run_once(format, false, None))?;
        }
        let after = memory_usage();
        if after.0 != before.0 || (extended && after != before) {
            crate::test::line(format_args!(
                "virtual_guest stage=memory_accounting fail before={before:?} after={after:?}"
            ));
            return Err(X86VcpuError::BadState);
        }
    }

    let before = crate::time::ticks();
    crate::sched::sleep_ms(20);
    if crate::time::ticks() == before {
        return Err(X86VcpuError::TimerUnavailable);
    }
    Ok(())
}

fn memory_usage() -> (u64, u64, u64) {
    let (_, bytes) = crate::mm::heap::stats();
    let slabs = crate::mm::heap::slab_stats();
    let pages: u64 = slabs.iter().map(|class| class.slabs).sum();
    (frame::stats().1, bytes - pages * crate::mm::PAGE_SIZE, slabs.iter().map(|class| class.in_use).sum())
}

fn run_once(format: X86NestedPagingFormat, extended: bool, probe: Option<Probe>) -> X86VcpuResult {
    let memory = check_stage(
        "guest_memory_alloc",
        if let Some(probe) = probe { GuestMemory::with_program(format, &probe.program(format)) }
        else if extended { GuestMemory::with_program(format, &long_program(format)) }
        else { GuestMemory::new(format) }.ok_or(X86VcpuError::NoMemory),
    )?;
    if !memory.check() {
        return check_stage("guest_memory_check", Err(X86VcpuError::BadState));
    }
    let root = check_stage(
        "nested_table_root",
        memory.tables[0].as_ref().ok_or(X86VcpuError::BadState),
    )?.phys();
    let mut cpu = check_stage("cpu_state_new", X86PerCpuState::<Host>::new(0))?;

    crate::sync::without_interrupts(|| {
        let enabled = cpu.hardware_enable();
        host_cpu::verify_host_protections();
        check_stage("hardware_enable", enabled)
    })?;
    GUEST_PAGE.store(memory.code.as_ref().map_or(0, |page| page.phys()), Ordering::Relaxed);
    let result = run_guest(root, extended, probe);
    GUEST_PAGE.store(0, Ordering::Relaxed);
    // run_guest has destroyed the vCPU, including on failure.
    crate::sync::without_interrupts(|| {
        let disabled = cpu.hardware_disable();
        host_cpu::verify_host_protections();
        disabled
    })
    .expect("could not disable the virtual CPU");
    result
}

// Exercise restoration on both return paths without needing a guest entry.
fn test_host_control_scope() -> X86VcpuResult {
    let before = (Control::Cr0.read(), Control::Cr4.read());
    for result in [Ok(()), Err(X86VcpuError::BadState)] {
        let entered = with_guest_controls(true, || {
            (
                crate::sync::irq_depth() > 0
                    && Control::Cr0.read() & CR0_LEGACY_FPU_DISABLE == 0
                    && Control::Cr4.read() & CR4_OSFXSR != 0,
                result,
            )
        });
        if !entered.0 || entered.1 != result || (Control::Cr0.read(), Control::Cr4.read()) != before {
            return Err(X86VcpuError::BadState);
        }
    }
    Ok(())
}

/// The address and the limit of this CPU's GDT.
fn host_gdt() -> (u64, u16) {
    #[repr(C, packed)]
    struct Pointer {
        limit: u16,
        base: u64,
    }
    let mut pointer = Pointer { limit: 0, base: 0 };
    // SAFETY: writes the ten bytes of `pointer`.
    unsafe { core::arch::asm!("sgdt [{}]", in(reg) &raw mut pointer, options(nostack, preserves_flags)) };
    (pointer.base, pointer.limit)
}

/// Load DS and ES, as a program can before the kernel takes over: with a selector for ring 3.
fn set_data_segments(selector: u16) {
    // SAFETY: 0 or the user's data segment, and the kernel uses neither register.
    unsafe { core::arch::asm!("mov ds, {0:x}", "mov es, {0:x}", in(reg) selector, options(nostack, preserves_flags)) };
}

/// DOS-297: the guest runs whatever is in the host's data segments, and leaves the host's GDT as it was.
fn run_guest(root: u64, extended: bool, probe: Option<Probe>) -> X86VcpuResult {
    let gdt = host_gdt();
    set_data_segments(crate::arch::gdt::USER_DS);
    let result = start_guest(root, extended, probe);
    set_data_segments(0);
    result?;
    if host_gdt() != gdt {
        return check_stage("host_gdt", Err(X86VcpuError::BadState));
    }
    Ok(())
}

fn start_guest(root: u64, extended: bool, probe: Option<Probe>) -> X86VcpuResult {
    let host_controls = (Control::Cr0.read(), Control::Cr4.read());
    let mut guest = with_guest_controls(extended || probe.is_some(), || {
        let mut guest = check_stage("vcpu_new", X86Vcpu::<Host>::new_with_config(0, 0, Default::default()))?;
        check_stage("vcpu_entry", guest.set_entry(X86GuestPhysAddr::from_usize(ENTRY)))?;
        check_stage("vcpu_nested_table", guest.set_nested_page_table(
            X86NestedPagingConfig::new(X86HostPhysAddr::from_usize(root as usize), 4, 48, 0),
        ))?;
        // The fixed test program needs no instruction decoding or guest devices.
        check_stage("vcpu_setup", guest.setup(X86VcpuSetupConfig {
            long_mode_cr3: Some(X86GuestPhysAddr::from_usize(0)),
            intercept_undefined_opcode: true,
            ..Default::default()
        }))?;
        check_stage("vcpu_bind", guest.bind())?;
        Ok::<_, X86VcpuError>(guest)
    })?;
    let result = if let Some(probe) = probe {
        // Keep cleanup on the normal unbind path if fixture setup fails.
        (|| {
            if matches!(probe, Probe::XsetbvExit) {
                check_stage("xsetbv_fixture", guest.enable_xsetbv_probe())?;
            }
            run_probe(&mut guest, probe)
        })()
    } else if extended {
        run_extended(&mut guest, host_controls)
    } else {
        (|| {
            for _ in 0..16 {
                match check_stage("vcpu_run", guest_entry(false, || guest.run()))? {
                    X86VmExit::Hypercall { nr: GUEST_RESULT, .. } => return Ok(()),
                    X86VmExit::Nothing | X86VmExit::PreemptionTimer => {}
                    exit => return unexpected_exit(exit),
                }
            }
            check_stage("exit_limit", Err(X86VcpuError::BadState))
        })()
    };
    check_stage("vcpu_unbind", guest.unbind())?;
    result
}

fn unexpected_exit(exit: X86VmExit) -> X86VcpuResult {
    crate::test::line(format_args!("virtual_guest stage=guest_exit fail exit={exit:?}"));
    Err(X86VcpuError::InvalidData)
}

#[repr(C, align(16))]
struct LegacyFpu([u8; 512]);

impl LegacyFpu {
    fn initial() -> Self {
        let mut state = Self([0; 512]);
        state.0[..2].copy_from_slice(&0x037f_u16.to_le_bytes());
        state.0[24..28].copy_from_slice(&0x1f80_u32.to_le_bytes());
        state
    }

    fn st0_matches(&self, significand: u64, exponent: u16) -> bool {
        self.0[4].count_ones() == 1
            && self.0[32..40] == significand.to_le_bytes()
            && self.0[40..42] == exponent.to_le_bytes()
    }
}

fn run_extended(guest: &mut X86Vcpu<Host>, host_controls: (u64, u64)) -> X86VcpuResult {
    static WORKER_DONE: AtomicBool = AtomicBool::new(false);
    let mut guest_fpu = LegacyFpu::initial();
    let mut observed_irq = false;
    let deadline = crate::arch::monotonic_ns().saturating_add(5_000_000_000);
    for _ in 0..4096 {
        let (exit, irq, host_ok) = crate::sync::without_interrupts(|| {
            let ticks = crate::time::ticks();
            let (exit, host_ok) = guest_entry(true, || {
                let mut original = LegacyFpu::initial();
                let mut marker = LegacyFpu::initial();
                let mut actual = LegacyFpu::initial();
                // SAFETY: The original host state is saved before modification. The state areas
                // have the required size and alignment. Restore before scheduling.
                unsafe {
                    core::arch::asm!(
                        "fxsave64 [{original}]", "fninit", "fldz",
                        "fxsave64 [{marker}]", "fxrstor64 [{guest}]",
                        original = in(reg) original.0.as_mut_ptr(),
                        marker = in(reg) marker.0.as_mut_ptr(),
                        guest = in(reg) guest_fpu.0.as_ptr(),
                        options(nostack, preserves_flags)
                    );
                }
                let expected_cr4 = Control::Cr4.read();
                let exit = guest.run();
                unsafe {
                    core::arch::asm!(
                        "fxsave64 [{guest}]", "fxrstor64 [{marker}]",
                        "fxsave64 [{actual}]", "fxrstor64 [{original}]",
                        guest = in(reg) guest_fpu.0.as_mut_ptr(),
                        marker = in(reg) marker.0.as_ptr(),
                        actual = in(reg) actual.0.as_mut_ptr(),
                        original = in(reg) original.0.as_ptr(),
                        options(nostack, preserves_flags)
                    );
                }
                let exit = exit.and_then(|exit| {
                    let actual_cr4 = check_stage("vmx_host_cr4_read", guest.read_host_cr4_probe())?;
                    if actual_cr4.is_some_and(|cr4| cr4 != expected_cr4) {
                        return check_stage("vmx_host_cr4_mismatch", Err(X86VcpuError::BadState));
                    }
                    Ok(exit)
                });
                (exit, actual.st0_matches(0, 0))
            });
            (exit, crate::time::ticks() != ticks, host_ok)
        });
        if !host_ok {
            return check_stage("host_x87", Err(X86VcpuError::BadState));
        }
        match check_stage("vcpu_run", exit)? {
            X86VmExit::Hypercall { nr: GUEST_RESULT, .. } => {
                if !observed_irq {
                    return check_stage("timer_during_guest", Err(X86VcpuError::TimerUnavailable));
                }
                if !guest_fpu.st0_matches(1 << 63, 0x3fff) {
                    return check_stage("guest_x87", Err(X86VcpuError::BadState));
                }
                crate::test::line(format_args!("virtual_guest timer_during_guest pass; worker pass; x87 pass"));
                return Ok(());
            }
            X86VmExit::Nothing | X86VmExit::PreemptionTimer => {}
            other => return unexpected_exit(other),
        }
        if irq && !observed_irq && guest_fpu.st0_matches(1 << 63, 0x3fff) {
            if (Control::Cr0.read(), Control::Cr4.read()) != host_controls {
                return check_stage("host_controls_before_schedule", Err(X86VcpuError::BadState));
            }
            let threads = crate::sched::list().len();
            WORKER_DONE.store(false, Ordering::Relaxed);
            crate::sched::spawn_on(0, "guest-test-worker", || WORKER_DONE.store(true, Ordering::Relaxed))
                .map_err(|_| X86VcpuError::NoMemory)?;
            while !WORKER_DONE.load(Ordering::Relaxed) {
                if crate::arch::monotonic_ns() >= deadline {
                    return check_stage("host_worker", Err(X86VcpuError::TimerUnavailable));
                }
                crate::sched::yield_now();
            }
            if !crate::sched::wait_threads(threads, 1000) {
                return check_stage("worker_cleanup", Err(X86VcpuError::BadState));
            }
            observed_irq = true;
        }
        if crate::arch::monotonic_ns() >= deadline {
            break;
        }
    }
    check_stage("extended_exit_limit", Err(X86VcpuError::BadState))
}

#[derive(Clone, Copy)]
enum Probe {
    Cpuid,
    Cr4,
    Xsetbv,
    XsetbvExit,
    Avx,
    Msr,
    Monitor,
    Timer,
}

impl Probe {
    fn name(self) -> &'static str {
        match self {
            Self::Cpuid => "guest_cpuid",
            Self::Cr4 => "guest_cr4_osxsave",
            Self::Xsetbv => "guest_xsetbv",
            Self::XsetbvExit => "guest_xsetbv_exit",
            Self::Avx => "guest_avx",
            Self::Msr => "guest_msr",
            Self::Monitor => "guest_monitor",
            Self::Timer => "guest_timer",
        }
    }

    fn program(self, format: X86NestedPagingFormat) -> alloc::vec::Vec<u8> {
        if matches!(self, Self::Timer) {
            return timer_program(format);
        }
        let mut image = alloc::vec![0xf4; 33];
        let prefix: &[u8] = match self {
            // CPUID(1), then send its ECX result back with the test hypercall.
            Self::Cpuid => &[0xb8, 1, 0, 0, 0, 0x0f, 0xa2],
            // MOV RAX, CR4; OR EAX, OSXSAVE; MOV CR4, RAX.
            Self::Cr4 => &[0x0f, 0x20, 0xe0, 0x0d, 0, 0, 4, 0, 0x0f, 0x22, 0xe0],
            // XSETBV with ECX=0 and EDX:EAX=7.
            Self::Xsetbv | Self::XsetbvExit => &[0x31, 0xc9, 0x31, 0xd2, 0xb8, 7, 0, 0, 0, 0x0f, 0x01, 0xd1],
            // VXORPS YMM0,YMM0,YMM0.
            Self::Avx => &[0xc5, 0xfc, 0x57, 0xc0],
            // INVD, which is skipped. MOV ECX, HOST_MSR; WRMSR; and again when it is answered.
            Self::Msr => &[0x0f, 0x08, 0xb9, 0xff, 2, 0, 0, 0x0f, 0x30, 0x0f, 0x30],
            Self::Monitor => &[0x0f, 0x01, 0xc8],
            Self::Timer => &[],
        };
        image[..prefix.len()].copy_from_slice(prefix);
        let mut next = prefix.len();
        if matches!(self, Self::XsetbvExit) {
            // XGETBV(0), then put the low/high words in EDI/ESI.
            let readback = [0x0f, 0x01, 0xd0, 0x89, 0xc7, 0x89, 0xd6];
            image[next..next + readback.len()].copy_from_slice(&readback);
            next += readback.len();
        }
        if matches!(self, Self::Cpuid | Self::XsetbvExit) {
            let completion = program(format);
            image[next..next + completion.len()].copy_from_slice(&completion);
        }
        image
    }
}

core::arch::global_asm!(
    // 64-bit code that starts at ENTRY in the guest's page, which is mapped at address 0.
    ".pushsection .rodata.guest_timer, \"a\"",
    ".set guest_base, guest_timer_start - {entry}",
    "guest_timer_start:",
    "lgdt [rip + 5f]",
    "lidt [rip + 6f]",
    "mov esp, 0x1000",
    // Turn the APIC on, vector 0x40 for the timer in TSC deadline mode, and a deadline soon.
    "xor edx, edx",
    "mov ecx, 0x80f", "mov eax, 0x1ff", "wrmsr",
    "mov ecx, 0x832", "mov eax, 0x40040", "wrmsr",
    "rdtsc",
    "add eax, 0x100000", "adc edx, 0",
    "mov ecx, 0x6e0", "wrmsr",
    "sti",
    "2: hlt",
    "test ebx, ebx",
    "jz 2b",
    "mov eax, {result}",
    // Patched to VMMCALL on AMD.
    "guest_timer_call: vmcall",
    "3: mov ebx, 1",
    "xor eax, eax", "xor edx, edx",
    "mov ecx, 0x80b", "wrmsr",
    "iretq",
    // Null, unused, and the 64-bit code segment that the guest starts with (0x10), then data.
    ".balign 8",
    "4: .quad 0, 0, 0x00af9b000000ffff, 0x00cf93000000ffff",
    "5: .word 31", ".quad 4b - guest_base",
    // One gate, vector 0x40. The table begins 0x40 entries before it.
    "6: .word 0x40f", ".quad 7f - guest_base - 0x400",
    ".org guest_timer_start + 0x500",
    "7: .word 3b - guest_base, 0x10, 0x8e00, 0", ".quad 0",
    "guest_timer_end:",
    ".popsection",
    entry = const ENTRY,
    result = const GUEST_RESULT,
);

fn timer_program(format: X86NestedPagingFormat) -> alloc::vec::Vec<u8> {
    unsafe extern "C" {
        static guest_timer_start: u8;
        static guest_timer_call: u8;
        static guest_timer_end: u8;
    }
    let (start, call, end) = (&raw const guest_timer_start, &raw const guest_timer_call, &raw const guest_timer_end);
    // SAFETY: The labels bound one constant section above.
    let mut image = unsafe { core::slice::from_raw_parts(start, end.addr() - start.addr()) }.to_vec();
    if format == X86NestedPagingFormat::Npt {
        image[call.addr() - start.addr() + 2] = 0xd9;
    }
    image
}

/// The guest sleeps until its own timer interrupts it, says that it handled the interrupt and
/// ends with the hypercall.
fn run_timer(guest: &mut X86Vcpu<Host>) -> X86VcpuResult {
    // SAFETY: Reading the clock has no effects.
    let tsc = || unsafe { core::arch::x86_64::_rdtsc() };
    let mut apic = LocalApic::new();
    let (mut halted, mut fired) = (false, false);
    for _ in 0..1_000_000 {
        apic.tick(tsc());
        if let Some(vector) = apic.pending().filter(|_| !guest.has_pending_event()) {
            apic.accept(vector);
            guest.inject_interrupt(vector.into())?;
            (halted, fired) = (false, true);
        }
        if halted {
            if apic.deadline().is_none() {
                return check_stage("guest_timer_not_set", Err(X86VcpuError::TimerUnavailable));
            }
            core::hint::spin_loop();
            continue;
        }
        match check_stage("vcpu_run", guest_entry(false, || guest.run()))? {
            X86VmExit::MsrWrite { addr, value } if LocalApic::owns(addr.addr() as u32) => match apic.write(addr.addr() as u32, value) {
                Ok(()) => guest.finish_msr_access(None)?,
                Err(_) => return unexpected_exit(X86VmExit::MsrWrite { addr, value }),
            },
            // An interrupt that came before the `hlt` still waits to be delivered (DOS-261).
            X86VmExit::Halt => halted = !guest.has_pending_event(),
            X86VmExit::Hypercall { nr: GUEST_RESULT, .. } if fired && apic.read(0x812) == Ok(0) => return Ok(()),
            X86VmExit::Nothing | X86VmExit::PreemptionTimer => {}
            exit => return unexpected_exit(exit),
        }
    }
    check_stage("guest_timer_limit", Err(X86VcpuError::TimerUnavailable))
}

fn run_probe(guest: &mut X86Vcpu<Host>, probe: Probe) -> X86VcpuResult {
    const CPUID_EXT: u64 = (1 << 12) | (1 << 26) | (1 << 27) | (1 << 28) | (1 << 29);
    /// The default memory type of the whole CPU (MTRR): never the guest's.
    const HOST_MSR: usize = 0x2ff;
    if matches!(probe, Probe::Timer) {
        let result = run_timer(guest);
        if result.is_err() {
            // Real hardware is tested by hand: say everything at once.
            crate::test::line(format_args!("virtual_guest guest_timer state {guest:?}"));
        }
        return result;
    }
    let mut xsetbv_denied = false;
    let mut msr_writes = 0;
    for _ in 0..16 {
        let exit = guest_entry(true, || probe_run_with_host_marker(guest))?;
        match (&probe, exit) {
            (Probe::Cpuid, Ok(X86VmExit::Hypercall { nr: GUEST_RESULT, args })) if args[3] & CPUID_EXT == 0 => return Ok(()),
            (Probe::XsetbvExit, Err(X86VcpuError::ExtendedStateDenied)) if !xsetbv_denied => {
                guest.resume_xsetbv_probe()?;
                xsetbv_denied = true;
            }
            (Probe::XsetbvExit, Ok(X86VmExit::Hypercall { nr: GUEST_RESULT, args }))
                if xsetbv_denied && args[0] == 3 && args[1] == 0 => return Ok(()),
            (Probe::Cr4 | Probe::Xsetbv, Err(X86VcpuError::ExtendedStateDenied)) => return Ok(()),
            (Probe::Xsetbv | Probe::Avx, Ok(X86VmExit::GuestException { vector: 6 })) => return Ok(()),
            // The write leaves the guest before it reaches the CPU. Answer the first and refuse the
            // second: with no handler for the #GP, the guest shuts down.
            (Probe::Msr, Ok(X86VmExit::MsrWrite { addr, .. })) if addr.addr() == HOST_MSR && msr_writes < 2 => {
                msr_writes += 1;
                if msr_writes == 1 { guest.finish_msr_access(None)? } else { guest.refuse_msr_access() }
            }
            (Probe::Msr, Ok(X86VmExit::SystemDown)) if msr_writes == 2 => return Ok(()),
            // MONITOR gives #UD, again without a handler.
            (Probe::Monitor, Ok(X86VmExit::SystemDown)) => return Ok(()),
            (_, Ok(X86VmExit::Nothing | X86VmExit::PreemptionTimer)) => {}
            (_, Ok(other)) => return unexpected_exit(other),
            (_, Err(error)) => return Err(error),
        }
    }
    check_stage("restriction_exit_limit", Err(X86VcpuError::BadState))
}

#[repr(C, align(64))]
struct AvxSave([u8; 832]);

fn probe_run_with_host_marker(guest: &mut X86Vcpu<Host>) -> X86VcpuResult<X86VcpuResult<X86VmExit>> {
    let mut original = AvxSave([0; 832]);
    let expected = [0x5a_u8; 32];
    let mut observed = [0_u8; 32];
    let xcr0: u32;
    let xcr0_high: u32;
    // SAFETY: the guest entry scope enabled OSXSAVE. CPUID has been checked.
    // The aligned buffer covers the legacy area, header, and the AVX component.
    unsafe {
        core::arch::asm!("xgetbv", in("ecx") 0_u32, out("eax") xcr0, out("edx") xcr0_high, options(nostack));
        core::arch::asm!("xsetbv", in("ecx") 0_u32, in("eax") xcr0 | 7, in("edx") xcr0_high, options(nostack));
        core::arch::asm!(
            "xsave64 [{original}]",
            "vmovdqu ymm0, [{expected}]",
            original = in(reg) original.0.as_mut_ptr(), expected = in(reg) expected.as_ptr(),
            in("eax") 7_u32, in("edx") 0_u32, options(nostack)
        );
    }
    let exit = guest.run();
    // SAFETY: the CPU is back in host context with the original enabled state
    // mask for this probe. Restore our saved registers and original XCR0.
    unsafe {
        core::arch::asm!(
            "vmovdqu [{observed}], ymm0",
            "xrstor64 [{original}]",
            observed = in(reg) observed.as_mut_ptr(), original = in(reg) original.0.as_ptr(),
            in("eax") 7_u32, in("edx") 0_u32, options(nostack)
        );
        core::arch::asm!("xsetbv", in("ecx") 0_u32, in("eax") xcr0, in("edx") xcr0_high, options(nostack));
    }
    if observed != expected {
        return check_stage("host_ymm_preserved", Err(X86VcpuError::BadState));
    }
    Ok(exit)
}
