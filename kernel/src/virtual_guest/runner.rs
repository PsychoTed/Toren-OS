use crate::arch::cpu::{self as host_cpu, Control};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU16, AtomicU64, Ordering};

use super::{ENTRY, GUEST_RESULT, GuestMemory, frame, long_program, phys_to_virt, program};
use x86_vcpu::{
    X86GuestPhysAddr, X86HostOps, X86HostPhysAddr, X86HostVirtAddr, X86NestedPagingConfig,
    X86NestedPagingFormat, X86PerCpuState, X86Vcpu, X86VcpuError, X86VcpuResult,
    X86VcpuSetupConfig, X86VmExit,
};

use super::lapic::LocalApic;
use super::vm::Memory;

pub(super) struct Host;

/// The guest's only page, which its first entry maps at guest physical address 0.
static GUEST_PAGE: AtomicU64 = AtomicU64::new(0);

/// What a CPU remembers while a guest runs on it. Only that CPU uses it, with interrupts disabled.
struct Local {
    /// The host's registers are not all back yet: leave interrupts for later.
    defer: AtomicBool,
    /// The vector that VMX took from the APIC when the guest left, or 256.
    taken: AtomicU16,
    /// SVM left an interrupt waiting.
    waiting: AtomicBool,
    /// The memory of the `Vm` that runs, or null.
    memory: AtomicPtr<Memory>,
}

static LOCAL: [Local; crate::sync::MAX_CPUS] = [const {
    Local {
        defer: AtomicBool::new(false),
        taken: AtomicU16::new(256),
        waiting: AtomicBool::new(false),
        memory: AtomicPtr::new(core::ptr::null_mut()),
    }
}; crate::sync::MAX_CPUS];

fn local() -> &'static Local {
    &LOCAL[crate::arch::cpu_index()]
}

fn finish_host_irq() {
    let local = local();
    local.defer.store(false, Ordering::Relaxed);
    if let Ok(vector) = u8::try_from(local.taken.swap(256, Ordering::Relaxed)) {
        crate::arch::virtual_guest_host_irq(vector);
    }
    if local.waiting.swap(false, Ordering::Relaxed) {
        crate::arch::virtual_guest_poll_host_irq();
    }
}

/// The guest left because of a host interrupt, which has not been handled yet.
pub(super) fn host_irq_waits() -> bool {
    let local = local();
    local.taken.load(Ordering::Relaxed) != 256 || local.waiting.load(Ordering::Relaxed)
}

/// After [`session`], still with interrupts disabled: handles the interrupt that VMX took, which can
/// switch threads. One that SVM left comes by itself when interrupts are enabled.
pub(super) fn finish_burst_irq() {
    let local = local();
    local.waiting.store(false, Ordering::Relaxed);
    if let Ok(vector) = u8::try_from(local.taken.swap(256, Ordering::Relaxed)) {
        crate::arch::virtual_guest_host_irq_and_schedule(vector);
    }
}

/// The memory that instructions are decoded from: null when no guest runs. It must stay until then.
pub(super) fn set_guest_memory(memory: *const Memory) {
    local().memory.store(memory.cast_mut(), Ordering::Relaxed);
}

/// Runs `f` with virtualization turned on for this CPU and the control registers as a guest needs them.
/// The caller keeps interrupts disabled, and calls [`finish_burst_irq`] afterwards.
pub(super) fn session<T>(f: impl FnOnce() -> X86VcpuResult<T>) -> X86VcpuResult<T> {
    let mut cpu = X86PerCpuState::<Host>::new(0)?;
    let enabled = cpu.hardware_enable();
    host_cpu::verify_host_protections();
    enabled?;
    local().defer.store(true, Ordering::Relaxed);
    let result = with_guest_controls(true, f);
    local().defer.store(false, Ordering::Relaxed);
    let disabled = cpu.hardware_disable();
    host_cpu::verify_host_protections();
    disabled.expect("could not disable the virtual CPU");
    result
}

impl X86HostOps for Host {
    fn verify_host_protections() {
        host_cpu::verify_host_protections();
    }

    fn alloc_frame() -> Option<X86HostPhysAddr> {
        frame::alloc().map(|page| X86HostPhysAddr::from_usize(page.into_raw() as usize))
    }

    fn dealloc_frame(paddr: X86HostPhysAddr) {
        // SAFETY: The library returns a page obtained from alloc_frame.
        unsafe { frame::free_raw(paddr.as_usize() as u64, 0) }
    }

