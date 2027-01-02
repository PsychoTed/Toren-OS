//! User-mode programs: static ELF executables loaded as boot modules (0.5).
//!
//! `hello` and `ticker` were small assembler programs compiled into the
//! kernel until the shell moved to user space (2026-12); they are boot
//! modules now (user/demos), like every other program.

use crate::cap::Object;
use crate::elf::{self, ElfError};
use crate::limine::Module;
use crate::mm::PAGE_SIZE;
use crate::mm::frame::Account;
use crate::process::{self, Identity, Personality, Process, SpawnError};
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Where the self-test's raw program is placed in its address space.
#[cfg(feature = "selftest")]
const CODE: u64 = 0x40_0000;

/// Bytes from `start` to `end` (symbols in `.rodata`).
#[cfg(feature = "selftest")]
fn bytes(start: &'static u8, end: &'static u8) -> &'static [u8] {
    let (s, e) = (start as *const u8, end as *const u8);
    // SAFETY: both symbols are in the same section, `start` before `end`.
    unsafe { core::slice::from_raw_parts(s, e as usize - s as usize) }
}

// ---- Programs from boot modules (static ELF, docs/ABI.md) ----

/// A program `run` can start: a boot module.
#[derive(Clone, Copy)]
pub enum Target {
    Module(&'static Module),
}

impl Target {
    pub fn name(self) -> &'static str {
        let Target::Module(m) = self;
        m.name.as_str()
    }
}

/// Every boot module by name.
pub fn all() -> impl Iterator<Item = Target> {
    crate::limine::modules().iter().map(Target::Module)
}

/// Find a program (names are compared without case).
pub fn find_any(name: &str) -> Option<Target> {
    all().find(|t| t.name().eq_ignore_ascii_case(name))
}

#[derive(Debug)]
#[allow(dead_code)] // the fields are read through `Debug`
pub enum StartError {
    Elf(ElfError),
    Spawn(SpawnError),
    /// The arguments and capability names do not fit in the startup block.
    TooLong,
    /// The kernel lacks memory for the loader's own bookkeeping.
    NoMemory,
    /// `display`: no screen, or another program owns it.
    Display(crate::display::ClaimError),
    Pci(crate::arch::pci::ClaimError),
}

/// The programs that must go on working when memory is short, so that the user can end the one that
/// took it (ADR-0039, section 1): the compositor, which has the lock view and the secure attention key,
/// the input drivers with the ACPI service that finds them, and the way to the disk that Toren started
/// from. The names of modules in the boot image: a program that another program starts is never one of them.
const TRUSTED: [&str; 13] = [
    "gui-control-server", "powerbox", "unlock",
    "xhci-driver", "i2c-hid-driver", "acpi-server",
    "virtio-blk-driver", "ahci-driver", "nvme-driver", "sdhci-driver", "part-server", "tfs-server", "swap-service",
];

/// The startup block's magic, "TSB1" little-endian.
pub const STARTUP_MAGIC: u32 = 0x3142_5354;
pub const STARTUP_HEADER: usize = 32;
pub const STARTUP_ENTRY: usize = 32;
pub const STARTUP_NAME: usize = 24;
pub const STARTUP_MAX_CAPS: usize = 24;

/// Build a startup block (docs/ABI.md, "Process startup"): header, one
/// entry per capability (name, handle) and the arguments. Fits in one page
/// or gives `TooLong`; a name longer than 24 bytes is `TooLong` too.
pub fn startup_block(args: &str, caps: &[(&str, u32)]) -> Result<Vec<u8>, StartError> {
    let args_offset = STARTUP_HEADER + caps.len() * STARTUP_ENTRY;
    let size = args_offset + args.len();
    if caps.len() > STARTUP_MAX_CAPS || size > PAGE_SIZE as usize || caps.iter().any(|(n, _)| n.is_empty() || n.len() > STARTUP_NAME) {
        return Err(StartError::TooLong);
    }
    let mut b = Vec::new();
    b.try_reserve_exact(size).map_err(|_| StartError::NoMemory)?;
    b.resize(size, 0);
    b[0..4].copy_from_slice(&STARTUP_MAGIC.to_le_bytes());
    b[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    b[8..16].copy_from_slice(&((crate::syscall::ABI_MAJOR << 32) | crate::syscall::ABI_MINOR).to_le_bytes());
    b[16..20].copy_from_slice(&(caps.len() as u32).to_le_bytes());
    b[20..24].copy_from_slice(&(args.len() as u32).to_le_bytes());
    b[24..28].copy_from_slice(&(args_offset as u32).to_le_bytes());
    for (i, (name, handle)) in caps.iter().enumerate() {
        let e = STARTUP_HEADER + i * STARTUP_ENTRY;
        b[e..e + name.len()].copy_from_slice(name.as_bytes());
        b[e + STARTUP_NAME..e + STARTUP_NAME + 4].copy_from_slice(&handle.to_le_bytes());
    }
    b[args_offset..].copy_from_slice(args.as_bytes());
    Ok(b)
}

/// A capability given to a program at start, under `name` in its startup
/// block.
#[derive(Clone)]
pub struct Grant<'a> {
    pub name: &'a str,
    pub object: Object,
    pub rights: u32,
    /// Derive the program's capability from this kernel-held one instead
    /// of giving it a root, so the kernel can revoke it (`display`).
    pub under: Option<(&'a crate::cap::Table, u32)>,
    /// Capability flags for the program's copy: 0, or `TRANSFERABLE` for a
    /// program that may pass it on (`process_spawn` grants need it).
    pub flags: u32,
}

/// An explicitly selected boot file and its name in the recipient's startup
/// block. Only the kernel-side launcher can select and grant these files.
pub struct BootModuleGrant<'a> {
    name: &'a str,
    bytes: &'static [u8],
    in_place: bool,
}

impl<'a> BootModuleGrant<'a> {
    /// Match the exact boot-module basename, rejecting ambiguous names.
    /// Check the caller's byte limit before allocating anything.
    pub fn find(module_name: &str, name: &'a str, max_bytes: usize) -> Option<Self> {
        let mut matches = crate::limine::modules().iter()
            .filter(|module| module.name == module_name);
        let bytes = matches.next()?.bytes();
        if matches.next().is_some() || bytes.is_empty() || bytes.len() > max_bytes {
            return None;
        }
        Some(Self { name, bytes, in_place: false })
    }

    /// The recipient maps a large file where the boot loader put it, instead of a copy. `None` unless the file fills its
    /// last page: what lies behind it there is nobody's business.
    pub fn in_place(self) -> Option<Self> {
        (self.bytes.len() as u64).is_multiple_of(PAGE_SIZE).then_some(Self { in_place: true, ..self })
    }

    /// Exact file length, excluding the zero padding in the mapped object.
    /// A launcher can pass this along in the existing startup arguments.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn install(&self, process: &Process) -> Result<u32, SpawnError> {
        use crate::cap::rights;
        let pages = self.bytes.len().div_ceil(PAGE_SIZE as usize) as u64;
        if self.in_place {
            // Like the screen's memory: charged to nobody and never freed. The kernel never writes to a boot module.
            let phys = self.bytes.as_ptr() as u64 - crate::mm::hhdm_offset();
            let object = crate::mm::memobj::MemObject::device(phys, pages, crate::mm::CacheMode::WriteBack)
                .ok_or(SpawnError::NoMemory)?;
            return process.caps().insert_root(Object::Memory(object), rights::READ | rights::MAP, 0)
                .map_err(|_| SpawnError::NoMemory);
        }
        // Leave space for the startup page and up to three intermediate
        // page tables. The startup block is installed after its handles.
        let limit = process.page_limit() - 4;
        let object = process.space().create_object(pages, limit)
            .map_err(|_| SpawnError::NoMemory)?;
        self.fill(&object);
        process.caps().insert_root(Object::Memory(object), rights::READ | rights::MAP, 0)
            .map_err(|_| SpawnError::NoMemory)
    }

    /// One copy of the file that every program may read, charged to the system. The caller keeps it and
    /// gives it out with `READ` and `MAP` only.
    fn shared(&self) -> Option<Object> {
        let pages = self.bytes.len().div_ceil(PAGE_SIZE as usize) as u64;
        let charge = Arc::new(core::sync::atomic::AtomicU64::new(0));
        let object = crate::mm::memobj::MemObject::create(Account::Kernel, pages, &charge, 0, pages).ok()?;
        self.fill(&object);
        Some(Object::Memory(object))
    }

    /// Copy the file into `object`, which was just created with room for it and which nobody else has.
    fn fill(&self, object: &crate::mm::memobj::MemObject) {
        for (index, source) in self.bytes.chunks(PAGE_SIZE as usize).enumerate() {
            let physical = object.frame(index as u64);
            // SAFETY: create allocated and zeroed a distinct page for this
            // chunk. No capability or mapping exists yet. Only file bytes
            // are copied, leaving the last page's padding zero.
            unsafe {
                core::ptr::copy_nonoverlapping(source.as_ptr(),
                    crate::mm::phys_to_virt(physical), source.len());
            }
        }
    }
}

/// Start the ELF program in `module` with `args` (UTF-8, shown in its
/// startup block) and the capabilities in `grants`. The file is parsed and
/// the whole image checked before anything is allocated for the process;
/// the startup block is built after the capabilities exist (it holds their
/// handles) and mapped before the first thread runs.
pub fn start_module(module: &'static Module, args: &str, grants: &[Grant]) -> Result<Arc<Process>, StartError> {
    start_module_with_boot_modules(module, args, grants, &[])
}

/// Start a module as a service of its own, under a name that says what it does (in `ps` and Performance), so it does
/// not look like another copy of the program. No boot module may have that name.
pub(crate) fn start_named(
    name: &'static str, module: &'static Module, args: &str, grants: &[Grant],
) -> Result<Arc<Process>, StartError> {
    start_image(Personality::Native, name, module.bytes(), args, grants, &[], None)
}

/// How long a program must have run for its earlier ends to be forgotten: it works, and something rare ended it.
const RUNS_WELL_NS: u64 = 600_000_000_000;
/// The first pause before a program that keeps ending is tried again. The next is twice as long, up to the last.
const PAUSE_MS: u64 = 10_000;
const MAX_PAUSE_MS: u64 = 300_000;

/// How often a program that ends is started again.
#[derive(Clone, Copy)]
pub(crate) enum Tries {
    /// At once, this many times in a row. After that never again.
    UpTo(u32),
    /// This many times in a row at once, and after that with ever longer pauses, as long as Toren runs.
    Always(u32),
}

/// The ends of one program in a row.
struct Ends(u32);

