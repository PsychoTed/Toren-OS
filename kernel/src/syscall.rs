//! Systemanrop: arkitekturoberoende fördelning (docs/ABI.md).
//!
//! Anropas av arkitekturens ingång (`arch::user`) med avbrott påslagna.
//! Returnerar (status, värde): status 0 = ok, annars en stabil felkod.
//!
//! Pekare från program läses och skrivs bara genom processens adressrymd
//! (`AddressSpace::copy_from_user`/`copy_to_user`): intervallet kontrolleras
//! och sidorna slås upp under rymdens lås. En felaktig pekare ger
//! `INVALID_ARGUMENT`, aldrig ett fel i kärnan.

/// ABI-versionen (major, minor). Major 0: inget stabilitetslöfte före 1.0.
pub const ABI_MAJOR: u64 = 0;
pub const ABI_MINOR: u64 = 3;

/// Felkoder (docs/ABI.md). Nummer ändras aldrig.
pub const OK: u64 = 0;
pub const INVALID_HANDLE: u64 = 1;
pub const CAP_DENIED: u64 = 2;
pub const CAP_REVOKED: u64 = 3;
pub const NO_MEMORY: u64 = 4;
pub const INVALID_ARGUMENT: u64 = 5;
pub const NOT_SUPPORTED: u64 = 9;
pub const WX_VIOLATION: u64 = 10;

/// Anropsnummer (docs/ABI.md). Ett nummer byter aldrig betydelse.
pub const SYS_ABI_VERSION: u64 = 0;
pub const SYS_EXIT: u64 = 1;
pub const SYS_YIELD: u64 = 2;
pub const SYS_DEBUG_WRITE: u64 = 3;
pub const SYS_MEM_MAP: u64 = 4;
pub const SYS_MEM_UNMAP: u64 = 5;
pub const SYS_THREAD_CREATE: u64 = 6;
pub const SYS_CLOCK_GET: u64 = 7;
pub const SYS_THREAD_EXIT: u64 = 8;
pub const SYS_THREAD_SET_BASE: u64 = 9;
pub const SYS_CAP_DERIVE: u64 = 10;
pub const SYS_CAP_REVOKE: u64 = 11;
pub const SYS_CAP_CLOSE: u64 = 12;
pub const SYS_CAP_INFO: u64 = 13;
pub const SYS_ENDPOINT_CREATE: u64 = 14;

/// Flaggor för `mem_map`.
pub const MAP_WRITE: u64 = 1 << 0;
pub const MAP_EXEC: u64 = 1 << 1;

/// Längsta text i ett `debug_write`.
pub const DEBUG_WRITE_MAX: usize = 4096;

/// Självtestet fångar `debug_write` i stället för att skriva till konsolen
/// (konsolens utdata kan vara JSON, `selftest --json`).
static CAPTURE: crate::sync::Mutex<Option<alloc::vec::Vec<u8>>> = crate::sync::Mutex::new(None);

/// Fånga all `debug_write`-text medan `f` körs och returnera den.
pub fn capture_debug_write(f: impl FnOnce()) -> alloc::vec::Vec<u8> {
    *CAPTURE.lock() = Some(alloc::vec::Vec::new());
    f();
    CAPTURE.lock().take().unwrap_or_default()
}

pub fn dispatch(nr: u64, args: [u64; 6]) -> (u64, u64) {
    // The personality selects the table (ADR-0017 requirement 1). Only the
    // native ABI exists in 0.4; another personality never gets a native call.
    if crate::process::current_personality() != Some(crate::process::Personality::Native) {
        return (NOT_SUPPORTED, 0);
    }
    match nr {
        SYS_ABI_VERSION => (OK, (ABI_MAJOR << 32) | ABI_MINOR),
        SYS_EXIT => crate::process::exit_current(crate::process::ExitStatus::Exited(args[0] as u32)),
        SYS_YIELD => {
            crate::sched::yield_now();
            (OK, 0)
        }
        SYS_DEBUG_WRITE => debug_write(args[0], args[1]),
        SYS_CLOCK_GET => (OK, crate::arch::monotonic_ns()),
        SYS_MEM_MAP => mem_map(args[0], args[1], args[2]),
        SYS_MEM_UNMAP => mem_unmap(args[0], args[1]),
        SYS_THREAD_CREATE => match crate::process::spawn_thread(args[0], args[1], args[2]) {
            Ok(id) => (OK, id),
            Err(crate::process::ThreadError::TooMany) => (NO_MEMORY, 0),
            Err(_) => (INVALID_ARGUMENT, 0),
        },
        SYS_THREAD_EXIT => crate::process::exit_thread(),
        SYS_THREAD_SET_BASE => thread_set_base(args[0], args[1]),
        SYS_CAP_DERIVE..=SYS_ENDPOINT_CREATE => caps(nr, args),
        _ => (NOT_SUPPORTED, 0),
    }
}

