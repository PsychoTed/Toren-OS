// SPDX-License-Identifier: MIT OR Apache-2.0

//! `launch` (syscall 43, ABI 0.29): the starts that stay in the kernel
//! (ADR-0030 section 6), asked for by user space through a `launcher`
//! capability (kind 12).
//!
//! Only the kernel creates the capability, and it cannot be passed on; the
//! shell in user mode gets one (`crate::user_shell`), and the log worker one that allows only
//! [`OP_SAVE_LOG`]. The operations:
//!
//! - [`OP_PROGRAMS`]: the names of the boot modules that are programs;
//! - [`OP_IMAGE`]: a private copy of one such module as a memory object,
//!   for `process_spawn` (`run` and `pair` are user space on top of it);
//! - [`OP_DRIVER`], [`OP_REVOKE`]: give a PCI function to a driver module,
//!   or take it back;
//! - [`OP_DISPLAY`], [`OP_SESSION`]: start a program with the screen, or a
//!   compositor with its clients;
//! - [`OP_KEYMAP`]: read or set the console keyboard layout;
//! - [`OP_KEYTEST`]: log the keys the console gets for a while (`keytest`);
//! - [`OP_INSTALL`]: run the installer with this boot's confirmation code
//!   and the text the user typed (ABI 0.30). The code itself never reaches
//!   the caller: the installer prints it, and only a person reading the
//!   screen can type it back (docs/INSTALLER.md). Since ABI 0.31 the
//!   caller lends its `console` for the installer's questions (recovery
//!   key, password); the keys go to the installer until it ends.
//! - [`OP_SAVE_LOG`]: write a text of the caller's to a USB stick (ABI 0.59, `crate::usb_log`).
//! - [`OP_UPDATE`]: install the update file on a USB stick into the system slot that is not running
//!   (ABI 0.68, ADR-0058), or the one in the caller's memory, of which the kernel makes a copy (ABI `update-from-memory`). The caller only lends its console; `updater` checks and asks.
//!
//! The kernel parses no command line here. The request is a fixed `u64`
//! argument followed by zero or more UTF-8 strings separated by one zero
//! byte (docs/ABI.md, "Launcher"), copied in once and checked before use.
//! Processes started here are not the caller's children: they do not count
//! against its spawner budget and it gets their ids, not `process` handles,
//! exactly the authority the old kernel shell's commands had.

#![deny(clippy::arithmetic_side_effects)] // DOS-229

use crate::cap::{Object, Table, rights};
use crate::mm::tryarc::TryArc;
use crate::programs::{BootModuleGrant, StartError, Target};
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, NOT_SUPPORTED, OK, WOULD_BLOCK};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

/// The capability's name in a program's startup block.
pub const CAP: &str = "launcher";
/// Largest request (`in_len`).
pub const REQUEST_MAX: usize = 4096;

pub const OP_PROGRAMS: u64 = 1;
pub const OP_IMAGE: u64 = 2;
pub const OP_DRIVER: u64 = 3;
pub const OP_REVOKE: u64 = 4;
pub const OP_DISPLAY: u64 = 5;
pub const OP_SESSION: u64 = 6;
pub const OP_KEYMAP: u64 = 7;
pub const OP_INSTALL: u64 = 8;
pub const OP_KEYTEST: u64 = 9;
pub const OP_SAVE_LOG: u64 = 10;
pub const OP_UPDATE: u64 = 11;

/// `OP_SESSION` argument bit: a managed desktop session (`--desktop`).
pub const SESSION_MANAGED: u64 = 1;

/// The object behind a `launcher` capability: no state, only the right.
pub struct LauncherCap {
    /// For `cap list`.
    pub id: u64,
    /// The one operation it allows; `None` = all of them.
    only: Option<u64>,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl LauncherCap {
    pub fn create() -> Option<TryArc<LauncherCap>> {
        Self::new(None)
    }

    /// A capability for operation `op` and no other.
    pub fn only(op: u64) -> Option<TryArc<LauncherCap>> {
        Self::new(Some(op))
    }

    fn new(only: Option<u64>) -> Option<TryArc<LauncherCap>> {
        TryArc::new(LauncherCap { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), only }).ok()
    }
}

