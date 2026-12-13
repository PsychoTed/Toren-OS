//! Ownership of pinned DMA backing through PCI assignment retirement.
//! Buffer provisioning is exercised by self-tests until a driver ABI and
//! a verified device completion path are available.

use crate::mm::frame::{self, PhysicalBlock};
use crate::sync::Mutex;
#[cfg(feature = "selftest")]
use alloc::sync::Arc;
use alloc::vec::Vec;
#[cfg(feature = "selftest")]
use core::sync::atomic::{AtomicU64, Ordering};

pub(super) type Address = (u16, u8, u8, u8);

enum Owner {
    // These states are constructed by the self-test until provisioning is wired.
    #[cfg(feature = "selftest")]
    Driver { charge: Arc<AtomicU64>, exposed: bool },
    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    System(&'static str),
}

struct Buffer {
    address: Address,
    block: Option<PhysicalBlock>,
    owner: Owner,
}

static BUFFERS: Mutex<Vec<Buffer>> = Mutex::new(Vec::new());

/// Move potentially exposed pages to system ownership before the supervisor
/// releases the device. This path does not allocate and runs on driver fault.
pub(super) fn retire(address: Address, reason: &'static str) -> bool {
    let mut retained = false;
    let mut buffers = BUFFERS.lock();
    buffers.retain_mut(|buffer| {
        if buffer.address != address {
            return true;
        }
        let _ = reason;
        match &buffer.owner {
            Owner::System(_) => {
                retained = true;
                true
            },
            #[cfg(feature = "selftest")]
            Owner::Driver { charge, exposed } => {
                charge.fetch_sub(1 << buffer.block.as_ref().expect("registered DMA backing").order(), Ordering::AcqRel);
                if *exposed {
                    buffer.owner = Owner::System(reason);
                    retained = true;
                    true
                } else {
                    false
                }
            }
        }
    });
    retained
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // Only unpublished buffers are removed by retirement. System-owned
        // buffers remain in the static registry until a verified reset path
        // is implemented. No physical addresses are returned to user space.
        let block = self.block.take().expect("registered DMA backing");
        frame::free_block(block);
    }
}

pub(crate) fn orphan_pages() -> u64 {
    BUFFERS.lock().iter().filter_map(|buffer| match buffer.owner {
        Owner::System(_) => Some(1 << buffer.block.as_ref()?.order()),
        #[cfg(feature = "selftest")]
        Owner::Driver { .. } => None,
    }).sum()
}

pub(crate) fn for_each_orphan(mut visit: impl FnMut(Address, u64, &'static str)) {
    for buffer in BUFFERS.lock().iter() {
        match buffer.owner {
            Owner::System(reason) => {
                if let Some(block) = &buffer.block {
                    visit(buffer.address, 1 << block.order(), reason);
                }
            }
            #[cfg(feature = "selftest")]
            Owner::Driver { .. } => {}
        }
    }
}

#[cfg(feature = "selftest")]
pub(super) fn allocate(
    address: Address,
    order: usize,
    exposed: bool,
    charge: &Arc<AtomicU64>,
    limit: u64,
) -> Option<u64> {
    let pages = 1u64.checked_shl(u32::try_from(order).ok()?)?;
    charge.try_update(Ordering::AcqRel, Ordering::Acquire, |before| {
        before.checked_add(pages).filter(|&after| after <= limit)
    }).ok()?;
    let result = (|| {
        let mut buffers = BUFFERS.lock();
        buffers.try_reserve(1).ok()?;
        let block = frame::alloc_block(order)?;
        let phys = block.phys();
        buffers.push(Buffer {
            address,
            block: Some(block),
            owner: Owner::Driver { charge: Arc::clone(charge), exposed },
        });
        Some(phys)
    })();
    if result.is_none() {
        charge.fetch_sub(pages, Ordering::AcqRel);
    }
    result
}
