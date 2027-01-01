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
use crate::input::InputQueue;
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::mm::{CacheMode, PAGE_SIZE};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};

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
    /// Physical width and height in centimetres from the panel's EDID,
    /// 0 when unknown (ABI 0.34).
    pub size_cm: (u8, u8),
}

pub const INFO_SIZE: usize = 24;

impl DisplayInfo {
    /// width u32, height u32, pitch u32, bpp u8, red shift/size,
    /// green shift/size, blue shift/size (u8 each), width and height in
    /// centimetres (u8 each, 0 = unknown), 3 bytes 0.
    pub fn encode(&self) -> [u8; INFO_SIZE] {
        let mut b = [0u8; INFO_SIZE];
        b[0..4].copy_from_slice(&self.width.to_le_bytes());
        b[4..8].copy_from_slice(&self.height.to_le_bytes());
        b[8..12].copy_from_slice(&self.pitch.to_le_bytes());
        b[12] = self.bpp;
        b[13..19].copy_from_slice(&[self.red.0, self.red.1, self.green.0, self.green.1, self.blue.0, self.blue.1]);
        b[19] = self.size_cm.0;
        b[20] = self.size_cm.1;
        b
    }
}

struct State {
    table: Table,
    root: u32,
    obj: TryArc<MemObject>,
    info: DisplayInfo,
    /// Keyboard and mouse events for the screen's owner (`crate::input`),
    /// and the kernel's root capability for it.
    input: TryArc<InputQueue>,
    input_root: u32,
}

/// Set once by `init`, never freed.
static STATE: AtomicPtr<State> = AtomicPtr::new(core::ptr::null_mut());
/// Who owns the screen: 0 = nobody (the console), `CLAIMED` = reserved for
/// a program being started, else its pid.
static HOLDER: AtomicU64 = AtomicU64::new(0);
const CLAIMED: u64 = u64::MAX;
/// The boot picture (`crate::boot_picture`) has the screen: the keys still go to the console.
static KEYS_STAY: AtomicBool = AtomicBool::new(false);
/// The process whose picture stays on the screen when it ends. 0 = none.
static KEEP_PICTURE: AtomicU64 = AtomicU64::new(0);
/// The process eligible for the session's single restart attempt.
static RESTART: crate::sync::Mutex<Option<u64>> = crate::sync::Mutex::new(None);
/// Timestamp of the exit that left the current restart reservation.
static RESTART_AT: AtomicU64 = AtomicU64::new(0);

/// The rights a program gets on the screen.
pub const GRANT_RIGHTS: u32 = rights::READ | rights::WRITE | rights::MAP;
/// The rights it gets on the input queue.
pub const INPUT_RIGHTS: u32 = rights::RECEIVE;

/// Where the firmware's picture is in memory, 0 for none. Kept, since the bootloader's answer is gone after the start.
static FIRMWARE_PICTURE: AtomicU64 = AtomicU64::new(0);

/// The physical address of the picture that the firmware set up, also when Toren cannot use it.
pub fn firmware_picture() -> Option<u64> {
    Some(FIRMWARE_PICTURE.load(Ordering::Relaxed)).filter(|at| *at != 0)
}

/// Turn the console's screen into a memory object (after `mm::init`).
/// Without a screen, or one not starting on a page, there is no display, and the log says why.
pub fn init() {
    let answer = crate::limine::FRAMEBUFFER.response();
    let screens = answer.map_or(0, |r| r.count());
    if let Some(picture) = answer.and_then(|r| r.first()) {
        FIRMWARE_PICTURE.store((picture.address as u64).saturating_sub(crate::mm::hhdm_offset()), Ordering::Relaxed);
    }
    if screens == 0 {
        crate::println!("Display: the bootloader reports no screen");
        return;
    }
    crate::skipped::note("screens", screens, 1, "only the first is used");
    if let Err(why) = start() {
        crate::skipped::note("display for programs", 1, 0, why);
    }
}