impl Ends {
    /// The program has ended after `ran_ns`. How long to wait before it is started again, in milliseconds; `None`: not at all.
    fn next(&mut self, tries: Tries, ran_ns: u64) -> Option<u64> {
        if ran_ns >= RUNS_WELL_NS {
            self.0 = 0;
        }
        self.0 = self.0.saturating_add(1);
        match tries {
            Tries::UpTo(times) | Tries::Always(times) if self.0 <= times => Some(0),
            Tries::UpTo(_) => None,
            // Five times doubled is above the longest.
            Tries::Always(times) => Some((PAUSE_MS << (self.0 - times - 1).min(5)).min(MAX_PAUSE_MS)),
        }
    }
}

/// Self-test: who keeps ending is tried ever more seldom or given up, and who ran well starts from the beginning.
#[cfg(feature = "selftest")]
pub(crate) fn test_ends() -> bool {
    let pauses = |tries, ran: &[u64]| {
        let mut ends = Ends(0);
        ran.iter().map(|ran| ends.next(tries, *ran)).collect::<Vec<_>>()
    };
    let (soon, well) = (RUNS_WELL_NS - 1, RUNS_WELL_NS);
    let always = [0, 0, 10_000, 20_000, 40_000, 80_000, 160_000, 300_000, 300_000].map(Some);
    pauses(Tries::Always(2), &[soon; 9]) == always
        && pauses(Tries::Always(2), &[0, 0, 0, well, 0, 0]) == [0, 0, 10_000, 0, 0, 10_000].map(Some)
        && pauses(Tries::UpTo(2), &[0, 0, well, soon, 0]) == [Some(0), Some(0), Some(0), Some(0), None]
        && Ends(u32::MAX).next(Tries::Always(2), 0) == Some(MAX_PAUSE_MS)
}

/// Waits until `process` ends, and starts it `again` as `tries` says. Returns when nothing runs any more. `what` it is,
/// and what is lost then, for the log. An end that is `meant` is not counted: the program or the user wants it to be started again.
pub(crate) fn keep_running(
    what: &str, loss: &str, tries: Tries, meant: &dyn Fn(process::ExitStatus) -> bool, mut process: Arc<Process>,
    again: &dyn Fn() -> Result<Arc<Process>, StartError>,
) {
    let mut ends = Ends(0);
    loop {
        let began = crate::arch::monotonic_ns();
        let status = process.wait_for_exit();
        let ran = crate::arch::monotonic_ns().saturating_sub(began);
        let mut pause = if meant(status) { Some(0) } else { ends.next(tries, ran) };
        // Its memory comes back before the next one needs as much.
        drop(process);
        match pause {
            None => return crate::println!("{what} ended ({status:?}); {loss}"),
            Some(0) => crate::println!("{what} ended ({status:?}); starting it again"),
            Some(ms) => crate::println!("{what} ended ({status:?}) again; starting it again in {} s", ms / 1000),
        }
        process = loop {
            if let Some(ms @ 1..) = pause {
                crate::sched::sleep_ms(ms);
            }
            match again() {
                Ok(process) => break process,
                // There may be memory for it later.
                Err(error) => match (tries, ends.next(tries, 0)) {
                    (Tries::Always(_), Some(ms)) => {
                        let ms = ms.max(PAUSE_MS);
                        crate::println!("{what} was not started again: {error:?}; trying again in {} s", ms / 1000);
                        pause = Some(ms);
                    }
                    _ => return crate::println!("{what} was not started again: {error:?}; {loss}"),
                },
            }
        };
    }
}

/// Start any native module with the boot files selected by its launcher.
pub fn start_module_with_boot_modules(
    module: &'static Module, args: &str, grants: &[Grant], files: &[BootModuleGrant],
) -> Result<Arc<Process>, StartError> {
    start_image(Personality::Native, module.name.as_str(), module.bytes(), args, grants, files, None)
}

/// Start a module whose end status someone outside the kernel may read
/// (DOS-202): `record` is set before its first thread runs, so it learns
/// every end, also one within the first instruction.
pub(crate) fn start_watched(
    module: &'static Module, args: &str, grants: &[Grant], record: &spawn::ChildRecordRef,
) -> Result<Arc<Process>, StartError> {
    start_image(Personality::Native, module.name.as_str(), module.bytes(), args, grants, &[], Some(record))
}

/// Start an ELF image (the self-test also feeds this damaged copies).
fn start_image(
    personality: Personality, name: &'static str, file: &[u8], args: &str, grants: &[Grant], files: &[BootModuleGrant],
    record: Option<&spawn::ChildRecordRef>,
) -> Result<Arc<Process>, StartError> {
    let image = match elf::parse(file, crate::entropy::random_u64()) {
        None => return Err(StartError::NoMemory),
        Some(r) => r.map_err(StartError::Elf)?,
    };
    // The startup page comes on top of the image: keep the total within
    // the per-process limit.
    let pages = process::check_image(&image.segments, image.entry).map_err(StartError::Spawn)?;
    if pages >= process::MAX_IMAGE_PAGES {
        return Err(StartError::Spawn(SpawnError::TooLarge));
    }
    // Check the block's size before creating anything (handles are 0 here).
    let mut names: Vec<(&str, u32)> = Vec::new();
    if grants.len().saturating_add(files.len()) > STARTUP_MAX_CAPS {
        return Err(StartError::TooLong);
    }
    names.try_reserve_exact(grants.len() + files.len()).map_err(|_| StartError::NoMemory)?;
    names.extend(grants.iter().map(|g| (g.name, 0)));
    for file in files {
        if file.name.as_bytes().contains(&0) || names.iter().any(|&(name, _)| name == file.name) {
            return Err(StartError::TooLong);
        }
        names.push((file.name, 0));
    }
    drop(startup_block(args, &names)?);
    let init = |p: &Process| {
        let mut names = try_clone_names(&names)?;
        for (slot, g) in names.iter_mut().zip(grants) {
            slot.1 = match g.under {
                Some((table, h)) => table.derive_into(h, g.rights, g.flags, p.caps()),
                None => p.caps().insert_root(g.object.clone(), g.rights, g.flags),
            }
            .map_err(|_| SpawnError::NoMemory)?;
        }
        for (slot, file) in names[grants.len()..].iter_mut().zip(files) {
            slot.1 = file.install(p)?;
        }
        let block = startup_block(args, &names).map_err(|_| SpawnError::NoMemory)?;
        let arg = process::map_startup(p, &block)?;
        if let Some(record) = record {
            p.set_child(record.clone());
        }
        if grants.iter().any(|g| g.under.is_some() && g.name == DISPLAY_CAP) {
            crate::display::bind(p.id);
            // Three full-screen frames on top of the usual limit, sized from
            // the real screen: the composition frame (GUI-097), and a
            // maximized window's own copy and the staging copy of its next
            // frame (GUI-123: 3 x 33 MB at 4K). Set before the program runs.
            let frames = crate::display::frame_pages().saturating_mul(3);
            p.raise_page_limit(process::TRUSTED_PAGES.saturating_add(frames));
        }
        // A program given a terminal window's console writes there.
        for grant in grants {
            if let Object::Console(t) = &grant.object {
                p.set_tty(t);
            }
        }
        for grant in grants {
            if let Object::PciDevice(device) = &grant.object {
                device.bind(p.id);
            }
        }
        Ok(arg)
    };
    let account = if TRUSTED.contains(&name) { Account::Trusted } else { Account::Apps };
    let p = process::spawn_with(Identity { name, personality, account }, &image.segments, image.entry, None, &init).map_err(StartError::Spawn)?;
    #[cfg(target_arch = "x86_64")]
    for grant in grants {
        if let Object::PciDevice(device) = &grant.object {
            device.log_step(format_args!("{name}[{}] started with \"{args}\"", p.id));
        }
    }
    Ok(p)
}

/// Start `target` with `args` and no capabilities.
#[cfg(any(feature = "selftest", feature = "test-cases"))]
pub fn start_any(target: Target, args: &str) -> Result<Arc<Process>, StartError> {
    let Target::Module(m) = target;
    start_module(m, args, &[])
}

/// `pair`: start `server` and `client` sharing a new endpoint, named
/// `service` in both startup blocks. The server gets RECEIVE; the client
/// SEND and GRANT, so it can pass capabilities in its calls. The kernel holds
/// a send capability until both exist, so the server never sees "no
/// sender" (PEER_DEAD) while the client is still being created.
#[cfg(feature = "selftest")]
pub fn start_pair(service: &str, server: Target, client: Target) -> Result<(Arc<Process>, Arc<Process>), StartError> {
    use crate::cap::{Endpoint, Table, rights};
    let (Target::Module(s), Target::Module(c)) = (server, client);
    let ep = Endpoint::create().ok_or(StartError::NoMemory)?;
    let holder = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
    holder.insert_root(Object::Endpoint(ep.clone()), rights::SEND, 0).map_err(|_| StartError::NoMemory)?;
    let srv = start_module(s, "", &[Grant { name: service, object: Object::Endpoint(ep.clone()), rights: rights::RECEIVE, under: None, flags: 0 }])?;
    let cli = start_module(c, "", &[Grant { name: service, object: Object::Endpoint(ep), rights: rights::SEND | rights::GRANT, under: None, flags: 0 }]);
    drop(holder);
    Ok((srv, cli?))
}

/// The name of the screen capability in a startup block.
pub const DISPLAY_CAP: &str = "display";
/// The name of the keyboard and mouse capability that comes with it.
pub const INPUT_CAP: &str = "input";

pub fn start_pci_driver(target: Target, address: (u16, u8, u8, u8)) -> Result<Arc<Process>, StartError> {
    let Target::Module(module) = target;
    start_pci_module(module, address, "")
}

pub(crate) fn start_pci_module(
    module: &'static Module, address: (u16, u8, u8, u8), args: &str,
) -> Result<Arc<Process>, StartError> {
    start_pci_service(module, address, args, &[])
}

/// `start_pci_module` plus up to two more capabilities: a storage driver
/// gets the endpoints it serves its block service on (`block`, `block-ro`).
pub(crate) fn start_pci_service(
    module: &'static Module, address: (u16, u8, u8, u8), args: &str, extra: &[Grant],
) -> Result<Arc<Process>, StartError> {
    let (device, table, root) = crate::arch::pci::assign(address).map_err(StartError::Pci)?;
    let pci = Grant {
        name: "pci-device",
        object: Object::PciDevice(device.clone()),
        rights: device.driver_rights(),
        under: Some((table, root)),
        flags: 0,
    };
    let result = match extra {
        [] => start_module(module, args, &[pci]),
        [a] => start_module(module, args, &[pci, a.clone()]),
        [a, b] => start_module(module, args, &[pci, a.clone(), b.clone()]),
        _ => Err(StartError::TooLong),
    };
    if result.is_err() {
        crate::arch::pci::cancel_assignment(&device, root);
        crate::arch::pci::note_driver(address, crate::arch::pci::DriverNote::StartFailed);
    }
    result
}