/// `debug_write(ptr, len)`: skriv UTF-8-text till konsolen. Tillfälligt
/// (docs/ABI.md): försvinner när konsolen blir en tjänst. Värde: antal byte.
fn debug_write(ptr: u64, len: u64) -> (u64, u64) {
    if len as usize > DEBUG_WRITE_MAX || len > DEBUG_WRITE_MAX as u64 {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    // Fallibel allokering (DOS-033): vid minnesbrist får programmet
    // NO_MEMORY i stället för att kärnan stannar (`vec!` kan inte
    // misslyckas, bara avbryta).
    let mut buf = alloc::vec::Vec::new();
    if buf.try_reserve_exact(len as usize).is_err() {
        return (NO_MEMORY, 0);
    }
    buf.resize(len as usize, 0u8);
    if p.space().copy_from_user(ptr, &mut buf).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let Ok(text) = core::str::from_utf8(&buf) else { return (INVALID_ARGUMENT, 0) };
    {
        let mut c = CAPTURE.lock();
        if let Some(v) = c.as_mut() {
            if v.try_reserve(text.len()).is_err() {
                return (NO_MEMORY, 0);
            }
            v.extend_from_slice(text.as_bytes());
            return (OK, len);
        }
    }
    // Background output must not end up mixed with the shell's prompt.
    crate::shell::before_program_output();
    crate::print!("{}", text);
    crate::shell::after_program_output(text);
    (OK, len)
}

/// `thread_set_base(which, value)`: the calling thread's FS base (`which` =
/// 0) or GS base (1) in user mode (ADR-0017 requirement 6). `value` must be
/// in the user half (0 is fine): the exception stub decides `swapgs` by the
/// sign of the GS base, so a kernel-half base must never reach the register
/// (DOS-029). Applies only to the calling thread; a new thread starts at 0.
fn thread_set_base(which: u64, value: u64) -> (u64, u64) {
    if which > 1 || value >= crate::arch::paging::USER_END {
        return (INVALID_ARGUMENT, 0);
    }
    crate::sched::set_current_tls(which == 1, value);
    (OK, 0)
}

fn cap_error(e: crate::cap::CapError) -> (u64, u64) {
    use crate::cap::CapError;
    let code = match e {
        CapError::InvalidHandle => INVALID_HANDLE,
        CapError::Denied => CAP_DENIED,
        CapError::Revoked => CAP_REVOKED,
        CapError::NoMemory => NO_MEMORY,
        CapError::InvalidArgument => INVALID_ARGUMENT,
    };
    (code, 0)
}

/// A handle argument: handles are 32 bits, a register with any of the
/// upper bits set is no handle.
fn handle_arg(v: u64) -> Result<u32, crate::cap::CapError> {
    u32::try_from(v).map_err(|_| crate::cap::CapError::InvalidHandle)
}

/// A rights or flags argument: unknown bits (also above bit 31) are refused.
fn bits_arg(v: u64) -> Result<u32, crate::cap::CapError> {
    u32::try_from(v).map_err(|_| crate::cap::CapError::InvalidArgument)
}

/// Syscalls 10-14: the capability table (0.5, ADR-0023).
///
/// * `cap_derive(handle, rights, flags)` → new handle with fewer or equal
///   rights.
/// * `cap_revoke(handle)` → number of capabilities freed below it (needs
///   `REVOKE`).
/// * `cap_close(handle)` → 0.
/// * `cap_info(handle)` → `rights | flags << 32 | kind << 40`.
/// * `endpoint_create()` → handle to a new endpoint with send, receive,
///   grant and revoke, transferable.
fn caps(nr: u64, args: [u64; 6]) -> (u64, u64) {
    use crate::cap::{flags, rights, Endpoint, Object};
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    let t = p.caps();
    let r = (|| match nr {
        SYS_CAP_DERIVE => t.derive(handle_arg(args[0])?, bits_arg(args[1])?, bits_arg(args[2])?).map(u64::from),
        SYS_CAP_REVOKE => t.revoke(handle_arg(args[0])?).map(|n| n as u64),
        SYS_CAP_CLOSE => t.close(handle_arg(args[0])?).map(|()| 0),
        SYS_CAP_INFO => t.info(handle_arg(args[0])?).map(|i| u64::from(i.rights) | u64::from(i.flags) << 32 | (i.kind as u64) << 40),
        _ => {
            let e = crate::mm::tryarc::TryArc::new(Endpoint::new()).map_err(|_| crate::cap::CapError::NoMemory)?;
            let all = rights::SEND | rights::RECEIVE | rights::GRANT | rights::REVOKE;
            t.insert_root(Object::Endpoint(e), all, flags::TRANSFERABLE).map(u64::from)
        }
    })();
    match r {
        Ok(v) => (OK, v),
        Err(e) => cap_error(e),
    }
}

/// Sidorna `[addr, addr + len)`, om intervallet är sidjusterat, inte tomt
/// och helt i användarhalvan.
fn user_pages(addr: u64, len: u64, max_pages: u64) -> Option<(u64, u64)> {
    use crate::mm::PAGE_SIZE;
    if addr % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 || len == 0 {
        return None;
    }
    let pages = len / PAGE_SIZE;
    let end = addr.checked_add(len)?;
    (pages <= max_pages && addr >= crate::mm::addrspace::USER_MIN && end <= crate::arch::paging::USER_END)
        .then_some((addr, pages))
}

/// `mem_map(addr, len, flags)`: nollställt minne på en fast, sidjusterad
/// adress. Skrivbart och körbart samtidigt ger `WX_VIOLATION`; bara körbart
/// ger `NOT_SUPPORTED` i 0.4 (JIT med växling W<->X kommer som capability).
/// Allt eller inget: misslyckas en sida tas de redan mappade bort igen.
/// Värde: antal mappade sidor.
fn mem_map(addr: u64, len: u64, flags: u64) -> (u64, u64) {
    use crate::mm::MapFlags;
    if flags & !(MAP_WRITE | MAP_EXEC) != 0 {
        return (INVALID_ARGUMENT, 0);
    }
    if flags & MAP_WRITE != 0 && flags & MAP_EXEC != 0 {
        return (WX_VIOLATION, 0);
    }
    if flags & MAP_EXEC != 0 {
        return (NOT_SUPPORTED, 0);
    }
    let Some((addr, pages)) = user_pages(addr, len, crate::process::MAX_MAP_PAGES) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let fl = if flags & MAP_WRITE != 0 { MapFlags::RW } else { MapFlags::READ };
    // Kvot, mappning och återställning under ett grepp om rymdens lås
    // (DOS-031): samtidiga anrop kan inte tillsammans gå över gränsen, och
    // ett misslyckat anrop tar bara bort sina egna sidor.
    use crate::mm::addrspace::MapNewError;
    match p.space().map_new(addr, pages, fl, crate::process::MAX_PAGES_PER_PROCESS) {
        Ok(()) => (OK, pages),
        // Också när en mellanliggande sidtabell inte kan skapas (DOS-034).
        Err(MapNewError::Quota | MapNewError::NoMemory | MapNewError::Map(crate::mm::MapError::OutOfMemory)) => (NO_MEMORY, 0),
        Err(MapNewError::BadRange | MapNewError::Map(_)) => (INVALID_ARGUMENT, 0),
    }
}

/// `mem_unmap(addr, len)`: ta bort mappningarna i intervallet (sidor som
/// inte var mappade hoppas över). Värde: antal borttagna sidor.
fn mem_unmap(addr: u64, len: u64) -> (u64, u64) {
    let Some((addr, pages)) = user_pages(addr, len, crate::process::MAX_PAGES_PER_PROCESS) else { return (INVALID_ARGUMENT, 0) };
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let removed = (0..pages).filter(|i| p.space().unmap(addr + i * crate::mm::PAGE_SIZE)).count();
    (OK, removed as u64)
}