fn start() -> Result<(), &'static str> {
    const MEMORY: &str = "out of memory";
    let s = crate::console::screen().ok_or("size or colour format not supported")?;
    let phys = (s.addr as u64).wrapping_sub(crate::mm::hhdm_offset());
    let bytes = (s.pitch as u64).saturating_mul(s.height as u64);
    let pages = bytes.div_ceil(PAGE_SIZE);
    let Some(obj) = MemObject::device(phys, pages, CacheMode::WriteCombining) else { return Err("screen memory not usable") };
    let table = Table::with_owner(0).map_err(|_| MEMORY)?;
    let Ok(root) = table.insert_root(Object::Memory(obj.clone()), rights::READ | rights::WRITE | rights::MAP | rights::REVOKE, flags::TRANSFERABLE) else { return Err(MEMORY) };
    let input = InputQueue::create().ok_or(MEMORY)?;
    let Ok(input_root) = table.insert_root(Object::Input(input.clone()), rights::RECEIVE | rights::REVOKE, flags::TRANSFERABLE) else { return Err(MEMORY) };
    let info = DisplayInfo {
        width: s.width as u32,
        height: s.height as u32,
        pitch: s.pitch as u32,
        bpp: s.bpp as u8,
        red: (s.shifts.0, s.sizes.0),
        green: (s.shifts.1, s.sizes.1),
        blue: (s.shifts.2, s.sizes.2),
        size_cm: s.size_cm,
    };
    let state = alloc::boxed::Box::new(State { table, root, obj, info, input, input_root });
    STATE.store(alloc::boxed::Box::leak(state), Ordering::Release);
    Ok(())
}

fn state() -> Option<&'static State> {
    // SAFETY: set once in `init` from a leaked box, never freed.
    unsafe { STATE.load(Ordering::Acquire).as_ref() }
}

pub fn info() -> Option<DisplayInfo> {
    state().map(|s| s.info)
}

/// Pages for one 4-byte-per-pixel frame of the screen, as the compositor
/// stages it (0 without a screen).
pub fn frame_pages() -> u64 {
    info().map_or(0, |i| {
        (u64::from(i.width) * u64::from(i.height) * 4).div_ceil(PAGE_SIZE)
    })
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

/// What `claim` hands the starter: the kernel table and the roots to
/// derive the program's capabilities from (`programs::Grant::under`).
pub struct Claimed {
    pub table: &'static Table,
    pub screen: u32,
    pub input: u32,
}

/// Reserve the screen and the keyboard and mouse for a program about to
/// start, and pause the console. The starter must `bind` the new process
/// (from its init) or `abandon` the claim if the start fails.
pub fn claim() -> Result<Claimed, ClaimError> {
    claim_for(false)
}

pub fn claim_session() -> Result<Claimed, ClaimError> {
    claim_for(true)
}

/// For the boot picture: the screen alone.
pub fn claim_picture() -> Result<Claimed, ClaimError> {
    let claimed = claim()?;
    KEYS_STAY.store(true, Ordering::Release);
    Ok(claimed)
}

/// When process `pid` ends, leave what it drew until the next program has the screen.
pub fn keep_picture(pid: u64) {
    KEEP_PICTURE.store(pid, Ordering::Release);
}

fn claim_for(restart: bool) -> Result<Claimed, ClaimError> {
    let s = state().ok_or(ClaimError::NoDisplay)?;
    HOLDER.compare_exchange(0, CLAIMED, Ordering::AcqRel, Ordering::Acquire).map_err(|_| ClaimError::Busy)?;
    *RESTART.lock() = restart.then_some(CLAIMED);
    s.input.reset(false);
    crate::console::pause();
    Ok(Claimed { table: &s.table, screen: s.root, input: s.input_root })
}

/// The input queue, while a program owns (or is about to own) the screen:
/// keyboard and mouse go there instead of to the console.
pub fn input_owner() -> Option<&'static InputQueue> {
    let s = state()?;
    (HOLDER.load(Ordering::Acquire) != 0 && !KEYS_STAY.load(Ordering::Acquire)).then_some(&*s.input)
}

/// The claimed screen belongs to process `pid` now (before it runs).
pub fn bind(pid: u64) {
    let mut restart = RESTART.lock();
    if HOLDER.load(Ordering::Acquire) == CLAIMED {
        if let Some(s) = state() {
            crate::input::activate_display(&s.input);
        }
        if *restart == Some(CLAIMED) {
            *restart = Some(pid);
        }
        HOLDER.store(pid, Ordering::Release);
    }
}

/// The start after `claim` failed: give the screen back to the console.
pub fn abandon() {
    if HOLDER.load(Ordering::Acquire) != 0 {
        *RESTART.lock() = None;
        release();
    }
}

/// A process ended (`Process::leave`, after its capabilities were closed).
/// If it owned the screen, the console gets it back.
pub fn process_gone(pid: u64, input_failure: bool) {
    if pid == 0 || pid == CLAIMED || HOLDER.load(Ordering::Acquire) != pid {
        return;
    }
    let exited_at = input_failure.then(crate::arch::monotonic_ns);
    // Called by the last thread only. Keep the PID published while revoking
    // mappings so nobody can take the claim and no lock spans a shootdown.
    reset_grants();
    {
        let mut restart = RESTART.lock();
        if let Some(exited_at) = exited_at
            && *restart == Some(pid)
        {
            RESTART_AT.store(exited_at, Ordering::Relaxed);
            HOLDER.store(CLAIMED, Ordering::Release);
            return;
        }
        *restart = None;
    }
    if KEEP_PICTURE.swap(0, Ordering::AcqRel) == pid {
        KEYS_STAY.store(false, Ordering::Release);
        HOLDER.store(0, Ordering::Release);
        return;
    }
    resume_console();
}