/// Whether handle `h` in `t` is a `launcher` capability with SEND that allows
/// operation `op`: the syscall's error code otherwise.
pub fn authorized(t: &Table, h: u32, op: u64) -> Result<(), u64> {
    match t.object(h, rights::SEND) {
        Ok(Object::Launcher(cap)) if cap.only.is_none_or(|only| only == op) => Ok(()),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// A checked request: the argument and the strings after it.
struct Request<'a> {
    arg: u64,
    strings: Vec<&'a str>,
}

/// Split `raw` (already copied in): 8 bytes of argument, then strings
/// separated by single zero bytes. Every string must be UTF-8; empty ones
/// are allowed only where an operation says so.
fn parse(raw: &[u8]) -> Result<Request<'_>, u64> {
    let (arg, rest) = raw.split_first_chunk::<8>().ok_or(INVALID_ARGUMENT)?;
    let mut strings = Vec::new();
    if !rest.is_empty() {
        let count = rest.iter().filter(|&&b| b == 0).count().checked_add(1).ok_or(INVALID_ARGUMENT)?;
        strings.try_reserve_exact(count).map_err(|_| NO_MEMORY)?;
        for s in rest.split(|&b| b == 0) {
            strings.push(core::str::from_utf8(s).map_err(|_| INVALID_ARGUMENT)?);
        }
    }
    Ok(Request { arg: u64::from_le_bytes(*arg), strings })
}

/// A module that is a program (an ELF file), found by its exact name.
fn program(name: &str) -> Result<&'static crate::limine::Module, u64> {
    let mut found = crate::limine::modules().iter().filter(|m| m.name == name);
    match (found.next(), found.next()) {
        (Some(m), None) if is_program(m) => Ok(m),
        _ => Err(INVALID_ARGUMENT),
    }
}

fn is_program(m: &crate::limine::Module) -> bool {
    m.bytes().starts_with(b"\x7fELF")
}

/// The syscall error for a failed start.
fn start_error(e: &StartError) -> u64 {
    match e {
        StartError::NoMemory | StartError::Spawn(crate::process::SpawnError::NoMemory) => NO_MEMORY,
        StartError::Display(crate::display::ClaimError::Busy) => WOULD_BLOCK,
        StartError::Display(crate::display::ClaimError::NoDisplay) => NOT_SUPPORTED,
        StartError::Pci(crate::arch::pci::ClaimError::Busy) => WOULD_BLOCK,
        StartError::Pci(crate::arch::pci::ClaimError::NoMemory) => NO_MEMORY,
        StartError::Pci(crate::arch::pci::ClaimError::NotFound) => INVALID_ARGUMENT,
        StartError::Pci(_) => CAP_DENIED,
        StartError::Elf(_) | StartError::Spawn(_) | StartError::TooLong => INVALID_ARGUMENT,
    }
}

/// The syscall error for an installer that could not run to its end.
fn install_error(e: &crate::fs::Error) -> u64 {
    use crate::fs::Error;
    match e {
        Error::NotInstalled => NOT_SUPPORTED,
        Error::Start(e) => start_error(e),
        Error::NoMemory => NO_MEMORY,
        Error::Stopped(_) | Error::Busy | Error::TimedOut | Error::ShuttingDown => WOULD_BLOCK,
    }
}

/// `arg` as a PCI address: segment in bits 24-39, bus 16-23, device 8-15,
/// function 0-7. Device above 31 or function above 7 is invalid.
fn pci_address(arg: u64) -> Result<(u16, u8, u8, u8), u64> {
    if arg >> 40 != 0 {
        return Err(INVALID_ARGUMENT);
    }
    let (segment, bus, device, function) = ((arg >> 24) as u16, (arg >> 16) as u8, (arg >> 8) as u8, arg as u8);
    if device > 31 || function > 7 {
        return Err(INVALID_ARGUMENT);
    }
    Ok((segment, bus, device, function))
}

/// The answer: bytes for the caller's out buffer and the value.
struct Answer {
    out: Vec<u8>,
    value: u64,
}

fn pids(ps: &[&crate::process::Process]) -> Result<Answer, u64> {
    let mut out = Vec::new();
    out.try_reserve_exact(ps.len().checked_mul(8).ok_or(NO_MEMORY)?).map_err(|_| NO_MEMORY)?;
    for p in ps {
        out.extend_from_slice(&p.id.to_le_bytes());
    }
    Ok(Answer { out, value: ps.len() as u64 })
}

