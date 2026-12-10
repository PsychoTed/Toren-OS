use core::sync::atomic::{AtomicU64, Ordering};

use super::{GUEST_RESULT, GuestMemory, LONG_PROGRAM, frame, phys_to_virt};
use x86_vcpu::{
    X86GuestPhysAddr, X86HostOps, X86HostPhysAddr, X86HostVirtAddr, X86NestedPagingConfig,
    X86NestedPagingFormat, X86PerCpuState, X86Vcpu, X86VcpuError, X86VcpuResult,
    X86VcpuSetupConfig, X86VmExit,
};
use x86_vlapic::{
    X86InterruptVector, X86TimerCallback, X86VcpuId, X86VlapicError, X86VlapicHostOps,
    X86VlapicResult, X86VmId,
};

struct Host;

// vLAPIC-konstruktorn förutsätter att den får en sida. Reservera den
// innan konstruktorn anropas, så att minnesbrist ger ett testfel.
static APIC_FRAME: AtomicU64 = AtomicU64::new(0);

impl X86VlapicHostOps for Host {
    type TimerHandle = ();

    fn alloc_frame() -> Option<x86_vlapic::X86HostPhysAddr> {
        let address = APIC_FRAME.swap(0, Ordering::Relaxed);
        (address != 0).then(|| x86_vlapic::X86HostPhysAddr::from_usize(address as usize))
    }

    fn dealloc_frame(paddr: x86_vlapic::X86HostPhysAddr) {
        // SAFETY: vLAPIC lämnar tillbaka en sida från alloc_frame.
        unsafe { frame::free_raw(paddr.as_usize() as u64, 0) }
    }

    fn phys_to_virt(paddr: x86_vlapic::X86HostPhysAddr) -> x86_vlapic::X86HostVirtAddr {
        x86_vlapic::X86HostVirtAddr::from_usize(phys_to_virt(paddr.as_usize() as u64) as usize)
    }

    fn virt_to_phys(vaddr: x86_vlapic::X86HostVirtAddr) -> x86_vlapic::X86HostPhysAddr {
        let (phys, _) = crate::arch::paging::translate(vaddr.as_usize() as u64)
            .expect("vLAPIC-sidan ska ligga i kärnans adressrymd");
        x86_vlapic::X86HostPhysAddr::from_usize(phys as usize)
    }

    fn current_time_nanos() -> u64 {
        crate::arch::monotonic_ns()
    }

    fn register_timer(_: u64, _: X86TimerCallback) -> X86VlapicResult<()> {
        Err(X86VlapicError::Unsupported)
    }

    unsafe fn register_hard_timer(_: u64, _: X86TimerCallback) -> X86VlapicResult<()> {
        Err(X86VlapicError::Unsupported)
    }

    fn cancel_timer(_: ()) -> X86VlapicResult {
        Err(X86VlapicError::Unsupported)
    }

    fn current_vm_id() -> X86VmId { 0 }
    fn current_vm_vcpu_num() -> usize { 1 }
    fn current_vm_active_vcpus() -> usize { 1 }
    fn active_vcpus(id: X86VmId) -> Option<usize> { (id == 0).then_some(1) }

    fn inject_interrupt(_: X86VmId, _: X86VcpuId, _: X86InterruptVector) -> X86VlapicResult {
        Err(X86VlapicError::Unsupported)
    }
}

impl X86HostOps for Host {
    fn alloc_frame() -> Option<X86HostPhysAddr> {
        frame::alloc().map(|page| X86HostPhysAddr::from_usize(page.into_raw() as usize))
    }

    fn dealloc_frame(paddr: X86HostPhysAddr) {
        <Self as X86VlapicHostOps>::dealloc_frame(x86_vlapic::X86HostPhysAddr::from_usize(paddr.as_usize()));
    }

