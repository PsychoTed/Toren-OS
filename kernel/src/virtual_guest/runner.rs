use core::sync::atomic::{AtomicU64, Ordering};

use super::{GUEST_RESULT, GuestMemory, frame, phys_to_virt};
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

pub(crate) fn run_selftest() -> X86VcpuResult {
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
        return Err(X86VcpuError::Unsupported);
    }
    crate::test::line(format_args!("virtual_guest format={format:?}"));

    let before = frame::stats().1;
    for attempt in 1..=4 {
        crate::test::line(format_args!("virtual_guest attempt={attempt}"));
        crate::sync::without_interrupts(|| run_once(format))?;
        let after = frame::stats().1;
        if after != before {
            crate::test::line(format_args!(
                "virtual_guest stage=frame_accounting fail before={before} after={after}"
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

fn run_once(format: X86NestedPagingFormat) -> X86VcpuResult {
    let memory = check_stage(
        "guest_memory_alloc",
        GuestMemory::new(format).ok_or(X86VcpuError::NoMemory),
    )?;
    if !memory.check() {
        return check_stage("guest_memory_check", Err(X86VcpuError::BadState));
    }
    let root = check_stage(
        "nested_table_root",
        memory.tables[0].as_ref().ok_or(X86VcpuError::BadState),
    )?.phys();
    let mut cpu = check_stage("cpu_state_new", X86PerCpuState::<Host>::new(0))?;

    // Biblioteket ändrar CR4 under initiering och CR2 under gästväxling.
    // SAFETY: kärntest på enda aktiva processorn, med lokala avbrott av.
    let (cr2, cr4): (u64, u64);
    unsafe {
        core::arch::asm!("mov {}, cr2", "mov {}, cr4", out(reg) cr2, out(reg) cr4, options(nostack, preserves_flags));
    }
    let result = if let Err(error) = check_stage("hardware_enable", cpu.hardware_enable()) {
        Err(error)
    } else {
        let result = run_guest(root);
        // run_guest har redan förstört vCPU:n, även vid fel.
        cpu.hardware_disable().expect("kunde inte stänga den virtuella processorn");
        result
    };
    // SAFETY: inga aktiva VMCS eller gäster efter hardware_disable.
    unsafe {
        core::arch::asm!("mov cr2, {}", "mov cr4, {}", in(reg) cr2, in(reg) cr4, options(nostack, preserves_flags));
    }
    result
}

fn run_guest(root: u64) -> X86VcpuResult {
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
    let result = (|| {
        for _ in 0..16 {
            match check_stage("vcpu_run", guest.run())? {
                X86VmExit::Hypercall { nr: GUEST_RESULT, .. } => return Ok(()),
                X86VmExit::Nothing | X86VmExit::PreemptionTimer => {}
                exit => {
                    crate::test::line(format_args!("virtual_guest stage=guest_exit fail exit={exit:?}"));
                    return Err(X86VcpuError::InvalidData);
                }
            }
        }
        check_stage("exit_limit", Err(X86VcpuError::BadState))
    })();
    check_stage("vcpu_unbind", guest.unbind())?;
    result
}