/// `start_pci_module` for the boot USB host driver: also an `input-source`
/// capability (SEND only, not transferable), so the keys and pointer moves
/// it reads reach the console and the screen owner like PS/2 input.
pub(crate) fn start_pci_keyboard(
    module: &'static Module, address: (u16, u8, u8, u8),
) -> Result<Arc<Process>, StartError> {
    let source = crate::input::InputSource::create().ok_or(StartError::NoMemory)?;
    let (device, table, root) = crate::arch::pci::assign(address).map_err(StartError::Pci)?;
    let mut grants = alloc::vec::Vec::new();
    grants.push(Grant { name: "pci-device", object: Object::PciDevice(device.clone()), rights: device.driver_rights(), under: Some((table, root)), flags: 0 });
    grants.push(Grant { name: "input-source", object: Object::InputSource(source), rights: crate::cap::rights::SEND, under: None, flags: 0 });
    // A USB network adapter offers its link here (docs/NETWORK.md).
    grants.extend(crate::net::driver_grant(crate::net::Driver::Usb(address)));
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    grants.extend(crate::virtual_guest::host::usb_driver_grant(address));
    let mut args = alloc::borrow::Cow::Borrowed("keyboard");
    if let Some((wanted, disk)) = crate::fs::usb_disk_grant(address) {
        args = alloc::format!("keyboard {wanted}").into();
        grants.push(disk);
    }
    let result = start_module(module, &args, &grants);
    if result.is_err() {
        crate::arch::pci::cancel_assignment(&device, root);
        crate::arch::pci::note_driver(address, crate::arch::pci::DriverNote::StartFailed);
    }
    result
}

/// Start `target` (a module) with `args` and the screen (`display`): the
/// console pauses until the program ends.
pub fn start_display(target: Target, args: &str) -> Result<Arc<Process>, StartError> {
    let Target::Module(module) = target;
    let claim = crate::display::claim().map_err(StartError::Display)?;
    launch_display(module, args, claim, &[])
}

fn launch_display(
    module: &'static Module, args: &str, c: crate::display::Claimed, extra: &[Grant],
) -> Result<Arc<Process>, StartError> {
    let (Ok(screen), Ok(input)) = (c.table.object(c.screen, 0), c.table.object(c.input, 0)) else {
        crate::display::abandon();
        return Err(StartError::NoMemory);
    };
    let wallpaper = if module.name == "gui-control-server" && matches!(args.split(' ').next(), Some("--desktop" | "--managed")) {
        wallpaper_grant()
    } else {
        None
    };
    let mut grants: Vec<Grant> = Vec::new();
    if grants.try_reserve_exact(2 + extra.len() + usize::from(wallpaper.is_some())).is_err() {
        crate::display::abandon();
        return Err(StartError::NoMemory);
    }
    grants.push(Grant { name: DISPLAY_CAP, object: screen, rights: crate::display::GRANT_RIGHTS, under: Some((c.table, c.screen)), flags: 0 });
    grants.push(Grant { name: INPUT_CAP, object: input, rights: crate::display::INPUT_RIGHTS, under: Some((c.table, c.input)), flags: 0 });
    grants.extend(extra.iter().map(|g| Grant { name: g.name, object: g.object.clone(), rights: g.rights, under: g.under, flags: g.flags }));
    grants.extend(wallpaper);
    let r = start_module(module, args, &grants);
    if r.is_err() {
        crate::display::abandon();
    }
    r
}

/// Start `acpi-server` with the AML snapshot (`acpi::snapshot_aml`) granted read-only as
/// `acpi-tables`; the argument is the tables' length. Gives the snapshot away: a second
/// call finds nothing. Returns the process for a caller that waits (the self-test).
///
/// With `drivers`, also start `i2c-hid-driver` on every Intel LPSS I2C controller (issue
/// #334): each gets its controller, an `input-source` for the pointer, and the send side of
/// an `acpi` endpoint whose receive side `acpi-server` gets with the number of drivers, so
/// the server answers each driver's question about its controller (`user/acpi-protocol.rs`).
pub fn start_acpi_server(drivers: bool) -> Option<Arc<Process>> {
    let Target::Module(module) = find_any("acpi-server")?;
    let tables = crate::acpi::take_aml_snapshot()?;
    if drivers
        && let Some(Target::Module(driver)) = find_any("i2c-hid-driver")
        && let controllers = crate::arch::pci::lpss_i2c_controllers()
        && !controllers.is_empty()
        && let Some(endpoint) = crate::cap::Endpoint::create()
    {
        use crate::cap::rights;
        let serve = Grant { name: "acpi", object: Object::Endpoint(endpoint.clone()), rights: rights::RECEIVE, under: None, flags: 0 };
        let server = start_acpi_server_with(module, tables, crate::acpi::take_nvs_snapshot(), controllers.len(), Some(serve));
        for (address, clock) in controllers {
            let started = crate::input::InputSource::create().ok_or(StartError::NoMemory).and_then(|source| {
                start_pci_service(driver, address, &alloc::format!("{clock} {} {}", address.2, address.3), &[
                    Grant { name: "input-source", object: Object::InputSource(source), rights: rights::SEND, under: None, flags: 0 },
                    Grant { name: "acpi", object: Object::Endpoint(endpoint.clone()), rights: rights::SEND, under: None, flags: 0 },
                ])
            });
            if let Err(e) = started {
                crate::println!("I2C: {:02x}.{} driver not started ({e:?})", address.2, address.3);
            }
        }
        return server;
    }
    let _ = drivers;
    start_acpi_server_with(module, tables, crate::acpi::take_nvs_snapshot(), 0, None)
}

type Snapshot = (crate::mm::tryarc::TryArc<crate::mm::memobj::MemObject>, usize);

/// Grants: `acpi-tables` (the AML snapshot) and, when the machine has ACPI NVS, `acpi-nvs`
/// (`acpi::snapshot_nvs`), both read-only, and `serve` (`acpi`, the drivers' endpoint).
/// Arguments: the two lengths (0 = no NVS), then the number of drivers on `acpi`.
fn start_acpi_server_with(
    module: &'static Module, tables: Snapshot, nvs: Option<Snapshot>, clients: usize, serve: Option<Grant>,
) -> Option<Arc<Process>> {
    use crate::cap::rights;
    let read_only = |name, object| Grant { name, object: Object::Memory(object), rights: rights::READ | rights::MAP, under: None, flags: 0 };
    let args = alloc::format!("{} {} {clients}", tables.1, nvs.as_ref().map_or(0, |n| n.1));
    let mut grants = alloc::vec![read_only("acpi-tables", tables.0)];
    if let Some((object, _)) = nvs {
        grants.push(read_only("acpi-nvs", object));
    }
    grants.extend(serve);
    match start_module(module, &args, &grants) {
        Ok(process) => Some(process),
        Err(e) => {
            crate::println!("acpi-server: not started ({e:?})");
            None
        }
    }
}

/// `acpi-server` gets QEMU's DSDT (and NVS, if the firmware has any), loads it without a
/// failed table and exits 0, and each snapshot is handed out only once. The snapshots are
/// put back afterwards, so the leak check sees the boot state.
#[cfg(feature = "selftest")]
pub fn test_acpi_server() -> bool {
    let (Some(Target::Module(module)), Some(tables)) = (find_any("acpi-server"), crate::acpi::take_aml_snapshot()) else {
        crate::test::line(format_args!("acpi_server no module or no AML snapshot"));
        return false;
    };
    let nvs = crate::acpi::take_nvs_snapshot();
    let once = crate::acpi::take_aml_snapshot().is_none() && crate::acpi::take_nvs_snapshot().is_none();
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let base = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    // Captured: the report would otherwise land in the middle of `selftest --json` output.
    let mut status = None;
    let out = crate::syscall::capture_debug_write(|| {
        status = start_acpi_server_with(module, tables.clone(), nvs.clone(), 0, None).and_then(|p| p.wait(20_000));
    });
    // DOS-212: `wait` returns once the server's threads have stopped, but its address
    // space and capabilities go only when the reaper drops the last thread. Wait for that
    // here, so the teardown cannot land inside the next test's leak check (`ipc_demo`).
    let torn_down = crate::sched::wait_threads(threads, 3000) && crate::selftest::kept_frames() == kept;
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    crate::acpi::restore_aml_snapshot(tables.0, tables.1);
    let had_nvs = nvs.is_some();
    if let Some((object, len)) = nvs {
        crate::acpi::restore_nvs_snapshot(object, len);
    }
    // QEMU's firmware has one AML table (the DSDT) and all of it loads. A real machine's
    // (the hardware test) has SSDTs too, and AML the interpreter may not load yet: there the
    // report itself is checked, and its numbers go to the log.
    let reported = if crate::test::hwtest() {
        out.starts_with(b"acpi-server: ")
    } else {
        out.starts_with(b"acpi-server: 1 AML tables, 0 failed to load, ")
    };
    if crate::test::hwtest() {
        let text = core::str::from_utf8(&out)
            .unwrap_or("(not UTF-8)")
            .trim_end();
        crate::test::line(format_args!("acpi_server report:\n{text}"));
    }
    if status != Some(process::ExitStatus::Exited(0)) || !once || !reported {
        let out = core::str::from_utf8(&out).unwrap_or("(not UTF-8)").trim_end();
        crate::test::line(format_args!("acpi_server status={status:?} nvs={had_nvs} snapshot_taken_once={once} output={out:?}"));
        return false;
    }
    if !torn_down || after != base {
        crate::test::line(format_args!("acpi_server fail torn_down={torn_down} objects {base:?} -> {after:?}"));
        return false;
    }
    true
}

/// The hardware test (docs/HWTEST.md): start the I2C touchpad drivers as a normal boot does,
/// so their bring-up lines and first reports land in the log (issue #334). Waits for
/// `acpi-server` to answer them, then gives the tester 10 s to touch the touchpad.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn hwtest_touchpad() {
    let controllers = crate::arch::pci::lpss_i2c_controllers().len();
    crate::test::line(format_args!("hwtest touchpad: {controllers} Intel LPSS I2C controller(s)"));
    if controllers == 0 {
        return;
    }
    let Some(server) = start_acpi_server(true) else {
        crate::test::line(format_args!("hwtest touchpad: acpi-server not started"));
        return;
    };
    let _ = server.wait(40_000);
    crate::sched::sleep_ms(2_000);
    crate::println!("Touch the touchpad and click it now (10 s)...");
    crate::sched::sleep_ms(10_000);
}

/// A picture that the user has instead of one of the system's: its file, and the bytes of its pixels.
struct OwnPicture {
    file: Object,
    len: usize,
    pixels: u64,
}