    fn alloc_contiguous_frames(count: usize, align: usize) -> Option<X86HostPhysAddr> {
        if count == 0 || align != crate::mm::PAGE_SIZE as usize {
            return None;
        }
        let order = count.checked_next_power_of_two()?.trailing_zeros() as usize;
        frame::alloc_block(order).map(|block| X86HostPhysAddr::from_usize(block.into_raw() as usize))
    }

    fn dealloc_contiguous_frames(address: X86HostPhysAddr, count: usize) {
        let pages = count.checked_next_power_of_two().expect("antal sidor från SVM");
        // SAFETY: biblioteket lämnar tillbaka samma adress och antal som vid allokering.
        unsafe { frame::free_raw(address.as_usize() as u64, pages.trailing_zeros() as usize) };
    }

    fn phys_to_virt(paddr: X86HostPhysAddr) -> X86HostVirtAddr {
        X86HostVirtAddr::from_usize(phys_to_virt(paddr.as_usize() as u64) as usize)
    }

    // Inget allmänt gästminne exponeras via återanropet.
    fn read_guest_u8(_: X86GuestPhysAddr) -> X86VcpuResult<u8> {
        Err(X86VcpuError::InvalidInput)
    }

    fn nanos_to_ticks(nanos: u64) -> u64 {
        ((nanos as u128 * crate::arch::virtual_guest_tsc_per_ms() as u128) / 1_000_000)
            .min(u64::MAX as u128) as u64
    }

    fn service_pending_host_interrupt() {
        crate::arch::virtual_guest_poll_host_irq();
    }

    fn dispatch_acknowledged_host_interrupt(vector: u8) {
        crate::arch::virtual_guest_host_irq(vector);
    }
}

fn check_stage<T>(stage: &str, result: X86VcpuResult<T>) -> X86VcpuResult<T> {
    if let Err(error) = &result {
        crate::test::line(format_args!("virtual_guest stage={stage} fail error={error:?}"));
    }
    result
}