    fn alloc_contiguous_frames(count: usize, align: usize) -> Option<X86HostPhysAddr> {
        if count == 0 || align != crate::mm::PAGE_SIZE as usize {
            return None;
        }
        let order = count.checked_next_power_of_two()?.trailing_zeros() as usize;
        frame::alloc_block(order).map(|block| X86HostPhysAddr::from_usize(block.into_raw() as usize))
    }

    fn dealloc_contiguous_frames(address: X86HostPhysAddr, count: usize) {
        let pages = count.checked_next_power_of_two().expect("valid SVM page count");
        // SAFETY: The library returns the original allocation address and page count.
        unsafe { frame::free_raw(address.as_usize() as u64, pages.trailing_zeros() as usize) };
    }

    fn phys_to_virt(paddr: X86HostPhysAddr) -> X86HostVirtAddr {
        X86HostVirtAddr::from_usize(phys_to_virt(paddr.as_usize() as u64) as usize)
    }

    // Only for decoding the guest's own instructions.
    fn read_guest_u8(address: X86GuestPhysAddr) -> X86VcpuResult<u8> {
        let memory = local().memory.load(Ordering::Relaxed);
        // SAFETY: Whoever set it keeps it until the guest has left and this is null again.
        if let Some(memory) = unsafe { memory.as_ref() } {
            return memory.read(address.as_usize() as u64).ok_or(X86VcpuError::InvalidInput);
        }
        let page = GUEST_PAGE.load(Ordering::Relaxed);
        if page == 0 || address.as_usize() >= crate::mm::PAGE_SIZE as usize {
            return Err(X86VcpuError::InvalidInput);
        }
        // SAFETY: The page is the running guest's, and the guest does not run during its own exit.
        Ok(unsafe { phys_to_virt(page).add(address.as_usize()).read_volatile() })
    }

    fn nanos_to_ticks(nanos: u64) -> u64 {
        ((nanos as u128 * crate::arch::virtual_guest_tsc_per_ms() as u128) / 1_000_000)
            .min(u64::MAX as u128) as u64
    }

    fn service_pending_host_interrupt() {
        if local().defer.load(Ordering::Relaxed) {
            // SVM leaves the IRQ pending. Keep interrupts disabled until the
            // wrapper has restored the host registers, then let APIC deliver it.
            local().waiting.store(true, Ordering::Relaxed);
        } else {
            crate::arch::virtual_guest_poll_host_irq();
        }
    }

    fn dispatch_acknowledged_host_interrupt(vector: u8) {
        if local().defer.load(Ordering::Relaxed) {
            // VMX returns immediately after this callback. Dispatch before
            // leaving the IRQ guard, once the wrapper has restored registers.
            local().taken.store(vector.into(), Ordering::Relaxed);
        } else {
            crate::arch::virtual_guest_host_irq(vector);
        }
    }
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

const CR0_LEGACY_FPU_DISABLE: u64 = (1 << 2) | (1 << 3);
const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXSAVE: u64 = 1 << 18;

fn with_guest_controls<T>(legacy_fpu: bool, f: impl FnOnce() -> T) -> T {
    crate::sync::without_interrupts(|| {
        let cr0 = Control::Cr0.read();
        let cr4 = Control::Cr4.read();
        let cr2 = crate::arch::read_fault_address();
        let xsave = core::arch::x86_64::__cpuid(1).ecx & (1 << 26) != 0;
        // SAFETY: this test is confined to the active CPU. Keep interrupts
        // disabled until the original host controls have been restored.
        unsafe {
            if legacy_fpu {
                Control::Cr0.write(cr0 & !CR0_LEGACY_FPU_DISABLE).expect("enable test x87");
            }
            let fxsr = if legacy_fpu { CR4_OSFXSR } else { 0 };
            let osxsave = if xsave { CR4_OSXSAVE } else { 0 };
            Control::Cr4.write(cr4 | fxsr | osxsave).expect("enable test FPU controls");
        }
        let result = f();
        // SAFETY: no guest state is active here, and all values are from
        // this CPU before entering the scope.
        unsafe {
            core::arch::asm!("mov cr2, {}", in(reg) cr2, options(nostack, preserves_flags));
            Control::Cr4.write(cr4).expect("restore host CR4");
            Control::Cr0.write(cr0).expect("restore host CR0");
        }
        result
    })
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

fn guest_entry<T>(legacy_fpu: bool, run: impl FnOnce() -> T) -> T {
    crate::sync::without_interrupts(|| {
        local().defer.store(true, Ordering::Relaxed);
        let result = with_guest_controls(legacy_fpu, run);
        finish_host_irq();
        result
    })
}

fn run_guest(root: u64, extended: bool, probe: Option<Probe>) -> X86VcpuResult {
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
            X86VmExit::Halt => halted = true,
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