/// A file of the system's that the user can replace, with the largest that is taken instead
/// (`MAX_SYSTEM_FILE`, `MAX_PIXELS` and `MAX_OVERLAY` in the programs).
struct Replaceable {
    what: &'static str,
    command: &'static str,
    max_file: u64,
    max_pixels: u64,
}

/// `tfs-server` counts the desktop's starts by the first one (ADR-0064 section 5).
const WALLPAPER: Replaceable = Replaceable {
    what: "wallpaper", command: "own-file /system/assets/wallpaper.png", max_file: 16 << 20, max_pixels: 3840 * 2160,
};
const LOGO: Replaceable = Replaceable {
    what: "logo", command: "own-file /system/assets/logo.png", max_file: 4 << 20, max_pixels: 2048 * 2048,
};

/// Boot wallpaper helper. Only the decoder receives the compressed files
/// and writable output. A compositor can receive that object only after
/// the decoder has exited and every writer is gone.
fn wallpaper_grant() -> Option<Grant<'static>> {
    const DEADLINE_MS: u64 = 2000;
    // The user's own picture may be five times as large.
    const OWN_DEADLINE_MS: u64 = 5000;

    // An image built without a wallpaper (CI) has no such module: that is
    // no fault. Every other way to the solid color is logged as
    // `WALLPAPER_UNAVAILABLE`, so `log` in the desktop's terminal says why.
    if !crate::limine::modules().iter().any(|module| module.name == "wallpaper.png") {
        return None;
    }
    let Some(Target::Module(decoder)) = find_any("image-decoder") else {
        return wallpaper_unavailable("no_decoder", 0);
    };
    // The user's own picture first (ADR-0064), with a logo only if that is the user's own too: ours is
    // painted in our wallpaper. The system's is there for every fault in it.
    if let Some(own) = own_picture(&WALLPAPER) {
        let logo = own_picture(&LOGO);
        for logo in [logo.as_ref(), None].into_iter().skip(usize::from(logo.is_none())) {
            match decode_wallpaper(decoder, Some(&own), logo, OWN_DEADLINE_MS) {
                Ok(grant) => return Some(grant),
                Err((reason, _)) => own_unusable(logo.map_or(WALLPAPER.what, |_| "logo with your wallpaper"), reason),
            }
        }
    }
    match decode_wallpaper(decoder, None, None, DEADLINE_MS) {
        Ok(grant) => Some(grant),
        Err((reason, value)) => wallpaper_unavailable(reason, value),
    }
}

fn own_unusable(what: &str, reason: &str) {
    crate::println!("Your own {what} cannot be used ({reason})");
}

/// The picture that the user has instead of the system's, if any. `tfs-client` copies it: the decoder
/// reads files that anybody may have made, and gets no way to the file service.
fn own_picture(which: &Replaceable) -> Option<OwnPicture> {
    copy_own_picture(which).unwrap_or_else(|reason| {
        own_unusable(which.what, reason);
        None
    })
}

fn copy_own_picture(which: &Replaceable) -> Result<Option<OwnPicture>, &'static str> {
    use crate::cap::rights;
    use crate::mm::memobj::MemObject;
    use core::sync::atomic::AtomicU64;
    const DEADLINE_MS: u64 = 5000;
    // Without a file service nothing is changed.
    let (Ok(client), Ok(service)) = (crate::fs::module(crate::fs::CLIENT), crate::fs::client_grant()) else {
        return Ok(None);
    };
    let pages = which.max_file / PAGE_SIZE;
    let copy = MemObject::create(Account::Trusted, pages, &Arc::new(AtomicU64::new(0)), 0, pages).map_err(|_| "no_memory")?;
    let to = Grant {
        name: "copy", object: Object::Memory(copy.clone()),
        rights: rights::READ | rights::WRITE | rights::MAP, under: None, flags: 0,
    };
    let child = start_module(client, which.command, &[service, to]).map_err(|_| "start_failed")?;
    let len = match child.wait(DEADLINE_MS) {
        Some(process::ExitStatus::Exited(0)) => return Ok(None),
        Some(process::ExitStatus::Exited(len)) if len > 1 && u64::from(len) <= which.max_file => len as usize,
        None => {
            child.cancel_startup_helper();
            return Err("timeout");
        }
        Some(_) => return Err("not_read"),
    };
    let mut start = [0u8; 24];
    // SAFETY: the object's first page is its own and larger than `start`. The one program that could
    // write there has ended, and nobody else has the object yet.
    unsafe {
        core::ptr::copy_nonoverlapping(crate::mm::phys_to_virt(copy.frame(0)), start.as_mut_ptr(), start.len());
    }
    let pixels = picture_bytes(&start, which.max_pixels).ok_or("size")?;
    Ok(Some(OwnPicture { file: Object::Memory(copy), len, pixels }))
}

/// The bytes of the pixels of the PNG file that starts with `start`, by the size it says it has; the
/// decoder holds it to that. `None`: it is no PNG file, or the picture is too large.
fn picture_bytes(start: &[u8; 24], max_pixels: u64) -> Option<u64> {
    let (signature, sizes) = start.split_first_chunk::<16>()?;
    if !signature.starts_with(b"\x89PNG\r\n\x1a\n") || !signature.ends_with(b"IHDR") {
        return None;
    }
    let (width, height) = sizes.split_first_chunk::<4>()?;
    let width = u64::from(u32::from_be_bytes(*width));
    let height = u64::from(u32::from_be_bytes(height.try_into().ok()?));
    let pixels = width.checked_mul(height).filter(|n| (1..=max_pixels).contains(n))?;
    Some(pixels * 4)
}

/// Decode the user's wallpaper `own`, with the user's `logo` if there is one, or else the system's.
fn decode_wallpaper(
    decoder: &'static Module, own: Option<&OwnPicture>, logo: Option<&OwnPicture>, deadline_ms: u64,
) -> Result<Grant<'static>, (&'static str, u64)> {
    use crate::cap::rights;
    use crate::mm::memobj::MemObject;
    use core::sync::atomic::AtomicU64;
    // For the pixels of the system's two pictures.
    const SYSTEM_BYTES: u64 = 8 << 20;
    let mut grants = Vec::new();
    let mut files = Vec::new();
    if grants.try_reserve_exact(3).is_err() || files.try_reserve_exact(2).is_err() {
        return Err(("no_memory", 0));
    }
    let read = rights::READ | rights::MAP;
    let mut lens = [0; 2];
    // Four numbers go before the pixels.
    let mut bytes = 16;
    if let Some(own) = own {
        for (index, name, picture) in [(0, "base-png", Some(own)), (1, "overlay-png", logo)] {
            let Some(picture) = picture else { continue };
            lens[index] = picture.len;
            bytes += picture.pixels;
            grants.push(Grant { name, object: picture.file.clone(), rights: read, under: None, flags: 0 });
        }
    } else {
        let base = BootModuleGrant::find("wallpaper.png", "base-png", 4 << 20).ok_or(("base_rejected", 0))?;
        let overlay = BootModuleGrant::find("overlay.png", "overlay-png", 512 << 10);
        // An absent overlay is optional. A present but rejected module makes
        // the whole theme fall back to its solid color.
        if overlay.is_none() && crate::limine::modules().iter().any(|module| module.name == "overlay.png") {
            return Err(("overlay_rejected", 0));
        }
        lens = [base.len(), overlay.as_ref().map_or(0, BootModuleGrant::len)];
        bytes = SYSTEM_BYTES;
        files.push(base);
        files.extend(overlay);
    }
    let pages = bytes.div_ceil(PAGE_SIZE);
    let args = alloc::format!("{} {}", lens[0], lens[1]);
    let charge = Arc::new(AtomicU64::new(0));
    let pixels = MemObject::create(Account::Trusted, pages, &charge, 0, pages).map_err(|_| ("no_memory", 0))?;
    let pixels = Object::Memory(pixels);
    grants.push(Grant {
        name: "pixels", object: pixels.clone(),
        rights: rights::READ | rights::WRITE | rights::MAP, under: None, flags: 0,
    });
    let child = start_module_with_boot_modules(decoder, &args, &grants, &files).map_err(|_| ("start_failed", 0))?;
    match child.wait(deadline_ms) {
        Some(process::ExitStatus::Exited(0)) => {
            drop(child);
            Ok(Grant { name: "wallpaper-pixels", object: pixels, rights: read, under: None, flags: 0 })
        }
        None => {
            child.cancel_startup_helper();
            crate::println!("Wallpaper decoder timed out");
            Err(("timeout", deadline_ms))
        }
        Some(status) => {
            crate::println!("Wallpaper decoder failed: {:?}", status);
            Err(match status {
                process::ExitStatus::Exited(code) => ("decoder_exit", u64::from(code)),
                _ => ("decoder_fault", 0),
            })
        }
    }
}

/// Log why the desktop gets its solid color instead of the wallpaper.
fn wallpaper_unavailable(reason: &str, value: u64) -> Option<Grant<'static>> {
    use crate::event::{Event, EventId, Key, Severity};
    Event::new(EventId::WallpaperUnavailable, Severity::Warning).with(Key::Reason, reason).with(Key::Value, value).emit();
    None
}

#[path = "session_launcher.rs"]
pub(crate) mod session_launcher;
#[path = "session_worker.rs"]
mod session_worker;
#[path = "theme_import.rs"]
mod theme_import;
#[path = "log_worker.rs"]
mod log_worker;
#[path = "installed_apps.rs"]
mod installed_apps;
#[path = "app_library.rs"]
mod app_library;
#[path = "update_watch.rs"]
mod update_watch;
#[cfg(all(target_arch = "x86_64", feature = "hypervisor"))]
#[path = "driver_service.rs"]
mod driver_service;
#[path = "spawn.rs"]
pub(crate) mod spawn;

/// At most this many clients in a `session`.
pub const SESSION_MAX_CLIENTS: usize = 8;
/// The compositor's capability names for its clients' endpoints.
pub const SESSION_CLIENT_CAPS: [&str; SESSION_MAX_CLIENTS] = ["client1", "client2", "client3", "client4", "client5", "client6", "client7", "client8"];
/// The client's name for its endpoint to the compositor.
pub const SESSION_GUI_CAP: &str = "gui";

const SESSION_RECONNECT_CAP: &str = "gui-reconnect";

/// Start a compositor and its clients, with a private recovery channel per client.
pub fn start_session(compositor: Target, clients: &[Target], managed: bool) -> Result<(Arc<Process>, Vec<Arc<Process>>), StartError> {
    let Target::Module(module) = compositor;
    if managed && clients.is_empty() {
        return session_launcher::start(module).map(|p| (p, Vec::new()));
    }
    start_session_with(module, clients, managed)
}

