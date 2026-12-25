//! Virtio over PCI (modern transport): which functions a driver may be
//! assigned, and the device reset that the kernel performs before a grant
//! and when it retires one (virtio 1.2, sections 2.4 and 4.1).
#![forbid(unsafe_code)]

const VIRTIO_VENDOR: u16 = 0x1af4;
/// Modern-only virtio-blk: 0x1040 + device type 2. Transitional IDs
/// (0x1001) keep a legacy I/O BAR and are not assigned.
const VIRTIO_BLOCK_MODERN: u16 = 0x1042;
/// Vendor-specific PCI capability carrying a virtio structure location.
pub(super) const VENDOR_CAPABILITY: u8 = 0x09;
const COMMON_CFG: u8 = 1;
/// `device_status` in the common configuration structure.
pub(super) const DEVICE_STATUS: u64 = 0x14;
/// VIRTIO_F_ACCESS_PLATFORM (bit 33, virtio 1.2 section 6): the device is behind the IOMMU like
/// real ones. Without it a virtual device takes every address as a physical one. This is the bit
/// in the second half of the features.
const ACCESS_PLATFORM: u32 = 1 << 1;
/// What to write to `device_feature_select`, at 0, to see that half in `device_feature`, at 4.
pub(super) const SECOND_HALF: u32 = 1;

pub(super) fn uses_iommu(second_half: u32) -> bool {
    second_half & ACCESS_PLATFORM != 0
}
/// Reset is complete when `device_status` reads 0. QEMU completes it
/// synchronously; hardware virtio functions are given 100 ms.
pub(super) const RESET_TIMEOUT_NS: u64 = 100_000_000;

pub(super) fn is_block(vendor: u16, product: u16) -> bool {
    vendor == VIRTIO_VENDOR && product == VIRTIO_BLOCK_MODERN
}

/// The first common-configuration capability (the spec lets a device list
/// several; drivers use the first one they understand). `cap` holds the
/// capability's first four dwords. Returns the BAR slot and the offset of
/// `device_status` in that BAR.
pub(super) fn status_register(caps: impl IntoIterator<Item = [u32; 4]>) -> Option<(usize, u64)> {
    let cap = caps.into_iter().find(|cap| (cap[0] >> 24) as u8 == COMMON_CFG)?;
    let length = (cap[0] >> 16) as u8;
    let bar = cap[1] as u8;
    let offset = u64::from(cap[2]);
    let structure = u64::from(cap[3]);
    // cap_len covers at least the 16-byte `virtio_pci_cap`, the
    // structure covers `device_status`, and the BAR index is a memory slot.
    if length < 16 || bar > 5 || structure <= DEVICE_STATUS {
        return None;
    }
    Some((bar as usize, offset.checked_add(DEVICE_STATUS)?))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ResetError {
    /// The register could not be accessed or read all-ones.
    Access,
    Timeout,
}

/// Write 0 to `device_status` and wait until it reads back 0. `status`
/// writes `Some(value)` or reads with `None`, returning `None` on failure.
pub(super) fn reset(
    mut status: impl FnMut(Option<u8>) -> Option<u8>,
    mut now: impl FnMut() -> u64,
    mut wait: impl FnMut(),
    timeout_ns: u64,
) -> Result<(), ResetError> {
    status(Some(0)).ok_or(ResetError::Access)?;
    let deadline = now().saturating_add(timeout_ns);
    loop {
        match status(None) {
            Some(0) => return Ok(()),
            None | Some(u8::MAX) => return Err(ResetError::Access),
            Some(_) if now() >= deadline => return Err(ResetError::Timeout),
            Some(_) => wait(),
        }
    }
}