/// Consume the reservation left by this exact exiting compositor.
pub fn take_restart(pid: u64) -> Option<Claimed> {
    take_restart_at(pid).map(|(claim, _)| claim)
}

pub(crate) fn take_restart_at(pid: u64) -> Option<(Claimed, u64)> {
    let mut restart = RESTART.lock();
    if *restart != Some(pid) || HOLDER.load(Ordering::Acquire) != CLAIMED {
        return None;
    }
    *restart = None;
    let s = state()?;
    Some((Claimed { table: &s.table, screen: s.root, input: s.input_root }, RESTART_AT.load(Ordering::Relaxed)))
}

/// Arm the process that will be bound to the supervisor's retained claim.
pub(crate) fn rearm_restart(_claim: &Claimed) {
    *RESTART.lock() = Some(CLAIMED);
}

/// The launcher could not install a supervisor. Give up any retained claim.
pub fn cancel_restart(pid: u64) {
    let abandoned = {
        let mut restart = RESTART.lock();
        if *restart != Some(pid) {
            return;
        }
        *restart = None;
        HOLDER.load(Ordering::Acquire) == CLAIMED
    };
    if abandoned {
        resume_console();
    }
}

fn reset_grants() {
    if let Some(s) = state() {
        s.input.reset(false);
        let _ = s.table.revoke(s.root);
        let _ = s.table.revoke(s.input_root);
    }
}

fn resume_console() {
    crate::console::resume();
    KEYS_STAY.store(false, Ordering::Release);
    HOLDER.store(0, Ordering::Release);
}

fn release() {
    reset_grants();
    resume_console();
}

