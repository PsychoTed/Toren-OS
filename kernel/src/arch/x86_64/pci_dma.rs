//! Ownership of direct physical DMA backing through PCI assignment retirement.
//! Buffers with IOMMU mappings require separate proof of unmap and completed
//! invalidation before entering the allocator.
//! Buffer provisioning is exercised by self-tests until a driver ABI and
//! a verified device completion path are available.

use crate::i18n::Msg;
use crate::mm::frame::{self, PhysicalBlock};
use crate::sync::Mutex;
#[cfg(feature = "selftest")]
use alloc::sync::Arc;
use alloc::vec::Vec;
#[cfg(feature = "selftest")]
use core::sync::atomic::{AtomicU64, Ordering};

pub(super) type Address = (u16, u8, u8, u8);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetentionReason {
    Drain,
    Quiescence,
    Reset,
}

impl RetentionReason {
    pub(crate) fn message(self) -> Msg {
        match self {
            Self::Drain => Msg::DmaOrphanDrain,
            Self::Quiescence => Msg::DmaOrphanQuiescence,
            Self::Reset => Msg::DmaOrphanReset,
        }
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Drain => "PCIe transaction drain failed",
            Self::Quiescence => "device quiescence not verified",
            Self::Reset => "DMA reset and invalidation not verified",
        }
    }
}

enum Owner {
    #[cfg(feature = "selftest")]
    Driver { _charge: Charge },
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    System(RetentionReason),
}

#[cfg(feature = "selftest")]
struct Charge {
    counter: Arc<AtomicU64>,
    pages: u64,
}

#[cfg(feature = "selftest")]
impl Drop for Charge {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.pages, Ordering::AcqRel);
    }
}

struct Buffer {
    address: Address,
    pages: u64,
    // Only private pages retain the allocator's owning token. Publishing
    // consumes it. Removing exposed metadata cannot free the underlying pages.
    private: Option<PhysicalBlock>,
    phys: u64,
    owner: Owner,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if let Some(block) = self.private.take() {
            frame::free_block(block);
        }
    }
}

static BUFFERS: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// Move potentially exposed pages to system ownership before the supervisor
/// releases the device. This path does not allocate and runs on driver fault.
pub(super) fn retire(address: Address, reason: RetentionReason) -> bool {
    let mut retained = false;
    BUFFERS.lock().retain_mut(|buffer| {
        if buffer.address != address {
            return true;
        }
        let _ = reason;
        match &buffer.owner {
            Owner::System(_) => {
                retained = true;
                true
            }
            #[cfg(feature = "selftest")]
            Owner::Driver { .. } if buffer.private.is_none() => {
                buffer.owner = Owner::System(reason);
                retained = true;
                true
            }
            #[cfg(feature = "selftest")]
            Owner::Driver { .. } => false,
        }
    });
    retained
}

pub(super) fn needs_reset(address: Address) -> bool {
    BUFFERS.lock().iter().any(|buffer| buffer.address == address && buffer.private.is_none())
}

pub(super) fn reclaim(reset: super::pci::VerifiedDirectDmaReset) {
    let address = reset.address();
    loop {
        let buffer = {
            let mut buffers = BUFFERS.lock();
            let Some(index) = buffers.iter().position(|buffer| buffer.address == address) else {
                break;
            };
            buffers.swap_remove(index)
        };
        if buffer.private.is_none() {
            let order = buffer.pages.trailing_zeros() as usize;
            // SAFETY: this record alone owns the block left allocated by
            // pin(). The reset proves the function has forgotten its DMA
            // addresses and has no translations or transactions outstanding.
            // Driver access was revoked before the reset. The record was
            // removed under the lock, so it cannot be reclaimed twice.
            unsafe {
                core::ptr::write_bytes(crate::mm::phys_to_virt(buffer.phys), 0,
                    (crate::mm::PAGE_SIZE << order) as usize);
                frame::free_raw(buffer.phys, order);
            }
        }
    }
}

pub(crate) fn orphan_pages() -> u64 {
    for_each_orphan(|_, _, _| {})
}

/// Visit orphan records and count their pages in one registry pass.
/// The visitor must not call back into the registry.
pub(crate) fn for_each_orphan(mut visit: impl FnMut(Address, u64, RetentionReason)) -> u64 {
    let mut total = 0;
    for buffer in BUFFERS.lock().iter() {
        match buffer.owner {
            Owner::System(reason) => {
                visit(buffer.address, buffer.pages, reason);
                total += buffer.pages;
            }
            #[cfg(feature = "selftest")]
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
    let pages = 1u64.checked_shl(u32::try_from(order).ok()?)?;
    counter.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
        before.checked_add(pages).filter(|&after| after <= limit)
    }).ok()?;
    let charge = Charge { counter: Arc::clone(counter), pages };
    let mut buffers = BUFFERS.lock();
    buffers.try_reserve(1).ok()?;
    let block = frame::alloc_block(order)?;
    let phys = block.phys();
    let mut buffer = Buffer {
        address, pages, phys,
        private: Some(block),
        owner: Owner::Driver { _charge: charge },
    };
    if bus_mastering_or_unknown {
        buffer.pin();
    }
    buffers.push(buffer);
    Some(BufferId(phys))
}

#[cfg(feature = "selftest")]
impl Buffer {
    fn pin(&mut self) {
        if let Some(block) = self.private.take() {
            let _ = block.into_raw();
        }
    }
}

/// The only publication path. Consume the reclaimable token under the lock
/// before returning an address to the caller.
#[cfg(feature = "selftest")]
pub(super) fn publish(id: &BufferId) -> Option<u64> {
    let mut buffers = BUFFERS.lock();
    let buffer = buffers.iter_mut().find(|buffer| {
        buffer.phys == id.0 && matches!(buffer.owner, Owner::Driver { .. })
    })?;
    buffer.pin();
    Some(buffer.phys)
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
            buffer.address != address || buffer.phys == orphan_phys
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