/// With programs that are there from the start. Not inlined: the desktop is started without them, and needs the room on the stack.
#[inline(never)]
fn start_session_with(module: &'static Module, clients: &[Target], managed: bool) -> Result<(Arc<Process>, Vec<Arc<Process>>), StartError> {
    use crate::cap::{Endpoint, Table, rights};
    if clients.is_empty() || clients.len() > SESSION_MAX_CLIENTS {
        return Err(StartError::TooLong);
    }
    // The compositor and the terminal read their settings from the settings
    // service, when the ISO has it (ADR-0028).
    let settings = crate::settings::client_grant();
    // The desktop layout is written only through `settings-desktop`, which
    // only a managed compositor gets (ADR-0028 section 6), also after a restart.
    let desktop = if managed { crate::settings::desktop_grant() } else { None };
    let holder = Table::with_owner(0).map_err(|_| StartError::NoMemory)?;
    let mut links = Vec::new();
    let mut extra = Vec::new();
    let mut started = Vec::new();
    links.try_reserve_exact(clients.len()).map_err(|_| StartError::NoMemory)?;
    extra.try_reserve_exact(clients.len() + 2).map_err(|_| StartError::NoMemory)?;
    started.try_reserve_exact(clients.len()).map_err(|_| StartError::NoMemory)?;
    for index in 0..clients.len() {
        let gui = Endpoint::create().ok_or(StartError::NoMemory)?;
        let reconnect = Endpoint::create().ok_or(StartError::NoMemory)?;
        // Keep the compositor endpoint live until its client has started.
        let sender = holder.insert_root(Object::Endpoint(gui.clone()), rights::SEND, 0).map_err(|_| StartError::NoMemory)?;
        let receiver = holder.insert_root(Object::Endpoint(reconnect.clone()), rights::RECEIVE, 0).map_err(|_| StartError::NoMemory)?;
        extra.push(Grant { name: SESSION_CLIENT_CAPS[index], object: Object::Endpoint(gui.clone()), rights: rights::RECEIVE, under: None, flags: 0 });
        links.push((gui, reconnect, sender, receiver));
    }
    extra.extend(settings.as_ref().cloned());
    extra.extend(desktop.as_ref().cloned());
    let claim = crate::display::claim_session().map_err(StartError::Display)?;
    let args = if managed { "--managed" } else { "" };
    let comp = launch_display(module, args, claim, &extra)?;
    let mut first_err = None;
    let mut receivers = [None; SESSION_MAX_CLIENTS];
    for (index, (client, (gui, reconnect, sender, receiver))) in clients.iter().zip(links).enumerate() {
        let Target::Module(m) = *client;
        let gui_grant = Grant { name: SESSION_GUI_CAP, object: Object::Endpoint(gui), rights: rights::SEND | rights::GRANT, under: None, flags: 0 };
        let reconnect_grant = Grant { name: SESSION_RECONNECT_CAP, object: Object::Endpoint(reconnect), rights: rights::SEND, under: None, flags: 0 };
        // The terminal window runs the same shell as the screen, on its own
        // pseudo-console; it gets its settings in `start_terminal`. Any other
        // client gets what an app manifest may ask for at most (ADR-0036):
        // settings read access and the keyboard layout. This path starts
        // the clients its caller names, with no manifest to read.
        let result = if client.name() == session_launcher::TERMINAL {
            session_launcher::start_terminal(m, crate::arch::keymap().code(), &[gui_grant, reconnect_grant], None, None)
        } else {
            let grants = session_launcher::GRANT_SETTINGS_READ | session_launcher::GRANT_KEYMAP;
            session_launcher::start_app(m, grants, &[gui_grant, reconnect_grant], session_launcher::Workers::default(), None).map(|(app, _)| app)
        };
        match result {
            Ok(p) => {
                started.push(p);
                receivers[index] = Some(receiver);
            }
            Err(e) => {
                first_err.get_or_insert(e);
                let _ = holder.close(receiver);
            }
        }
        let _ = holder.close(sender);
    }
    let original = comp.clone();
    if let Err(err) = crate::sched::spawn("session-restart", move || {
        original.wait_for_exit();
        let reconnect_until = crate::arch::monotonic_ns().saturating_add(5_000_000_000);
        if let Some(claim) = crate::display::take_restart(original.id) {
            drop(original);
            let settings = [settings.as_ref().cloned(), desktop.as_ref().cloned()];
            if let Err(err) = restart_session(module, args, claim, &holder, &receivers, settings, reconnect_until) {
                crate::println!("Session restart failed: {:?}", err);
            }
        }
        session_launcher::release_fonts();
    }) {
        crate::display::cancel_restart(comp.id);
        session_launcher::release_fonts();
        return Err(StartError::Spawn(SpawnError::Thread(err)));
    }
    match first_err {
        None => Ok((comp, started)),
        Some(e) => Err(e),
    }
}