/// One operation, after the capability check (the self-test calls this
/// directly). `caller` gets the memory object of `OP_IMAGE`.
fn operate(caller: &crate::process::Process, op: u64, raw: &[u8], out_len: usize) -> Result<Answer, u64> {
    let req = parse(raw)?;
    let s = &req.strings;
    match op {
        OP_PROGRAMS => {
            if req.arg != 0 || !s.is_empty() {
                return Err(INVALID_ARGUMENT);
            }
            let mut out = Vec::new();
            let mut needed = 0usize;
            for m in crate::limine::modules().iter().filter(|m| is_program(m)) {
                let name = m.name.as_bytes();
                let sep = usize::from(needed > 0);
                let entry = name.len().checked_add(sep).ok_or(NO_MEMORY)?;
                needed = needed.checked_add(entry).ok_or(NO_MEMORY)?;
                if needed <= out_len {
                    out.try_reserve(entry).map_err(|_| NO_MEMORY)?;
                    if sep == 1 {
                        out.push(0);
                    }
                    out.extend_from_slice(name);
                }
            }
            // Whole names only: a cut list ends at the last name that fit.
            Ok(Answer { out, value: needed as u64 })
        }
        OP_IMAGE => {
            let [name] = s[..] else { return Err(INVALID_ARGUMENT) };
            if req.arg != 0 || out_len < 8 {
                return Err(INVALID_ARGUMENT);
            }
            let module = program(name)?;
            let image = BootModuleGrant::find(module.name.as_str(), "image", usize::MAX).ok_or(INVALID_ARGUMENT)?;
            let handle = image.install(caller).map_err(|_| NO_MEMORY)?;
            let mut out = Vec::new();
            out.try_reserve_exact(8).map_err(|_| NO_MEMORY)?;
            out.extend_from_slice(&(image.len() as u64).to_le_bytes());
            Ok(Answer { out, value: u64::from(handle) })
        }
        OP_DRIVER => {
            let [name] = s[..] else { return Err(INVALID_ARGUMENT) };
            let bdf = pci_address(req.arg)?;
            let module = program(name)?;
            let p = crate::programs::start_pci_driver(Target::Module(module), bdf).map_err(|e| start_error(&e))?;
            pids(&[&p])
        }
        OP_REVOKE => {
            if !s.is_empty() {
                return Err(INVALID_ARGUMENT);
            }
            let bdf = pci_address(req.arg)?;
            Ok(Answer { out: Vec::new(), value: u64::from(crate::arch::pci::revoke_assignment(bdf)) })
        }
        OP_DISPLAY => {
            let ([name] | [name, _]) = s[..] else { return Err(INVALID_ARGUMENT) };
            if req.arg != 0 {
                return Err(INVALID_ARGUMENT);
            }
            let args = s.get(1).copied().unwrap_or("");
            let module = program(name)?;
            let p = crate::programs::start_display(Target::Module(module), args).map_err(|e| start_error(&e))?;
            pids(&[&p])
        }
        OP_SESSION => {
            let [compositor, names @ ..] = &s[..] else { return Err(INVALID_ARGUMENT) };
            if req.arg & !SESSION_MANAGED != 0 || names.len() > crate::programs::SESSION_MAX_CLIENTS {
                return Err(INVALID_ARGUMENT);
            }
            let compositor = Target::Module(program(compositor)?);
            let mut clients = Vec::new();
            clients.try_reserve_exact(names.len()).map_err(|_| NO_MEMORY)?;
            for name in names {
                clients.push(Target::Module(program(name)?));
            }
            let managed = req.arg & SESSION_MANAGED != 0;
            let (p, cs) = crate::programs::start_session(compositor, &clients, managed).map_err(|e| start_error(&e))?;
            let mut all: Vec<&crate::process::Process> = Vec::new();
            all.try_reserve_exact(cs.len().checked_add(1).ok_or(NO_MEMORY)?).map_err(|_| NO_MEMORY)?;
            all.push(&p);
            all.extend(cs.iter().map(|c| &**c));
            pids(&all)
        }
        OP_KEYMAP => {
            if req.arg != 0 || s.len() > 1 {
                return Err(INVALID_ARGUMENT);
            }
            if let Some(code) = s.first() {
                let k = crate::arch::Keymap::from_code(code).ok_or(INVALID_ARGUMENT)?;
                crate::arch::set_keymap(k);
                setting_changed("keymap", k.code());
            }
            let code = crate::arch::keymap().code().as_bytes();
            let mut out = Vec::new();
            out.try_reserve_exact(code.len()).map_err(|_| NO_MEMORY)?;
            out.extend_from_slice(code);
            Ok(Answer { value: code.len() as u64, out })
        }
        OP_KEYTEST => {
            // Seconds to log keys (1-120), or 0 to stop (ABI 0.35, DOS-206).
            if req.arg > 120 || !s.is_empty() {
                return Err(INVALID_ARGUMENT);
            }
            crate::input::set_keytest(req.arg);
            Ok(Answer { out: Vec::new(), value: 0 })
        }
        OP_INSTALL => {
            // The typed text, and since ABI 0.32 optionally the caller's
            // language (`lang=<code>`) for the installed `toren/boot.conf`.
            let typed = match s[..] {
                [] => "",
                [typed] => typed,
                [typed, lang] => {
                    let code = lang.strip_prefix("lang=").ok_or(INVALID_ARGUMENT)?;
                    if !(1..=8).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_lowercase()) {
                        return Err(INVALID_ARGUMENT);
                    }
                    crate::user_shell::set_lang(code);
                    typed
                }
                _ => return Err(INVALID_ARGUMENT),
            };
            // The caller's console (ABI 0.31), lent to the installer for its
            // questions while the caller waits here; 0 = none.
            let console = match req.arg {
                0 => None,
                h => Some(lent_console(caller, h)?),
            };
            // Waits for the installer (as the old kernel shell's `install` did).
            let status = crate::fs::install(typed, console).map_err(|e| install_error(&e))?;
            Ok(Answer { out: Vec::new(), value: status.code() })
        }
        OP_SAVE_LOG => {
            // The memory object with the text, and how many bytes of it.
            if !s.is_empty() {
                return Err(INVALID_ARGUMENT);
            }
            let text = match caller.caps().object(req.arg as u32, rights::READ) {
                Ok(Object::Memory(text)) if !text.is_device() => text,
                Ok(_) => return Err(CAP_DENIED),
                Err(e) => return Err(crate::ipc::cap_code(e)),
            };
            match crate::usb_log::save(&text, req.arg >> 32) {
                Ok(name) => Ok(Answer { value: name.len() as u64, out: name.into_bytes() }),
                Err(why) => trouble(why, 1),
            }
        }
        OP_UPDATE => {
            if !s.is_empty() {
                return Err(INVALID_ARGUMENT);
            }
            let console = lent_console(caller, req.arg & u64::from(u32::MAX))?;
            // The downloaded update file, or 0 for the one on a USB stick.
            let file = match (req.arg >> 32) as u32 {
                0 => None,
                h => match caller.caps().object(h, rights::READ) {
                    Ok(Object::Memory(file)) if !file.is_device() => Some(file),
                    Ok(_) => return Err(CAP_DENIED),
                    Err(e) => return Err(crate::ipc::cap_code(e)),
                },
            };
            match crate::fs::update(console, file).map_err(|e| install_error(&e))? {
                Ok(status) => Ok(Answer { out: Vec::new(), value: status.code() }),
                // No exit status has this kind.
                Err(why) => trouble(why, 5),
            }
        }
        _ => Err(INVALID_ARGUMENT),
    }
}

