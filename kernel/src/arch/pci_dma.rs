//! Ownership of DMA backing through PCI assignment retirement. Pages go back to the allocator
//! when the device is verified to be reset, or when an IOMMU has confirmed that the device does not
//! reach them. With an IOMMU before the device, both are asked for if the device can be reset.


use crate::mm::frame::{self, PhysicalBlock};
use crate::mm::tryarc::TryArc;
use crate::sync::Mutex;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

pub(super) type Address = (u16, u8, u8, u8);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetentionReason {
    Drain,
    Quiescence,
    Reset,
}

enum Owner {
    Driver { _charge: Charge },
    System(RetentionReason),
}

struct Charge {
    counter: Arc<AtomicU64>,
    pages: u64,
    assignment: Option<TryArc<AtomicU64>>,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.pages, Ordering::AcqRel);
        if let Some(assignment) = &self.assignment {
            assignment.fetch_sub(self.pages, Ordering::AcqRel);
        }
    }
}

const PRIVATE: u8 = 0;
const PINNED: u8 = 1;
const RECLAIMABLE: u8 = 2;

/// The CPU mapping and registry share this reference. Even after reset,
/// the last CPU mapping or in-flight TLB shootdown must finish before free.
pub(crate) struct Backing {
    block: Option<PhysicalBlock>,
    state: AtomicU8,
}

impl Backing {
    pub(crate) fn phys(&self) -> u64 {
        self.block.as_ref().expect("DMA backing").phys()
    }

    pub(crate) fn pages(&self) -> u64 {
        1 << self.block.as_ref().expect("DMA backing").order()
    }

    fn pin(&self) {
        self.state.store(PINNED, Ordering::Release);
    }

    fn pinned(&self) -> bool {
        self.state.load(Ordering::Acquire) == PINNED
    }
}

impl Drop for Backing {
    fn drop(&mut self) {
        let block = self.block.take().expect("DMA backing");
        match *self.state.get_mut() {
            PRIVATE => frame::free_block(block),
            RECLAIMABLE => {
                // SAFETY: this is the last backing reference and device
                // access has been retired and reset before authorizing free.
                unsafe {
                    core::ptr::write_bytes(crate::mm::phys_to_virt(block.phys()), 0,
                        (crate::mm::PAGE_SIZE << block.order()) as usize);
                }
                frame::free_block(block);
            }
            // Dropping bookkeeping alone must never release exposed pages.
            _ => { let _ = block.into_raw(); }
        }
    }
}

pub(crate) struct Staged {
    address: Address,
    pub(crate) backing: TryArc<Backing>,
    charge: Charge,
}

pub(super) fn stage(
    address: Address, order: usize, counter: &Arc<AtomicU64>, limit: u64,
    assignment: Option<(&TryArc<AtomicU64>, u64)>,
) -> Option<Staged> {
    let pages = 1u64.checked_shl(u32::try_from(order).ok()?)?;
    let reserve = |counter: &AtomicU64, limit: u64| {
        counter.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
            before.checked_add(pages).filter(|&after| after <= limit)
        }).ok()
    };
    reserve(counter, limit)?;
    let mut charge = Charge { counter: Arc::clone(counter), pages, assignment: None };
    if let Some((counter, limit)) = assignment {
        reserve(counter, limit)?;
        charge.assignment = Some(counter.clone());
    }
    let block = frame::alloc_dma32(frame::Account::Trusted, order)?;
    super::dma_ready(block.phys(), crate::mm::PAGE_SIZE << order);
    let backing = TryArc::new(Backing { block: Some(block), state: AtomicU8::new(PRIVATE) }).ok()?;
    Some(Staged { address, backing, charge })
}

struct Buffer {
    address: Address,
    backing: TryArc<Backing>,
    owner: Owner,
}

/// Returns the buffer's address for the device.
pub(super) fn commit(staged: Staged) -> Result<u64, Staged> {
    let mut buffers = BUFFERS.lock();
    if buffers.try_reserve(1).is_err() {
        return Err(staged);
    }
    let Some(seen) = super::dma_address(staged.address, staged.backing.phys(), staged.backing.pages() * crate::mm::PAGE_SIZE) else {
        return Err(staged);
    };
    let Staged { address, backing, charge } = staged;
    backing.pin();
    buffers.push(Buffer { address, backing, owner: Owner::Driver { _charge: charge } });
    Ok(seen)
}

