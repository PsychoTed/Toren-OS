use crate::arch::cpu::{self as host_cpu, Control};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU16, Ordering};

use crate::mm::{frame, phys_to_virt};
use x86_vcpu::{
    X86GuestPhysAddr, X86HostOps, X86HostPhysAddr, X86HostVirtAddr, X86PerCpuState, X86VcpuError, X86VcpuResult,
};

use super::vm::Memory;

pub(super) struct Host;

/// The test guest's only page, which its first entry maps at guest physical address 0.
#[cfg(feature = "selftest")]
pub(super) static GUEST_PAGE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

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

#[cfg(feature = "selftest")]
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

    fn verw_clears() -> bool {
        host_cpu::verw_clears()
    }

    // There is only memory that comes and goes. In the guest the program that uses it when it is gone ends, and nothing else.
    fn refuses_access(address: X86GuestPhysAddr) -> bool {
        address.as_usize() as u64 >= super::vm::ADDRESS_END
    }

    // Only for decoding the guest's own instructions.
    fn read_guest_u8(address: X86GuestPhysAddr) -> X86VcpuResult<u8> {
        let memory = local().memory.load(Ordering::Relaxed);
        // SAFETY: Whoever set it keeps it until the guest has left and this is null again.
        if let Some(memory) = unsafe { memory.as_ref() } {
            return memory.read(address.as_usize() as u64).ok_or(X86VcpuError::InvalidInput);
        }
        #[cfg(feature = "selftest")]
        {
            let page = GUEST_PAGE.load(Ordering::Relaxed);
            if page != 0 && address.as_usize() < crate::mm::PAGE_SIZE as usize {
                // SAFETY: The page is the running guest's, and the guest does not run during its own exit.
                return Ok(unsafe { phys_to_virt(page).add(address.as_usize()).read_volatile() });
            }
        }
        Err(X86VcpuError::InvalidInput)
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

    fn handle_nmi() {
        #[cfg(feature = "selftest")]
        super::vm::NMI_EXITS.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
        // SAFETY: the kernel's own NMI handler, on its own stack, as if the NMI had come to the kernel.
        unsafe { core::arch::asm!("int 2") };
    }
}

pub(super) const CR0_LEGACY_FPU_DISABLE: u64 = (1 << 2) | (1 << 3);
pub(super) const CR4_OSFXSR: u64 = 1 << 9;
const CR4_OSXSAVE: u64 = 1 << 18;

pub(super) fn with_guest_controls<T>(legacy_fpu: bool, f: impl FnOnce() -> T) -> T {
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

#[cfg(feature = "selftest")]
pub(super) fn guest_entry<T>(legacy_fpu: bool, run: impl FnOnce() -> T) -> T {
    crate::sync::without_interrupts(|| {
        local().defer.store(true, Ordering::Relaxed);
        let result = with_guest_controls(legacy_fpu, run);
        finish_host_irq();
        result
    })
}