/// Why a USB stick could not be used: the text, its length in the value's low half, `kind` in bits
/// 32-39 and the reason's number in bits 40-47 (ABI 0.62).
fn trouble(why: crate::usb_log::Trouble, kind: u64) -> Result<Answer, u64> {
    let text = why.text().as_bytes();
    let mut out = Vec::new();
    out.try_reserve_exact(text.len()).map_err(|_| NO_MEMORY)?;
    out.extend_from_slice(text);
    Ok(Answer { value: text.len() as u64 | kind << 32 | why.number() << 40, out })
}

/// The caller's console `h`, for a program that asks questions while the caller waits.
fn lent_console(caller: &crate::process::Process, h: u64) -> Result<TryArc<crate::terminal::Terminal>, u64> {
    let h = u32::try_from(h).map_err(|_| INVALID_HANDLE)?;
    match caller.caps().object(h, rights::READ | rights::WRITE) {
        Ok(Object::Console(t)) => Ok(t),
        Ok(_) => Err(CAP_DENIED),
        Err(e) => Err(crate::ipc::cap_code(e)),
    }
}

/// The same event the old kernel shell's `keymap` emitted.
pub fn setting_changed(setting: &str, value: &str) {
    use crate::event::{Event, EventId, Key, Severity};
    Event::new(EventId::SettingChanged, Severity::Info).with(Key::Setting, setting).with(Key::Value, value).emit();
}