pub(crate) fn run_selftest(extended: bool) -> X86VcpuResult {
    if crate::arch::smp::online_count() != 1 {
        return Err(X86VcpuError::Unsupported);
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
    crate::test::line(format_args!("virtual_guest format={format:?}"));

    if extended {
        if format != X86NestedPagingFormat::Ept {
            return check_stage("extended_requires_vmx", Err(X86VcpuError::Unsupported));
        }
        let features = core::arch::x86_64::__cpuid(1).edx;
        const LEGACY_FPU: u32 = (1 << 0) | (1 << 24) | (1 << 25);
        if features & LEGACY_FPU != LEGACY_FPU {
            return check_stage("extended_requires_fxsave", Err(X86VcpuError::Unsupported));
        }
        // Starta tomgångstråden och värm allokatorn före jämförelsen.
        crate::sched::sleep_ms(20);
        run_once(format, true)?;
        crate::sched::reap();
    }
    let before = memory_usage();
    for attempt in 1..=4 {
        crate::test::line(format_args!("virtual_guest attempt={attempt}"));
        if extended {
            run_once(format, true)?;
            crate::sched::reap();
        } else {
            crate::sync::without_interrupts(|| run_once(format, false))?;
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

fn run_once(format: X86NestedPagingFormat, extended: bool) -> X86VcpuResult {
    let memory = check_stage(
        "guest_memory_alloc",
        if extended { GuestMemory::with_program(format, &LONG_PROGRAM) }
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

    let saved = crate::sync::without_interrupts(|| {
        // SAFETY: testet kör på enda aktiva kärnan med avbrott av.
        let (cr0, cr2, cr4): (u64, u64, u64);
        unsafe {
            core::arch::asm!("mov {}, cr0", "mov {}, cr2", "mov {}, cr4",
                out(reg) cr0, out(reg) cr2, out(reg) cr4, options(nostack, preserves_flags));
            if extended {
                // Tillåt FXSAVE och x87 för detta interna prov.
                core::arch::asm!("mov cr0, {}", "mov cr4, {}",
                    in(reg) cr0 & !0xc_u64, in(reg) cr4 | (1 << 9), options(nostack, preserves_flags));
            }
        }
        let result = check_stage("hardware_enable", cpu.hardware_enable());
        ((cr0, cr2, cr4), result)
    });
    let ((cr0, cr2, cr4), enabled) = saved;
    let result = if enabled.is_ok() {
        let result = run_guest(root, extended);
        // run_guest har redan förstört vCPU:n, även vid fel.
        crate::sync::without_interrupts(|| cpu.hardware_disable())
            .expect("kunde inte stänga den virtuella processorn");
        result
    } else {
        enabled
    };
    crate::sync::without_interrupts(|| {
        // SAFETY: gästen är stängd och värdens ursprungliga värden återställs.
        unsafe {
            core::arch::asm!("mov cr2, {}", "mov cr4, {}", "mov cr0, {}",
                in(reg) cr2, in(reg) cr4, in(reg) cr0, options(nostack, preserves_flags));
        }
    });
    result
}

fn run_guest(root: u64, extended: bool) -> X86VcpuResult {
    let apic = check_stage("apic_alloc", frame::alloc().ok_or(X86VcpuError::NoMemory))?;
    APIC_FRAME.store(apic.into_raw(), Ordering::Relaxed);
    let guest = X86Vcpu::<Host>::new_with_config(0, 0, Default::default());
    let unused = APIC_FRAME.swap(0, Ordering::Relaxed);
    if unused != 0 {
        // SAFETY: vLAPIC tog aldrig sidan. Den ägs fortfarande av testet.
        unsafe { frame::free_raw(unused, 0) };
    }
    let mut guest = check_stage("vcpu_new", guest)?;
    check_stage("vcpu_entry", guest.set_entry(X86GuestPhysAddr::from_usize(0)))?;
    check_stage("vcpu_nested_table", guest.set_nested_page_table(
        X86NestedPagingConfig::new(X86HostPhysAddr::from_usize(root as usize), 4, 48, 0),
    ))?;
    // Det fasta testprogrammet behöver varken avkodning eller en gästenhet.
    check_stage("vcpu_setup", guest.setup(X86VcpuSetupConfig::default()))?;
    check_stage("vcpu_bind", guest.bind())?;
    let result = if extended {
        run_extended(&mut guest)
    } else {
        (|| {
            for _ in 0..16 {
                match check_stage("vcpu_run", guest.run())? {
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

fn run_extended(guest: &mut X86Vcpu<Host>) -> X86VcpuResult {
    use core::sync::atomic::AtomicBool;

    static WORKER_DONE: AtomicBool = AtomicBool::new(false);
    let mut guest_fpu = LegacyFpu::initial();
    let mut observed_irq = false;
    let deadline = crate::arch::monotonic_ns().saturating_add(5_000_000_000);
    for _ in 0..4096 {
        let (exit, irq, host_ok) = crate::sync::without_interrupts(|| {
            let ticks = crate::time::ticks();
            let mut original = LegacyFpu::initial();
            let mut marker = LegacyFpu::initial();
            let mut actual = LegacyFpu::initial();
            // SAFETY: värdens original sparas före ändringar. Bilderna har
            // rätt storlek och justering och sparas tillbaka före trådbyte.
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
            let original_cr2 = crate::arch::read_fault_address();
            let exit = guest.run();
            unsafe {
                core::arch::asm!(
                    "fxsave64 [{guest}]", "fxrstor64 [{marker}]",
                    "fxsave64 [{actual}]", "fxrstor64 [{original}]", "mov cr2, {cr2}",
                    guest = in(reg) guest_fpu.0.as_mut_ptr(),
                    marker = in(reg) marker.0.as_ptr(),
                    actual = in(reg) actual.0.as_mut_ptr(),
                    original = in(reg) original.0.as_ptr(),
                    cr2 = in(reg) original_cr2,
                    options(nostack, preserves_flags)
                );
            }
            (exit, crate::time::ticks() != ticks, actual.st0_matches(0, 0))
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
