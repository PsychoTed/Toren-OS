//! The screen as a capability (0.5; ADR-0019: the compositor runs in user
//! space and the kernel only hands it the framebuffer).
//!
//! At boot the screen the console draws on becomes a memory object over
//! device memory (`MemObject::device`, write-combining). The kernel keeps
//! the root capability in a table of its own. `claim` reserves the screen
//! for one program at a time and pauses the console; the program gets a
//! child capability (`READ`, `WRITE`, `MAP`, not transferable) named
//! `display` in its startup block and maps the pixels with
//! `mem_map_object`. When that process ends (`process_gone`) the kernel
//! revokes everything below its root: the program's mappings are cut
//! (writable pages unmapped, as for any revoked memory object) and the
//! console draws again, starting from its grid. A panic draws over the
//! program regardless.

use crate::cap::{Object, Table, flags, rights};
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::{CacheMode, PAGE_SIZE};
use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

/// What `display_info` (syscall 23) writes: 24 bytes, little-endian.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    /// Bytes from one row to the next.
    pub pitch: u32,
    /// Bits per pixel (24 or 32).
    pub bpp: u8,
    /// Red, green, blue: (shift, size) in bits.
    pub red: (u8, u8),
    pub green: (u8, u8),
    pub blue: (u8, u8),
}

pub const INFO_SIZE: usize = 24;

impl DisplayInfo {
    /// width u32, height u32, pitch u32, bpp u8, red shift/size,
    /// green shift/size, blue shift/size (u8 each), 5 bytes 0.
    pub fn encode(&self) -> [u8; INFO_SIZE] {
        let mut b = [0u8; INFO_SIZE];
        b[0..4].copy_from_slice(&self.width.to_le_bytes());
        b[4..8].copy_from_slice(&self.height.to_le_bytes());
        b[8..12].copy_from_slice(&self.pitch.to_le_bytes());
        b[12] = self.bpp;
        b[13..19].copy_from_slice(&[self.red.0, self.red.1, self.green.0, self.green.1, self.blue.0, self.blue.1]);
        b
    }
}

struct State {
    table: Table,
    root: u32,
    obj: TryArc<MemObject>,
    info: DisplayInfo,
}

/// Set once by `init`, never freed.
static STATE: AtomicPtr<State> = AtomicPtr::new(core::ptr::null_mut());
/// Who owns the screen: 0 = nobody (the console), `CLAIMED` = reserved for
/// a program being started, else its pid.
static HOLDER: AtomicU64 = AtomicU64::new(0);
const CLAIMED: u64 = u64::MAX;

/// The rights a program gets on the screen.
pub const GRANT_RIGHTS: u32 = rights::READ | rights::WRITE | rights::MAP;

/// Turn the console's screen into a memory object (after `mm::init`).
/// Without a screen, or one not starting on a page, there is no display.
pub fn init() {
    let Some(s) = crate::console::screen() else { return };
    let phys = (s.addr as u64).wrapping_sub(crate::mm::hhdm_offset());
    let bytes = (s.pitch as u64).saturating_mul(s.height as u64);
    let pages = bytes.div_ceil(PAGE_SIZE);
    let Some(obj) = MemObject::device(phys, pages, CacheMode::WriteCombining) else { return };
    let Ok(table) = Table::with_owner(0) else { return };
    let Ok(root) = table.insert_root(Object::Memory(obj.clone()), rights::READ | rights::WRITE | rights::MAP | rights::REVOKE, flags::TRANSFERABLE) else { return };
    let info = DisplayInfo {
        width: s.width as u32,
        height: s.height as u32,
        pitch: s.pitch as u32,
        bpp: s.bpp as u8,
        red: (s.shifts.0, s.sizes.0),
        green: (s.shifts.1, s.sizes.1),
        blue: (s.shifts.2, s.sizes.2),
    };
    let state = alloc::boxed::Box::new(State { table, root, obj, info });
    STATE.store(alloc::boxed::Box::leak(state), Ordering::Release);
}

fn state() -> Option<&'static State> {
    // SAFETY: set once in `init` from a leaked box, never freed.
    unsafe { STATE.load(Ordering::Acquire).as_ref() }
}

pub fn info() -> Option<DisplayInfo> {
    state().map(|s| s.info)
}