/// `launch(handle, op, in, in_len, out, out_len)`: see the module comment
/// and docs/ABI.md. The out buffer gets at most `out_len` bytes; the value
/// depends on the operation.
#[inline(never)] // its own stack frame: see `syscall::dispatch`
pub fn sys_call(args: [u64; 6]) -> (u64, u64) {
    let [handle, op, input, in_len, out_ptr, out_len] = args;
    if in_len < 8 || in_len > REQUEST_MAX as u64 || crate::mm::addrspace::user_range_end(input, in_len).is_none() {
        return (INVALID_ARGUMENT, 0);
    }
    if out_len != 0 && crate::mm::addrspace::user_range_end(out_ptr, out_len).is_none() {
        return (INVALID_ARGUMENT, 0);
    }
    let Some(p) = crate::sched::current_process() else { return (INVALID_ARGUMENT, 0) };
    let Ok(h) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    if let Err(code) = authorized(p.caps(), h, op) {
        return (code, 0);
    }
    let mut raw = Vec::new();
    if raw.try_reserve_exact(in_len as usize).is_err() {
        return (NO_MEMORY, 0);
    }
    raw.resize(in_len as usize, 0u8);
    if p.space().copy_from_user(input, &mut raw).is_err() {
        return (INVALID_ARGUMENT, 0);
    }
    let out_len = usize::try_from(out_len).unwrap_or(usize::MAX);
    match operate(&p, op, &raw, out_len) {
        Ok(a) => {
            let n = a.out.len().min(out_len);
            if n > 0 && p.space().copy_to_user(out_ptr, &a.out[..n]).is_err() {
                // An image handle was already made: take it back.
                if op == OP_IMAGE {
                    let _ = p.caps().close(a.value as u32);
                }
                return (INVALID_ARGUMENT, 0);
            }
            (OK, a.value)
        }
        Err(code) => (code, 0),
    }
}

/// The capability check and the request rules, for `test=user_shell`.
#[cfg(feature = "test-cases")]
pub fn test_cap_and_requests() -> bool {
    let Ok(t) = Table::with_owner(1) else { return false };
    let (Some(cap), Some(power)) = (LauncherCap::create(), crate::power::PowerCap::create()) else { return false };
    let (Ok(good), Ok(weak), Ok(wrong)) = (
        t.insert_root(Object::Launcher(cap.clone()), rights::SEND, 0),
        t.insert_root(Object::Launcher(cap), rights::READ, 0),
        t.insert_root(Object::Power(power), rights::SEND, 0),
    ) else {
        return false;
    };
    let caps_ok = (OP_PROGRAMS..=OP_UPDATE).all(|op| authorized(&t, good, op).is_ok())
        && authorized(&t, weak, OP_KEYMAP).is_err()
        && authorized(&t, wrong, OP_KEYMAP) == Err(CAP_DENIED)
        && authorized(&t, good.wrapping_add(1000), OP_KEYMAP).is_err()
        && t.detach(&[good]).is_err();
    t.close_all();
    let mut req = [0u8; 16];
    req[8..11].copy_from_slice(b"a\0b");
    let parse_ok = parse(&req[..7]).is_err()
        && parse(&req[..8]).is_ok_and(|r| r.arg == 0 && r.strings.is_empty())
        && parse(&req[..11]).is_ok_and(|r| r.strings[..] == ["a", "b"])
        && parse(&[0, 0, 0, 0, 0, 0, 0, 0, 0xff]).is_err();
    let pci_ok = pci_address(0x0001_0203_07) == Ok((0x0001, 0x02, 0x03, 0x07))
        && pci_address(0x20_00) .is_err()
        && pci_address(0x08).is_err()
        && pci_address(1 << 40).is_err();
    caps_ok && parse_ok && pci_ok && crate::usb_log::test_copy_update()
}