/// Who owns the screen: 0 = the console.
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
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]) == i.width && b[12] == i.bpp && b[19..21] == [i.size_cm.0, i.size_cm.1] && b[21..] == [0; 3]
    });
    {
        let Ok(t) = Table::new() else { return false };
        let Ok(space) = AddressSpace::new() else { return false };
        let Ok(Claimed { table: kt, screen: root, input: iroot }) = claim() else { return false };
        check("input_owner", input_owner().is_some());
        let Ok(ih) = kt.derive_into(iroot, INPUT_RIGHTS, 0, &t) else { return false };
        check("paused", crate::console::paused());
        check("busy", claim().err() == Some(ClaimError::Busy));
        let Ok(h) = kt.derive_into(root, GRANT_RIGHTS, 0, &t) else { return false };
        check("not_transferable", t.info(h).is_ok_and(|x| x.flags & flags::TRANSFERABLE == 0 && x.rights == GRANT_RIGHTS));
        bind(4242);
        // Routing (the test thread is the only reader in test mode: no
        // shell runs): device bytes go to the owner's queue, not the console.
        #[cfg(target_arch = "x86_64")]
        {
            use crate::arch::RawInput;
            for raw in [RawInput::Key(0x1E), RawInput::Key(0x9E), RawInput::Mouse(0x09), RawInput::Mouse(0), RawInput::Mouse(0)] {
                crate::arch::inject_raw_input(raw);
            }
            check("routed", crate::input::poll_console().is_none() && s.input.pending() == 3);
            s.input.reset(true);
            // A click, a key, and the button's release, all before anybody
            // looked: they come out in that order (DOS-250).
            let press = [RawInput::Mouse(0x09), RawInput::Mouse(0), RawInput::Mouse(0)];
            let release = [RawInput::Mouse(0x08), RawInput::Mouse(0), RawInput::Mouse(0)];
            for raw in press.into_iter().chain([RawInput::Key(0x1E)]).chain(release).chain([RawInput::Key(0x9E)]) {
                crate::arch::inject_raw_input(raw);
            }
            let mut got = [crate::input::Event { kind: 0, code: 0, value: 0, time_ms: 0 }; 5];
            let count = if crate::input::poll_console().is_none() { s.input.read(&mut got) } else { 0 };
            use crate::input::{KIND_BUTTON, KIND_KEY};
            check("arrival_order", count == 4 && got[..4].iter().map(|e| (e.kind, e.value)).eq([(KIND_BUTTON, 1), (KIND_KEY, 1), (KIND_BUTTON, 0), (KIND_KEY, 0)]));
            s.input.reset(true);
            // PS/2 bytes nobody took yet come before a driver's later events (DOS-251).
            crate::arch::inject_raw_input(RawInput::Key(0x1E));
            crate::input::push_pointer(0, 0, 0, 1, 1);
            crate::arch::inject_raw_input(RawInput::Key(0x9E));
            let pushed = crate::input::push_keys(&[0x30]);
            let count = s.input.read(&mut got);
            check("drivers_in_order", pushed && count == 4 && got[..4].iter().map(|e| (e.kind, e.code, e.value)).eq([(KIND_KEY, 0x1E, 1), (KIND_BUTTON, 0, 1), (KIND_KEY, 0x1E, 0), (KIND_KEY, 0x30, 1)]));
            s.input.reset(true);
            // Keys from a driver in user space need no reader (DOS-243).
            check("pushed", crate::input::push_keys(&[0x1E, 0x9E]) && s.input.pending() == 2);
            s.input.reset(true);
        }
        let va = 0x4000_0000;
        let mapped = match t.derive_mapping(h, rights::MAP | rights::READ | rights::WRITE) {
            Ok((node, Object::Memory(m))) => MemObject::map_through(&m, m.whole(), node, &space, va, true, 4242, None, 1 << 20),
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
        process_gone(4243, false);
        check("still_ours", holder() == 4242 && space.translate(va).is_some());
        process_gone(4242, false);
        check("released", holder() == 0 && !crate::console::paused() && space.translate(va).is_none());
        // The console has the keyboard again.
        #[cfg(target_arch = "x86_64")]
        {
            use crate::arch::{Key, RawInput};
            crate::arch::inject_raw_input(RawInput::Key(0x1E));
            crate::arch::inject_raw_input(RawInput::Key(0x9E));
            check("console_key", crate::input::poll_console() == Some(Key::Char('a')) && crate::input::poll_console().is_none() && s.input.pending() == 0);
        }
        check("cap_revoked", t.info(h).is_err() || t.object(h, 0).is_err());
        check("input_revoked", t.object(ih, 0).is_err() && input_owner().is_none());
        let _ = t.close(h);
        let _ = t.close(ih);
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
                    // The program waits for these two key events.
                    if let Some(q) = input_owner() {
                        q.feed_key(0x1E);
                        q.feed_key(0x9E);
                    }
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
            // `session`: the same program as compositor with two clients.
            // The compositor holds two different endpoints to receive on;
            // each client checks its `gui` endpoint itself (it may have
            // exited before the kernel could look).
            use crate::cap::{Kind, rights::*};
            let mut caps_ok = false;
            let mut statuses = alloc::vec::Vec::new();
            let out = crate::syscall::capture_debug_write(|| {
                let Ok((comp, clients)) = crate::programs::start_session(target, &[target, target], false) else { return };
                let listed = |p: &crate::process::Process| p.caps().list().unwrap_or_default().into_iter().filter_map(|l| l.cap).collect::<alloc::vec::Vec<_>>();
                let c = listed(&comp);
                let eps: alloc::vec::Vec<u64> = c.iter().filter(|x| x.kind == Kind::Endpoint && x.rights == RECEIVE).map(|x| x.object).collect();
                caps_ok = clients.len() == 2
                    // (The program creates objects of its own meanwhile.)
                    && c.iter().filter(|x| x.kind == Kind::Memory && x.rights == GRANT_RIGHTS).count() == 1
                    && c.iter().filter(|x| x.kind == Kind::Input && x.rights == RECEIVE).count() == 1
                    && eps.len() == 2
                    && eps[0] != eps[1];
                if let Some(q) = input_owner() {
                    q.feed_key(0x1E);
                    q.feed_key(0x9E);
                }
                statuses.push(comp.wait(15_000));
                for p in &clients {
                    statuses.push(p.wait(15_000));
                }
            });
            check("session_caps", caps_ok);
            let count = |pat: &[u8]| out.windows(pat.len()).filter(|w| *w == pat).count();
            check("session_ok", statuses.len() == 3 && statuses.iter().all(|s| *s == Some(crate::process::ExitStatus::Exited(0))) && count(b"elftest: display OK\n") == 1 && count(b"elftest: gui OK\n") == 2);
            for _ in 0..3000 {
                if holder() == 0 {
                    break;
                }
                crate::sched::sleep_ms(1);
            }
            check("session_released", holder() == 0);
            check("session_limits", crate::programs::start_session(target, &[], false).is_err() && crate::programs::start_session(target, &[target; 9], false).is_err() && holder() == 0);
            check("restart_launch_failed", crate::programs::test_failed_restart(target));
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