fn restart_session(
    module: &'static Module,
    args: &str,
    claim: crate::display::Claimed,
    holder: &crate::cap::Table,
    receivers: &[Option<u32>; SESSION_MAX_CLIENTS],
    settings: [Option<Grant<'static>>; 2],
    reconnect_until: u64,
) -> Result<(), StartError> {
    use crate::cap::{Endpoint, rights};
    use crate::ipc::{self, Deadline, Pending};

    let prepare = || {
        let mut grants = Vec::new();
        grants.try_reserve_exact(receivers.len() + 2).map_err(|_| StartError::NoMemory)?;
        let mut senders = [None; SESSION_MAX_CLIENTS];
        for (index, receiver) in receivers.iter().enumerate() {
            if receiver.is_none() {
                continue;
            }
            let ep = Endpoint::create().ok_or(StartError::NoMemory)?;
            senders[index] = Some(holder.insert_root(Object::Endpoint(ep.clone()),
                rights::SEND | rights::GRANT, 0).map_err(|_| StartError::NoMemory)?);
            grants.push(Grant { name: SESSION_CLIENT_CAPS[index], object: Object::Endpoint(ep), rights: rights::RECEIVE, under: None, flags: 0 });
        }
        grants.extend(settings.into_iter().flatten());
        Ok((grants, senders))
    };
    let (grants, senders) = match prepare() {
        Ok(prepared) => prepared,
        Err(err) => {
            crate::display::abandon();
            return Err(err);
        }
    };
    let replacement = launch_display(module, args, claim, &grants)?;
    crate::println!("Session restarted compositor {}", replacement.id);
    let pending = Pending::new();
    // One deadline for the whole session, so unresponsive clients cannot
    // retain capabilities indefinitely or extend the recovery per client.
    let deadline = Deadline::from_ns(reconnect_until);
    for (&receiver, sender) in receivers.iter().zip(senders) {
        let (Some(receiver), Some(sender)) = (receiver, sender) else { continue };
        let recovery_ended = || replacement.status().is_some()
            || crate::arch::monotonic_ns() >= reconnect_until;
        if !recovery_ended()
            && let Ok(request) = ipc::recv(holder, &pending, receiver, 0, deadline, &recovery_ended)
        {
            for &handle in &request.handles[..request.count] {
                let _ = holder.close(handle);
            }
            if request.count != 0 || recovery_ended()
                || ipc::reply_with_kernel_grant(holder, &pending, request.token, sender).is_err()
            {
                ipc::abort(&pending, request.token);
            }
        }
        let _ = holder.close(sender);
        let _ = holder.close(receiver);
    }
    Ok(())
}

#[cfg(feature = "selftest")]
pub(crate) fn test_failed_restart(target: Target) -> bool {
    use crate::display;
    let Target::Module(module) = target;
    if display::claim_session().is_err() {
        return false;
    }
    const ORIGINAL: u64 = 4242;
    display::bind(ORIGINAL);
    display::process_gone(ORIGINAL, true);
    let Some(input) = display::input_owner() else { return false };
    input.feed_key(0x1e);
    for byte in [0x08, 1, 0] {
        input.feed_mouse(byte);
    }
    let gap_discarded = input.pending() == 0;
    let reserved = display::claim().err() == Some(display::ClaimError::Busy)
        && display::take_restart(ORIGINAL + 1).is_none();
    let Some(claim) = display::take_restart(ORIGINAL) else { return false };
    #[cfg(target_arch = "x86_64")]
    crate::arch::inject_raw_input(crate::arch::RawInput::Key(0x1e));
    display::bind(ORIGINAL + 2);
    let _ = crate::input::poll_console();
    let raw_discarded = input.pending() == 0;
    // Exercise the real launcher error path with an oversized startup block.
    let args = ["0123456789"; 420].concat();
    let failed = matches!(launch_display(module, &args, claim, &[]), Err(StartError::TooLong));
    gap_discarded && raw_discarded && reserved && failed && display::holder() == 0 && !crate::console::paused()
}

/// Self-test: the demo programs `hello` and `ticker` (boot modules from
/// user/demos) each start as their own process, are listed by
/// `sched::processes` with their name, the native personality and one
/// thread while they run, write exactly their expected output and exit with
/// 0. Unknown names are not found; names are compared without case. Like the
/// other user-mode tests it waits until the threads are reaped and every
/// page is back, so nothing it started is still being freed when the next
/// test measures memory.
#[cfg(feature = "selftest")]
pub fn test_programs() -> bool {
    use process::ExitStatus;
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let expected: [(&str, &[u8]); 2] = [
        ("hello", b"Hello from user mode (ring 3).\n"),
        ("ticker", b"tick 1\ntick 2\ntick 3\ntick 4\ntick 5\n"),
    ];
    let mut ok = find_any("nope").is_none() && find_any("HELLO").is_some_and(|p| p.name() == "hello");
    for (name, want) in expected {
        let Some(program) = find_any(name) else { return false };
        let mut status = None;
        let mut listed = false;
        let out = crate::syscall::capture_debug_write(|| {
            let Ok(p) = start_any(program, "") else { return };
            // `ticker` runs for about 4 s, long enough to be seen.
            if name == "ticker" {
                listed = crate::sched::processes().iter().any(|q| {
                    q.id == p.id && q.name() == "ticker" && q.personality() == Personality::Native && q.threads() == 1
                });
            }
            status = p.wait(15_000);
        });
        ok &= status == Some(ExitStatus::Exited(0)) && out == want && (name != "ticker" || listed);
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

// writero: writes to its startup block (`rdi`), which must be read-only:
// the process must die with a page fault (14), never exit 0.
#[cfg(all(target_arch = "x86_64", feature = "selftest"))]
core::arch::global_asm!(
    ".section .rodata.toren_programs,\"a\"",
    ".global toren_prog_writero_start",
    "toren_prog_writero_start:",
    "mov byte ptr [rdi], 1",
    "xor edi, edi",
    "mov eax, 1",
    "syscall",
    "ud2",
    ".global toren_prog_writero_end",
    "toren_prog_writero_end:",
);

#[cfg(all(target_arch = "aarch64", feature = "selftest"))]
core::arch::global_asm!(
    ".section .rodata.toren_programs,\"a\"",
    ".balign 4",
    ".global toren_prog_writero_start",
    "toren_prog_writero_start:",
    "strb wzr, [x0]",
    "mov x0, #0",
    "mov x8, #1",
    "svc #0",
    "udf #0",
    ".global toren_prog_writero_end",
    "toren_prog_writero_end:",
    ".text",
);

/// Self-test of the ELF loader with the boot module `elftest` (user/elftest):
///
/// - The module is there and parses: entry point and four segments.
/// - Damaged copies give exactly the expected error, one case per check in
///   `elf::parse` (truncated, magic, kind, type, header sizes, program
///   header table outside the file, interpreter, dynamic, TLS, W+X, file
///   size above memory size, bytes outside the file, offset and address in
///   different page positions, a position-independent image with an
///   impossible alignment or size, a segment in the stack's region), and
///   none creates a process.
/// - 3000 random damages of the headers (seeded, the seed is printed on
///   failure) never fault the kernel; what parses is checked like any image.
/// - `run elftest a b`: exits 0 with exactly `elftest: OK args=a b` (the
///   program checks its startup block, data, zeroed bss and read-only data).
/// - The startup page is read-only: a program writing to it page-faults.
/// - `pair test elftest elftest`: server and client exchange ten calls and
///   a notification capability and both exit 0.
/// - `pair` with a built-in program, arguments that do not fit in the
///   startup block and a capability name over 24 bytes are refused.
/// - Afterwards every thread, page, capability, endpoint and notification
///   is back.
#[cfg(feature = "selftest")]
pub fn test_elf_load() -> bool {
    use process::ExitStatus;
    let Some(Target::Module(module)) = find_any("elftest") else {
        crate::test::line(format_args!("elf_load no module elftest"));
        return false;
    };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let base = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    let file = module.bytes();
    let mut ok = true;
    let fail = |what: &str| {
        crate::test::line(format_args!("elf_load {}", what));
        false
    };

    // The real file.
    let phoff = match elf::parse(file, crate::entropy::random_u64()) {
        Some(Ok(img)) if img.segments.len() == 4 && img.segments.iter().any(|s| s.flags.exec && (s.vaddr..s.vaddr + s.pages * PAGE_SIZE).contains(&img.entry)) => {
            u64::from_le_bytes(file[32..40].try_into().unwrap_or_default()) as usize
        }
        _ => return fail("parse elftest"),
    };
    let phnum = u16::from_le_bytes([file[56], file[57]]) as usize;
    let ph = |i: usize| phoff + i * 56;
    let kind = |i: usize| u32::from_le_bytes(file[ph(i)..ph(i) + 4].try_into().unwrap_or_default());
    let Some(load) = (0..phnum).find(|&i| kind(i) == 1) else { return fail("no load") };
    let Some(other) = (0..phnum).find(|&i| kind(i) != 1) else { return fail("no other phdr") };
    let Some(exec) = (0..phnum).find(|&i| kind(i) == 1 && file[ph(i) + 4] & 1 != 0) else { return fail("no exec") };

    // Damaged copies: (name, change, expected error).
    type Change = fn(&mut Vec<u8>, usize, usize, usize);
    let cases: [(&str, Change, ElfError); 22] = [
        ("short", |f, _, _, _| f.truncate(63), ElfError::Truncated),
        ("magic", |f, _, _, _| f[1] = b'X', ElfError::BadMagic),
        ("class32", |f, _, _, _| f[4] = 1, ElfError::WrongKind),
        ("big_endian", |f, _, _, _| f[5] = 2, ElfError::WrongKind),
        ("machine", |f, _, _, _| f[18] = 3, ElfError::WrongKind),
        ("object_file", |f, _, _, _| f[16] = 1, ElfError::NotExecutable),
        ("phentsize", |f, _, _, _| f[54] = 32, ElfError::BadHeader),
        ("phnum0", |f, _, _, _| f[56..58].copy_from_slice(&[0, 0]), ElfError::BadHeader),
        ("phoff_out", |f, _, _, _| f[32..40].copy_from_slice(&u64::MAX.to_le_bytes()), ElfError::Truncated),
        ("phdrs_cut", |f, ph, _, _| f.truncate(ph + 8), ElfError::Truncated),
        ("interp", |f, _, o, _| f[o..o + 4].copy_from_slice(&3u32.to_le_bytes()), ElfError::Dynamic),
        ("dynamic", |f, _, o, _| {
            f[16] = 2;
            f[o..o + 4].copy_from_slice(&2u32.to_le_bytes())
        }, ElfError::Dynamic),
        ("tls", |f, _, o, _| f[o..o + 4].copy_from_slice(&7u32.to_le_bytes()), ElfError::Tls),
        ("w_and_x", |f, _, _, x| f[x + 4] |= 2, ElfError::WriteExecute),
        ("filesz", |f, _, l, _| {
            let m = u64::from_le_bytes(f[l + 40..l + 48].try_into().unwrap_or_default());
            f[l + 32..l + 40].copy_from_slice(&(m + 1).to_le_bytes())
        }, ElfError::BadSegment),
        ("offset_out", |f, _, l, _| f[l + 8..l + 16].copy_from_slice(&0x7fff_f000u64.to_le_bytes()), ElfError::BadSegment),
        ("misaligned", |f, _, l, _| f[l + 16] ^= 8, ElfError::BadSegment),
        // Position-independent images: a place that does not exist.
        ("align_not_power", |f, _, l, _| f[l + 48..l + 56].copy_from_slice(&0x3000u64.to_le_bytes()), ElfError::BadSegment),
        ("align_huge", |f, _, l, _| f[l + 48..l + 56].copy_from_slice(&(1u64 << 63).to_le_bytes()), ElfError::BadSegment),
        ("pie_too_large", |f, _, l, _| f[l + 16..l + 24].copy_from_slice(&(process::IMAGE_REGION.end - process::IMAGE_REGION.start).to_le_bytes()), ElfError::BadSegment),
        ("pie_wraps", |f, _, l, _| f[l + 40..l + 48].copy_from_slice(&(u64::MAX - 2 * PAGE_SIZE).to_le_bytes()), ElfError::BadSegment),
        ("reserved", |f, _, l, _| {
            f[16] = 2;
            let v = process::STACK_REGION.start + u64::from_le_bytes(f[l + 8..l + 16].try_into().unwrap_or_default()) % PAGE_SIZE;
            f[l + 16..l + 24].copy_from_slice(&v.to_le_bytes())
        }, ElfError::Reserved),
    ];
    for (name, change, want) in cases {
        let mut f = file.to_vec();
        let at = if matches!(name, "interp" | "dynamic" | "tls") { ph(other) } else { ph(load) };
        change(&mut f, phoff, at, ph(exec));
        let got = start_image(Personality::Native, "elf-damaged", &f, "", &[], &[], None);
        if !matches!(got, Err(StartError::Elf(e)) if e == want) {
            ok &= fail(name);
            crate::test::line(format_args!("elf_load {} got={:?}", name, got.map(|p| p.id)));
        }
    }

    // Random damage to the headers never faults the kernel.
    let seed = crate::time::ticks() | 1;
    let mut x = seed;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let head = file.len().min(phoff + phnum * 56);
    let mut f = file.to_vec();
    for _ in 0..3000 {
        f.copy_from_slice(file);
        for _ in 0..1 + next() % 4 {
            let i = next() as usize % head;
            f[i] = next() as u8;
        }
        if let Some(Ok(img)) = elf::parse(&f, next()) {
            // Whatever parses is a well-formed image request: `check_image`
            // decides, and must not fault either.
            let _ = process::check_image(&img.segments, img.entry);
        }
    }

    // `run elftest a b`.
    let mut status = None;
    let out = crate::syscall::capture_debug_write(|| {
        if let Ok(p) = start_any(Target::Module(module), "a b") {
            status = p.wait(10_000);
        }
    });
    if status != Some(ExitStatus::Exited(0)) || out != b"elftest: OK args=a b\n" {
        ok &= fail("run");
        crate::test::line(format_args!("elf_load run status={:?} out={}", status, alloc::string::String::from_utf8_lossy(&out)));
    }

    // An ordinary module gets the selected file as a read-only, local memory
    // capability. elftest checks the contents, zero padding and write denial.
    let grant = BootModuleGrant::find("elftest", "boot-file", file.len());
    if let Some(grant) = grant {
        let mut checksum = 0u64;
        for &byte in file {
            checksum = checksum.rotate_left(5) ^ u64::from(byte);
        }
        let args = alloc::format!("boot-file {} {}", grant.len(), checksum);
        let result = start_module_with_boot_modules(module, &args, &[], &[grant])
            .ok().and_then(|p| p.wait(10_000));
        if result != Some(ExitStatus::Exited(0)) {
            ok &= fail("boot-file mapping");
        }
        let ungranted = start_module(module, &args, &[]).ok().and_then(|p| p.wait(10_000));
        if ungranted != Some(ExitStatus::Exited(61)) {
            ok &= fail("boot-file ungranted");
        }
    } else {
        ok &= fail("boot-file selection");
    }
    if BootModuleGrant::find("elftest", "boot-file", file.len() - 1).is_some()
        || BootModuleGrant::find("missing-boot-file", "boot-file", usize::MAX).is_some()
    {
        ok &= fail("boot-file limit or lookup");
    }

    // The startup page is read-only.
    {
        unsafe extern "C" {
            static toren_prog_writero_start: u8;
            static toren_prog_writero_end: u8;
        }
        // SAFETY: symbols from the global_asm above.
        let code = bytes(unsafe { &toren_prog_writero_start }, unsafe { &toren_prog_writero_end });
        let seg = process::Segment { vaddr: CODE, bytes: code, pages: 1, flags: crate::mm::MapFlags::RX };
        crate::usertest::expect_user_fault();
        let st = process::spawn_with(Identity::native("elf-writero"), &[seg], CODE, None, &|p| process::map_startup(p, &[0u8; 32]))
            .ok()
            .and_then(|p| p.wait(10_000));
        if st != Some(ExitStatus::Faulted(crate::arch::PAGE_FAULT)) {
            ok &= fail("startup page writable");
        }
    }

    // `pair test elftest elftest`.
    let mut got = (None, None);
    let out = crate::syscall::capture_debug_write(|| {
        if let Ok((s, c)) = start_pair("test", Target::Module(module), Target::Module(module)) {
            got = (s.wait(10_000), c.wait(10_000));
        }
    });
    let out = alloc::string::String::from_utf8_lossy(&out);
    if got != (Some(ExitStatus::Exited(0)), Some(ExitStatus::Exited(0))) || !out.contains("elftest: server OK\n") || !out.contains("elftest: client OK\n") {
        ok &= fail("pair");
        crate::test::line(format_args!("elf_load pair {:?} out={}", got, out));
    }

    // Refusals.
    let long = alloc::vec![b'a'; 4096];
    let long = core::str::from_utf8(&long).unwrap_or("");
    if !matches!(start_module(module, long, &[]), Err(StartError::TooLong)) {
        ok &= fail("args too long");
    }
    if !matches!(start_pair("a-name-longer-than-24-bytes", Target::Module(module), Target::Module(module)), Err(StartError::TooLong)) {
        ok &= fail("name too long");
    }

    ok &= crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept);
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    if after != base {
        ok &= fail("objects left");
        crate::test::line(format_args!("elf_load objects {:?} -> {:?} seed={}", base, after, seed));
    }
    if !ok {
        crate::test::line(format_args!("elf_load seed={}", seed));
    }
    ok
}

/// Self-test of read-only memory for programs (DOS-234): `elftest relro`
/// checks `mem_read_only` and then writes to a relocated pointer table, which
/// must end it with a page fault (vector 14) after its last line.
#[cfg(feature = "selftest")]
pub fn test_user_relro() -> bool {
    use process::ExitStatus;
    let Some(module) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut status = None;
    let out = crate::syscall::capture_debug_write(|| {
        crate::usertest::expect_user_fault();
        status = start_any(module, "relro").ok().and_then(|p| p.wait(10_000));
    });
    let ok = status == Some(ExitStatus::Faulted(crate::arch::PAGE_FAULT)) && out == b"elftest: relro write\n";
    if !ok {
        crate::test::line(format_args!("user_relro {:?} {:?}", status, core::str::from_utf8(&out)));
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test of `mem_protect` from a program: `elftest protect <last access>`
/// checks the call, then two threads on it, and at last does something that the
/// page does not allow, which must end it with a page fault (vector 14).
#[cfg(feature = "selftest")]
pub fn test_user_protect() -> bool {
    use process::ExitStatus;
    let Some(module) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut ok = true;
    for args in ["protect read none", "protect write none", "protect write read"] {
        let mut status = None;
        let out = crate::syscall::capture_debug_write(|| {
            crate::usertest::expect_user_fault();
            // Each of its 2000 rounds is a shootdown, and on a busy machine they take their time (DOS-312).
            status = start_any(module, args).ok().and_then(|p| {
                let ended = || p.status().is_some() && p.threads() == 0;
                if !crate::selftest::wait_while_moving(20_000, crate::arch::smp::shootdowns, ended) {
                    // The next test must not have it beside it.
                    p.kill();
                    p.wait(5000);
                    return None;
                }
                p.status()
            });
        });
        if status != Some(ExitStatus::Faulted(crate::arch::PAGE_FAULT)) || out != b"elftest: last access\n" {
            crate::test::line(format_args!("user_protect {:?} {:?} {:?}", args, status, core::str::from_utf8(&out)));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test that no CPU keeps a page that a program has given back (`AddressSpace::forget`): two copies of `elftest replace` at once.
/// One that finds something else than its own in a page ends with an error.
#[cfg(feature = "selftest")]
pub fn test_user_replace() -> bool {
    use process::ExitStatus::Exited;
    let Some(module) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let programs = [(); 2].map(|()| start_any(module, "replace").ok());
    let ended = || programs.iter().flatten().all(|p| p.status().is_some() && p.threads() == 0);
    if !crate::selftest::wait_while_moving(20_000, crate::arch::smp::shootdowns, ended) {
        // The next test must not have them beside it.
        programs.iter().flatten().for_each(|p| p.kill());
    }
    let status = programs.map(|p| p.and_then(|p| p.wait(5000)));
    let ok = status == [Some(Exited(0)); 2];
    if !ok {
        crate::test::line(format_args!("user_replace {status:?}"));
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test of a program that starts copies of itself (ADR-0050): `elftest copy check` does all of
/// it. The spawner has a budget of 4 and only the right to make copies.
#[cfg(feature = "selftest")]
pub fn test_user_copy() -> bool {
    use crate::cap::{flags, rights};
    use process::ExitStatus::Exited;
    if cfg!(not(target_arch = "x86_64")) {
        return false; // There is no call 57 yet (tests/aarch64-selftests.txt).
    }
    let Some(Target::Module(module)) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let (kept, promised) = (crate::selftest::kept_frames(), crate::mm::frame::promised());
    let mut ok = true;
    for (personality, args, text) in [
        (Personality::Native, "copy native", ""),
        (Personality::Linux, "copy check", "elftest: copies work\n"),
    ] {
        let Some(spawner) = spawn::Spawner::create(4) else { return false };
        let grant = Grant { name: "copier", object: Object::Spawner(spawner), rights: rights::EXECUTE | rights::GRANT, under: None, flags: flags::TRANSFERABLE };
        let mut end = None;
        let out = crate::syscall::capture_debug_write(|| {
            if personality == Personality::Linux {
                // One of the copies reads what it does not have.
                crate::usertest::expect_user_fault();
            }
            let program = start_image(personality, module.name.as_str(), module.bytes(), args, &[grant], &[], None);
            end = program.ok().and_then(|p| Some((p.wait(60_000)?, p.fault())));
        });
        if end.map(|(status, _)| status) != Some(Exited(0)) || out != text.as_bytes() {
            crate::test::line(format_args!("user_copy {:?} {:?} {:?}", args, end, core::str::from_utf8(&out)));
            ok = false;
        }
    }
    let ended = crate::sched::wait_threads(threads, 3000);
    let left = (crate::mm::frame::promised(), crate::selftest::kept_frames());
    if !ended || left != (promised, kept) {
        crate::test::line(format_args!("user_copy ended {ended}, promised {promised} and {}, frames {kept} and {}", left.0, left.1));
        ok = false;
    }
    ok
}

/// Self-test of pages that become code while the program runs (ADR-0047):
/// `elftest code <last access>` checks what is refused, then runs new code in
/// the same place many times on two threads, and at last does something that
/// the page does not allow. A native program is refused even with the capability.
#[cfg(feature = "selftest")]
pub fn test_user_code() -> bool {
    use crate::cap::rights;
    use process::ExitStatus;
    let Some(Target::Module(module)) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let fault = |vector| (ExitStatus::Faulted(vector), &b"elftest: last access\n"[..]);
    let mut ok = true;
    for (personality, args, (want, text)) in [
        (Personality::Native, "code native", (ExitStatus::Exited(0), &b""[..])),
        (Personality::Linux, "code write", fault(crate::arch::PAGE_FAULT)),
        (Personality::Linux, "code data", fault(crate::arch::EXECUTE_FAULT)),
        (Personality::Linux, "code none", fault(crate::arch::EXECUTE_FAULT)),
    ] {
        let grant = Grant { name: "new-code", object: Object::NewCode, rights: rights::EXECUTE | rights::GRANT, under: None, flags: 0 };
        let mut status = None;
        let out = crate::syscall::capture_debug_write(|| {
            if matches!(want, ExitStatus::Faulted(_)) {
                crate::usertest::expect_user_fault();
            }
            status = start_image(personality, module.name.as_str(), module.bytes(), args, &[grant], &[], None).ok().and_then(|p| p.wait(20_000));
        });
        if status != Some(want) || out != text {
            crate::test::line(format_args!("user_code {:?} {:?} {:?}", args, status, core::str::from_utf8(&out)));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test of `protection_set` (ADR-0075), from a program: what is refused, then each choice, and that it holds. Without the
/// right to send, and on a computer that lacks what is asked for, nothing changes.
#[cfg(feature = "selftest")]
pub fn test_user_protection() -> bool {
    use crate::cap::rights;
    use process::ExitStatus::Exited;
    let Some(Target::Module(module)) = find_any("elftest") else { return false };
    let kept = crate::selftest::kept_frames();
    let threads = crate::sched::list().len();
    let now = || (crate::sched::sharing() as u32, if crate::arch::security().barrier { 1 } else { 2 }, crate::arch::smp::branches() as u32);
    let start = now();
    let security = crate::arch::security();
    let run = |args: &str, right| {
        let grant = Grant { name: "protection", object: Object::Protection, rights: right, under: None, flags: 0 };
        start_image(Personality::Native, module.name.as_str(), module.bytes(), args, &[grant], &[], None).ok().and_then(|p| p.wait(20_000))
    };
    let mut ok = true;
    for (args, which, value) in [
        ("protection 1 1", 1, 1),
        ("protection 1 2", 1, 2),
        ("protection 1 4", 1, 4),
        ("protection 1 3", 1, 3),
        ("protection 2 2", 2, 2),
        ("protection 2 1", 2, 1),
        ("protection 4 1", 4, 1),
        ("protection 4 3", 4, 3),
        ("protection 4 2", 4, 2),
    ] {
        let has = match which {
            1 => security.threads.known,
            2 => security.has_barrier || value == 2,
            _ => security.branches == crate::arch::KernelBranches::EachEntry,
        };
        let before = now();
        let status = run(args, rights::SEND);
        let want = match (has, which) {
            (false, _) => before,
            (true, 1) => (value, before.1, before.2),
            (true, 2) => (before.0, value, before.2),
            _ => (before.0, before.1, value),
        };
        let code = if has { crate::syscall::OK } else { crate::syscall::NOT_SUPPORTED } as u32;
        if status != Some(Exited(code)) || now() != want {
            crate::test::line(format_args!("user_protection {args:?} {status:?} {:?}, not {want:?}", now()));
            ok = false;
        }
    }
    // No guest runs here that would have to start again (`driver_vm_cards` has one).
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    {
        use core::sync::atomic::Ordering::Relaxed;
        let only = &crate::arch::pci::ONLY_SHIELDED;
        let chosen = only.load(Relaxed);
        for (args, want) in [("protection 3 1", true), ("protection 3 2", false)] {
            let status = run(args, rights::SEND);
            if status != Some(Exited(crate::syscall::OK as u32)) || only.load(Relaxed) != want {
                crate::test::line(format_args!("user_protection {args:?} {status:?}"));
                ok = false;
            }
        }
        only.store(chosen, Relaxed);
    }
    // Every call that the program tries is refused then, so it ends at the first.
    let before = now();
    let mut status = None;
    let out = crate::syscall::capture_debug_write(|| status = run("protection 1 4", rights::GRANT));
    ok &= status == Some(Exited(151)) && !out.is_empty() && now() == before;
    if let Some(how) = crate::cpu::Threads::from_number(start.0.into()) {
        ok &= crate::sched::set_sharing(how);
    }
    crate::sched::set_barrier(start.1 == 1 || !security.has_barrier);
    // A Linux program does nothing for it: the kernel is protected from it from its first call on, and only from it.
    #[cfg(target_arch = "x86_64")]
    {
        let before = crate::arch::smp::branches();
        ok &= crate::arch::smp::set_branches(crate::cpu::Branches::Guard);
        crate::test::take_entries(true);
        let started = start_image(Personality::Linux, module.name.as_str(), module.bytes(), "guarded", &[], &[], None);
        let status = started.ok().and_then(|p| p.wait(20_000));
        let entries = crate::test::take_entries(false);
        ok &= status == Some(Exited(0)) && match (security.branches == crate::arch::KernelBranches::EachEntry, entries) {
            (true, (with, without, others)) => with >= 100 && without == 0 && others == 0,
            (false, _) => true,
        };
        // Not in the middle of what `selftest --json` prints.
        if crate::arch::cpu::pretends_ibrs() {
            crate::test::line(format_args!("user_protection guarded={status:?} entries={entries:?}"));
        }
        ok &= crate::arch::smp::set_branches(before);
    }
    ok && now() == start && crate::sched::wait_threads(threads, 3000) && crate::selftest::kept_frames() == kept
}

/// Self-test of faults and interruptions that go to the program's runtime
/// (`crate::upcall`): `elftest upcall check` goes through all kinds of faults and
/// some hundred interruptions. The other cases end with a fault, and it must be
/// the program's own, except where the handler itself faults.
#[cfg(feature = "selftest")]
pub fn test_user_upcall() -> bool {
    use crate::cap::rights;
    use process::ExitStatus::{Exited, Faulted};
    if cfg!(not(target_arch = "x86_64")) {
        return false; // There is no call 56 yet (tests/aarch64-selftests.txt).
    }
    let Some(Target::Module(module)) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let (native, linux) = (Personality::Native, Personality::Linux);
    let start = "elftest: start\n";
    let mut ok = true;
    let mut own_fault = None;
    for (personality, args, want, text) in [
        (native, "upcall native", Exited(0), ""),
        (linux, "upcall check", Exited(0), "elftest: start\nelftest: upcalls work\n"),
        // Without a handler, and then what has to look the same in the reports.
        (linux, "upcall off", Faulted(6), start),
        (linux, "upcall end", Faulted(6), start),
        (linux, "upcall no-area", Faulted(6), start),
        (linux, "upcall half-area", Faulted(6), start),
        (linux, "upcall read-only", Faulted(6), start),
        (linux, "upcall handler", Faulted(14), start),
        (linux, "upcall no-area-interrupt", Faulted(14), start),
    ] {
        let grant = Grant { name: "new-code", object: Object::NewCode, rights: rights::EXECUTE | rights::GRANT, under: None, flags: 0 };
        let mut end = None;
        let out = crate::syscall::capture_debug_write(|| {
            if want != Exited(0) {
                crate::usertest::expect_user_fault();
            }
            let program = start_image(personality, module.name.as_str(), module.bytes(), args, &[grant], &[], None);
            end = program.ok().and_then(|p| Some((p.wait(20_000)?, p.fault())));
        });
        let fault = end.and_then(|(_, fault)| fault).map(|fault| (fault.rip, fault.address));
        let same = want != Faulted(6) || fault.is_some() && *own_fault.get_or_insert(fault) == fault;
        if end.map(|(status, _)| status) != Some(want) || out != text.as_bytes() || !same {
            crate::test::line(format_args!("user_upcall {:?} {:?} {:?}", args, end, core::str::from_utf8(&out)));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test of memory that is there when it is first touched, from a program:
/// `elftest demand <last access>` checks the call, then two threads that touch
/// the same new pages at once. The last access must end it with a page fault,
/// except for `end`.
#[cfg(feature = "selftest")]
pub fn test_user_demand() -> bool {
    use process::ExitStatus;
    let Some(module) = find_any("elftest") else { return false };
    let threads = crate::sched::list().len();
    let (kept, promised) = (crate::selftest::kept_frames(), crate::mm::frame::promised());
    let mut ok = true;
    for args in ["demand end", "demand read-only", "demand none", "demand below", "demand jump"] {
        let end = match args {
            "demand end" => ExitStatus::Exited(0),
            "demand jump" => ExitStatus::Faulted(crate::arch::EXECUTE_FAULT),
            _ => ExitStatus::Faulted(crate::arch::PAGE_FAULT),
        };
        let mut status = None;
        let out = crate::syscall::capture_debug_write(|| {
            if end != ExitStatus::Exited(0) {
                crate::usertest::expect_user_fault();
            }
            status = start_any(module, args).ok().and_then(|p| p.wait(20_000));
        });
        if status != Some(end) || out != b"elftest: last access\n" {
            crate::test::line(format_args!("user_demand {:?} {:?} {:?}", args, status, core::str::from_utf8(&out)));
            ok = false;
        }
    }
    ok & crate::sched::wait_threads(threads, 3000)
        & (crate::selftest::kept_frames() == kept)
        & (crate::mm::frame::promised() == promised)
}

/// Self-test of address-space randomization (DOS-228):
///
/// - The places the extreme random values pick are inside their regions:
///   an image of any size and alignment, the stack with its guard page and
///   the startup page, never overlapping.
/// - `elftest layout`, started eight times, reports a different address for
///   its code, its stack and its startup page every time, each in its region.
/// - `hello layout` reports a different mapping window every time
///   (`libtoren::window`), below the images.
#[cfg(feature = "selftest")]
pub fn test_aslr() -> bool {
    use process::{ExitStatus, IMAGE_REGION, STACK_REGION, StackPlace, USER_STACK_PAGES};
    const STARTS: usize = 8;
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let mut ok = true;
    for r in [0, 1, 255, 256, u64::MAX / 2, u64::MAX - 1, u64::MAX] {
        for (top, align) in [(PAGE_SIZE, PAGE_SIZE), (64 << 20, 2 << 20), (IMAGE_REGION.end - IMAGE_REGION.start, PAGE_SIZE)] {
            let fits = elf::slide(top, align, r)
                .is_some_and(|s| s % align == 0 && s >= IMAGE_REGION.start && s.checked_add(top).is_some_and(|e| e <= IMAGE_REGION.end));
            if !fits {
                ok = false;
                crate::test::line(format_args!("aslr image top={:#x} align={:#x} random={:#x}", top, align, r));
            }
        }
        let p = StackPlace::pick([r, r, r]);
        let guard = p.top - (USER_STACK_PAGES + 1) * PAGE_SIZE;
        if p.top % PAGE_SIZE != 0 || p.startup % PAGE_SIZE != 0 || p.startup < STACK_REGION.start
            || p.startup + PAGE_SIZE > guard || p.top + PAGE_SIZE > STACK_REGION.end
        {
            ok = false;
            crate::test::line(format_args!("aslr stack random={:#x} {:?}", r, p));
        }
    }
    ok &= elf::slide(IMAGE_REGION.end - IMAGE_REGION.start + 1, PAGE_SIZE, 0).is_none();

    // One line per start: the program's name and `N` addresses in hex.
    fn starts<const N: usize>(program: &str, prefix: &str) -> Option<[[u64; N]; STARTS]> {
        let module = find_any(program)?;
        let mut all = [[0; N]; STARTS];
        for row in &mut all {
            let mut status = None;
            let out = crate::syscall::capture_debug_write(|| {
                status = start_any(module, "layout").ok().and_then(|p| p.wait(10_000));
            });
            let mut words = core::str::from_utf8(&out).ok()?.strip_prefix(prefix)?.split_ascii_whitespace();
            for address in row.iter_mut() {
                *address = u64::from_str_radix(words.next()?, 16).ok()?;
            }
            if status != Some(ExitStatus::Exited(0)) || words.next().is_some() {
                return None;
            }
        }
        Some(all)
    }
    fn check<const N: usize>(name: &str, got: Option<[[u64; N]; STARTS]>, regions: [core::ops::Range<u64>; N]) -> bool {
        let good = got.is_some_and(|all| {
            all.iter().enumerate().all(|(i, row)| {
                (0..N).all(|k| regions[k].contains(&row[k]) && all[..i].iter().all(|before| before[k] != row[k]))
            })
        });
        if !good {
            crate::test::line(format_args!("aslr {} {:x?}", name, got));
        }
        good
    }
    ok &= check("elftest", starts::<3>("elftest", "elftest: layout"), [IMAGE_REGION, STACK_REGION, STACK_REGION]);
    ok &= check("hello", starts::<1>("hello", "hello: layout"), [0x100_0000_0000..IMAGE_REGION.start]);
    ok & crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept)
}

/// Self-test with Codex's demo programs (user/ipc-demo-*, built on
/// libtoren): `pair ipc-demo ipc-demo-server ipc-demo-client`. The client
/// checks ping, echo up to a full 4096-byte message, a passed notification
/// and malformed requests, prints `ipc-demo: OK` and exits 0; the server
/// exits 0 when its last sender is gone. Nothing may be left behind.
#[cfg(feature = "selftest")]
pub fn test_ipc_demo() -> bool {
    use process::ExitStatus;
    let (Some(server), Some(client)) = (find_any("ipc-demo-server"), find_any("ipc-demo-client")) else {
        crate::test::line(format_args!("ipc_demo modules missing"));
        return false;
    };
    let threads = crate::sched::list().len();
    let kept = crate::selftest::kept_frames();
    let base = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    let mut got = (None, None);
    let out = crate::syscall::capture_debug_write(|| {
        if let Ok((s, c)) = start_pair("ipc-demo", server, client) {
            got = (c.wait(15_000), s.wait(15_000));
        }
    });
    let out = alloc::string::String::from_utf8_lossy(&out);
    let mut ok = got == (Some(ExitStatus::Exited(0)), Some(ExitStatus::Exited(0))) && out.ends_with("ipc-demo: OK\n") && !out.contains("FAIL");
    if !ok {
        crate::test::line(format_args!("ipc_demo client={:?} server={:?} out={}", got.0, got.1, out));
    }
    ok &= crate::sched::wait_threads(threads, 3000) & (crate::selftest::kept_frames() == kept);
    let after = (crate::cap::live_nodes(), crate::cap::live_endpoints(), crate::ipc::live_notifications());
    if after != base {
        ok = false;
        crate::test::line(format_args!("ipc_demo objects {:?} -> {:?}", base, after));
    }
    ok
}

/// A copy of the startup names, allocated fallibly (DOS-200): `Vec::clone`
/// would stop the kernel on a failed allocation instead of failing the start.
pub(crate) fn try_clone_names<'a>(names: &[(&'a str, u32)]) -> Result<Vec<(&'a str, u32)>, SpawnError> {
    let mut v = Vec::new();
    v.try_reserve_exact(names.len()).map_err(|_| SpawnError::NoMemory)?;
    v.extend_from_slice(names);
    Ok(v)
}