static BUFFERS: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// A part of a virtual machine's memory, and where the guest sees it.
#[cfg(target_arch = "x86_64")]
pub(crate) type GuestMemory = (u64, TryArc<crate::mm::memobj::MemObject>);

/// The guest's memory that each lent card reaches (ADR-0067). Held here until the card cannot reach it, whatever
/// becomes of the guest and the program that has it.
#[cfg(target_arch = "x86_64")]
static LOANS: Mutex<Vec<Loan>> = Mutex::new(Vec::new());

#[cfg(target_arch = "x86_64")]
struct Loan {
    address: Address,
    /// The guest that has it ([`crate::virtual_guest`] numbers them).
    guest: u64,
    memory: Vec<GuestMemory>,
    /// No IOMMU keeps the card to it: only the guest's driver does.
    direct: bool,
    /// Why nobody can end it, when the driver is gone and the card has not stopped.
    retained: Option<RetentionReason>,
}

/// Linux never lets a device use what is below it (`reserve_real_mode`).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
const NO_DMA_BELOW: u64 = 1 << 20;

/// Let a card reach a guest's memory, and nothing else if an IOMMU stands before it. Without one the card uses real addresses,
/// so the guest's must be the same. Once: a second guest needs a new assignment.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(super) fn lend(address: Address, guest: u64, memory: &[GuestMemory]) -> Result<(), crate::cap::CapError> {
    use crate::cap::CapError;
    let mut held = Vec::new();
    held.try_reserve_exact(memory.len()).map_err(|_| CapError::NoMemory)?;
    held.extend(memory.iter().cloned());
    let mut loans = LOANS.lock();
    if loans.iter().any(|loan| loan.address == address) {
        return Err(CapError::Denied);
    }
    loans.try_reserve(1).map_err(|_| CapError::NoMemory)?;
    let direct = super::iommu::shielded(address).is_err_and(super::pci::NotLent::reaches_all);
    if direct {
        held.retain(|(start, _)| *start >= NO_DMA_BELOW);
        if held.is_empty() || !held.iter().all(|(start, object)| object.is_set_aside() && object.frame(0) == *start) {
            return Err(CapError::Denied);
        }
    } else {
        super::iommu::lend(address, memory).map_err(|_| CapError::NoMemory)?;
    }
    loans.push(Loan { address, guest, memory: held, direct, retained: None });
    Ok(())
}

/// More of a guest's memory, which comes while it runs: its cards may reach it once [`share`] has said where. Held here
/// from now on, by a number of the caller's instead of the guest's address.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn hold(guest: u64, memory: &GuestMemory) -> Result<(), crate::cap::CapError> {
    use crate::cap::CapError;
    let mut loans = LOANS.lock();
    for loan in loans.iter_mut().filter(|loan| loan.guest == guest) {
        // Without an IOMMU the card uses real addresses, and nothing could take it back.
        if loan.direct {
            return Err(CapError::Denied);
        }
        loan.memory.try_reserve(1).map_err(|_| CapError::NoMemory)?;
        loan.memory.push(memory.clone());
    }
    Ok(())
}

/// Let the guest's cards reach a part of what they [hold](hold). [`settle`] afterwards.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn share(guest: u64, at: u64, phys: u64, bytes: u64) -> Result<(), ()> {
    // Under the lock nobody else can be given the card.
    let loans = LOANS.lock();
    loans.iter().filter(|loan| loan.guest == guest).try_for_each(|loan| super::iommu::share(loan.address, at, phys, bytes))
}

/// Take a part back. Nothing there is fine too.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn unshare(guest: u64, at: u64, bytes: u64) {
    LOANS.lock().iter().filter(|loan| loan.guest == guest).for_each(|loan| super::iommu::unshare(loan.address, at, bytes));
}

/// Wait until the guest's cards have what they were given, and nothing of what was taken back. `false`: one of them may
/// still reach it.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn settle(guest: u64) -> bool {
    let mut done = true;
    for loan in LOANS.lock().iter().filter(|loan| loan.guest == guest) {
        done &= super::iommu::settle(loan.address);
    }
    done
}