/// Is `obj` the screen?
pub fn is_display(obj: &TryArc<MemObject>) -> bool {
    state().is_some_and(|s| TryArc::ptr_eq(&s.obj, obj))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClaimError {
    /// No screen (serial console only).
    NoDisplay,
    /// Another program owns it.
    Busy,
}

/// Reserve the screen for a program about to start, and pause the console.
/// Returns the kernel table and root to derive the program's capability
/// from (`programs::Grant::under`). The starter must `bind` the new process
/// (from its init) or `abandon` the claim if the start fails.
pub fn claim() -> Result<(&'static Table, u32), ClaimError> {
    let s = state().ok_or(ClaimError::NoDisplay)?;
    HOLDER.compare_exchange(0, CLAIMED, Ordering::AcqRel, Ordering::Acquire).map_err(|_| ClaimError::Busy)?;
    crate::console::pause();
    Ok((&s.table, s.root))
}

/// The claimed screen belongs to process `pid` now (before it runs).
pub fn bind(pid: u64) {
    let _ = HOLDER.compare_exchange(CLAIMED, pid, Ordering::AcqRel, Ordering::Acquire);
}

/// The start after `claim` failed: give the screen back to the console.
pub fn abandon() {
    if HOLDER.load(Ordering::Acquire) != 0 {
        release();
    }
}

/// A process ended (`Process::leave`, after its capabilities were closed).
/// If it owned the screen, the console gets it back.
pub fn process_gone(pid: u64) {
    if pid != 0 && pid != CLAIMED && HOLDER.compare_exchange(pid, CLAIMED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        release();
    }
}

/// Revoke every capability and mapping below the root, then let the console
/// draw again. Only by whoever moved `HOLDER` away from a pid or holds the
/// claim.
fn release() {
    if let Some(s) = state() {
        let _ = s.table.revoke(s.root);
    }
    HOLDER.store(0, Ordering::Release);
    crate::console::resume();
}

/// Who owns the screen (self-tests): 0 = the console.
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn holder() -> u64 {
    HOLDER.load(Ordering::Acquire)
}

/// Self-test: the screen object covers the console's framebuffer, a
/// mapping through a claimed capability is write-combining and writes the
/// real pixels, only one claim at a time, and giving the screen back cuts
/// the mapping and wakes the console. Passes trivially without a screen.
#[cfg(feature = "selftest")]
pub fn test_display() -> bool {
    use crate::mm::addrspace::AddressSpace;
    use crate::mm::memobj::MapThroughError;
    let Some(s) = state() else {
        crate::test::line(format_args!("display none"));
        return true;
    };
    let kept = crate::selftest::kept_frames();
    let nodes = crate::cap::live_nodes();
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("display {}", name));
            ok = false;
        }
    };
    let i = s.info;
    check("info", i.width > 0 && i.height > 0 && i.pitch >= i.width * u32::from(i.bpp) / 8 && matches!(i.bpp, 24 | 32));
    check("covers", s.obj.pages() * PAGE_SIZE >= u64::from(i.pitch) * u64::from(i.height));
    check("encode", {
        let b = i.encode();
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == i.width && b[12] == i.bpp && b[19..] == [0; 5]
    });
    {
        let Ok(t) = Table::new() else { return false };
        let Ok(space) = AddressSpace::new() else { return false };
        let Ok((kt, root)) = claim() else { return false };
        check("paused", crate::console::paused());
        check("busy", claim().err() == Some(ClaimError::Busy));
        let Ok(h) = kt.derive_into(root, GRANT_RIGHTS, 0, &t) else { return false };
        check("not_transferable", t.info(h).is_ok_and(|x| x.flags & flags::TRANSFERABLE == 0 && x.rights == GRANT_RIGHTS));
        bind(4242);
        let va = 0x4000_0000;
        let mapped = match t.derive_mapping(h, rights::MAP | rights::READ | rights::WRITE) {
            Ok((node, Object::Memory(m))) => MemObject::map_through(&m, node, &space, va, true, 4242, None, 1 << 20),
            _ => Err(MapThroughError::Revoked),
        };
        check("map", mapped == Ok(s.obj.pages()));
        check("wc", space.translate(va).is_some_and(|(p, f)| p == s.obj.frame(0) && f.cache == CacheMode::WriteCombining && f.write && !f.exec));
        // A pixel written through the mapping is on the screen.
        let px = 0x00c0_ffeeu32.to_le_bytes();
        check("write", space.copy_to_user(va, &px).is_ok());
        // SAFETY: the console's framebuffer, at least 4 bytes.
        let seen = unsafe { core::ptr::read_volatile(s.info_addr() as *const u32) };
        check("pixel", seen.to_le_bytes()[..3] == px[..3]);
        // Another pid ending does nothing; ours gives the screen back.
        process_gone(4243);
        check("still_ours", holder() == 4242 && space.translate(va).is_some());
        process_gone(4242);
        check("released", holder() == 0 && !crate::console::paused() && space.translate(va).is_none());
        check("cap_revoked", t.info(h).is_err() || t.object(h, 0).is_err());
        let _ = t.close(h);
        // Claim and abandon (a start that failed).
        check("abandon", claim().is_ok() && { abandon(); holder() == 0 && !crate::console::paused() });
    }
    // End to end: `elftest` started with the screen reads its format, draws
    // and exits; then the screen is the console's again.
    let threads = crate::sched::list().len();
    match crate::programs::find_any("elftest") {
        Some(target) => {
            let mut status = None;
            let mut started = false;
            let out = crate::syscall::capture_debug_write(|| {
                if let Ok(p) = crate::programs::start_display(target, "") {
                    started = true;
                    status = p.wait(15_000);
                }
            });
            check("elftest_started", started);
            check("elftest_ok", status == Some(crate::process::ExitStatus::Exited(0)) && out == b"elftest: display OK\n");
            // The status is set before the last thread closes the
            // capabilities and gives the screen back: wait for that.
            for _ in 0..3000 {
                if holder() == 0 {
                    break;
                }
                crate::sched::sleep_ms(1);
            }
            check("elftest_released", holder() == 0 && !crate::console::paused());
        }
        None => check("elftest_module", false),
    }
    check("reaped", crate::sched::wait_threads(threads, 3000));
    check("nodes", crate::cap::live_nodes() == nodes);
    check("frames", crate::selftest::kept_frames() == kept);
    ok
}

#[cfg(feature = "selftest")]
impl State {
    /// The kernel address of the first pixel (the console's).
    fn info_addr(&self) -> *mut u8 {
        crate::mm::phys_to_virt(self.obj.frame(0))
    }
}