/// End what [`hold`] began for the memory with the number `key`, once it is settled. The caller has the memory too, so nothing is
/// freed under the lock.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn let_go(guest: u64, key: u64) {
    for loan in LOANS.lock().iter_mut().filter(|loan| loan.guest == guest) {
        loan.memory.retain(|memory| memory.0 != key);
    }
}

pub(super) fn lent(address: Address) -> bool {
    #[cfg(target_arch = "x86_64")]
    return LOANS.lock().iter().any(|loan| loan.address == address);
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = address;
        false
    }
}

/// Has a card a guest's memory without an IOMMU before it?
pub(super) fn lent_directly(address: Address) -> bool {
    #[cfg(target_arch = "x86_64")]
    return LOANS.lock().iter().any(|loan| loan.address == address && loan.direct);
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = address;
        false
    }
}

/// May a card that nothing holds back still write to the memory set aside for the guest? Then nobody can have it again.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
pub(crate) fn any_lent_directly() -> bool {
    LOANS.lock().iter().any(|loan| loan.direct)
}

/// The card cannot reach the guest's memory any more. `true` if it could.
fn end_loan(address: Address) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let loan = {
            let mut loans = LOANS.lock();
            loans.iter().position(|loan| loan.address == address).map(|at| loans.swap_remove(at))
        };
        loan.is_some()
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = address;
        false
    }
}

/// Move potentially exposed pages to system ownership before the supervisor
/// releases the device. This path does not allocate and runs on driver fault.
pub(super) fn retire(address: Address, reason: RetentionReason) -> bool {
    let mut retained = lent(address);
    #[cfg(target_arch = "x86_64")]
    if let Some(loan) = LOANS.lock().iter_mut().find(|loan| loan.address == address) {
        loan.retained.get_or_insert(reason);
    }
    BUFFERS.lock().retain_mut(|buffer| {
        if buffer.address != address {
            return true;
        }
        match &buffer.owner {
            Owner::System(_) => {
                retained = true;
                true
            }
            Owner::Driver { .. } if buffer.backing.pinned() => {
                buffer.owner = Owner::System(reason);
                retained = true;
                true
            }
            Owner::Driver { .. } => false,
        }
    });
    retained
}

pub(super) fn needs_reset(address: Address) -> bool {
    lent(address) || BUFFERS.lock().iter().any(|buffer| buffer.address == address && buffer.backing.pinned())
}

pub(super) fn reclaim(reset: super::pci::VerifiedDirectDmaReset) {
    reclaim_detached(reset.address());
}

/// As [`reclaim`], when `dma_detach` has answered `Confirmed`. `true` if the device had known the
/// address of any of them.
pub(super) fn reclaim_detached(address: Address) -> bool {
    let mut exposed = end_loan(address);
    loop {
        let buffer = {
            let mut buffers = BUFFERS.lock();
            let Some(index) = buffers.iter().position(|buffer| buffer.address == address) else {
                return exposed;
            };
            buffers.swap_remove(index)
        };
        exposed |= buffer.backing.pinned();
        buffer.backing.state.store(RECLAIMABLE, Ordering::Release);
        drop(buffer);
    }
}

pub(crate) fn orphan_pages() -> u64 {
    for_each_orphan(|_, _, _| {})
}

/// Visit orphan records and count their pages in one registry pass.
/// The visitor must not call back into the registry.
pub(crate) fn for_each_orphan(mut visit: impl FnMut(Address, u64, RetentionReason)) -> u64 {
    let mut total = 0;
    #[cfg(target_arch = "x86_64")]
    for loan in LOANS.lock().iter() {
        let Some(reason) = loan.retained else { continue };
        let pages = loan.memory.iter().map(|(_, object)| object.pages()).sum();
        visit(loan.address, pages, reason);
        total += pages;
    }
    for buffer in BUFFERS.lock().iter() {
        match buffer.owner {
            Owner::System(reason) => {
                visit(buffer.address, buffer.backing.pages(), reason);
                total += buffer.backing.pages();
            }
            Owner::Driver { .. } => {}
        }
    }
    total
}

/// Internal test identifier, not a device address or an ABI handle.
#[cfg(feature = "selftest")]
pub(super) struct BufferId(u64);

#[cfg(feature = "selftest")]
pub(super) fn allocate(
    address: Address,
    order: usize,
    bus_mastering_or_unknown: bool,
    counter: &Arc<AtomicU64>,
    limit: u64,
) -> Option<BufferId> {
    let Staged { address, backing, charge } = stage(address, order, counter, limit, None)?;
    let mut buffers = BUFFERS.lock();
    buffers.try_reserve(1).ok()?;
    let phys = backing.phys();
    if bus_mastering_or_unknown {
        backing.pin();
    }
    buffers.push(Buffer { address, backing, owner: Owner::Driver { _charge: charge } });
    Some(BufferId(phys))
}

/// Publish a test record that was already inserted by the fixture.
#[cfg(feature = "selftest")]
pub(super) fn publish(id: &BufferId) -> Option<u64> {
    let mut buffers = BUFFERS.lock();
    let buffer = buffers.iter_mut().find(|buffer| {
        buffer.backing.phys() == id.0 && matches!(buffer.owner, Owner::Driver { .. })
    })?;
    buffer.backing.pin();
    Some(buffer.backing.phys())
}

#[cfg(feature = "selftest")]
pub(super) fn test_phys(id: &BufferId) -> u64 {
    id.0
}

#[cfg(feature = "selftest")]
pub(super) fn test_drop_records() -> bool {
    use frame::{PageState, page_state};

    // This address is reserved for the fixture. The real xHCI orphan
    // records must remain available for the shell reporting test.
    let address = (u16::MAX, u8::MAX, 31, 7);
    let charge = Arc::new(AtomicU64::new(0));
    let Ok(assignment) = TryArc::new(AtomicU64::new(0)) else { return false };
    let failed_backing = stage(address, 40, &charge, u64::MAX, Some((&assignment, u64::MAX))).is_none()
        && charge.load(Ordering::Acquire) == 0
        && assignment.load(Ordering::Acquire) == 0;
    let Some(staged) = stage(address, 0, &charge, 4, Some((&assignment, 1))) else { return false };
    let full = stage(address, 0, &charge, 4, Some((&assignment, 1))).is_none()
        && charge.load(Ordering::Acquire) == 1
        && assignment.load(Ordering::Acquire) == 1;
    drop(staged);
    if !failed_backing || !full || charge.load(Ordering::Acquire) != 0
        || assignment.load(Ordering::Acquire) != 0
    {
        return false;
    }
    let before = orphan_pages();
    let result = (|| {
        let alloc_rollback = allocate(address, 40, false, &charge, u64::MAX).is_none()
            && charge.load(Ordering::Acquire) == 0;
        let private = allocate(address, 0, false, &charge, 4)?;
        let published = allocate(address, 0, false, &charge, 4)?;
        let active = allocate(address, 0, true, &charge, 4)?;
        let orphan = allocate(address, 0, false, &charge, 4)?;
        let published_phys = publish(&published)?;
        let orphan_phys = publish(&orphan)?;

        // Remove live records independently of retirement. Then retire and
        // remove an orphan record, exercising both destructor paths.
        BUFFERS.lock().retain(|buffer| {
            buffer.address != address || buffer.backing.phys() == orphan_phys
        });
        let private_freed = page_state(private.0) == PageState::Free;
        let live_pinned = page_state(published_phys) == PageState::Allocated
            && page_state(active.0) == PageState::Allocated;
        let retired = retire(address, RetentionReason::Reset);
        let orphan_counted = orphan_pages() == before + 1 && publish(&orphan).is_none();
        BUFFERS.lock().retain(|buffer| buffer.address != address);
        let orphan_pinned = page_state(orphan_phys) == PageState::Allocated;
        let charge_released = charge.load(Ordering::Acquire) == 0;
        crate::println!(
            "TEST: pci_dma_drop private_freed={} live_pinned={} orphan_pinned={} uncharged={}",
            private_freed, live_pinned, orphan_pinned, charge_released
        );
        Some(alloc_rollback && private_freed && live_pinned && retired && orphan_counted && orphan_pinned
            && charge_released && orphan_pages() == before)
    })();
    BUFFERS.lock().retain(|buffer| buffer.address != address);
    result == Some(true)
}
