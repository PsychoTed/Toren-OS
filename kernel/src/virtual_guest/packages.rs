// SPDX-License-Identifier: MIT OR Apache-2.0
//! Driver packages (ADR-0071, section 3): guests that are fetched after the installation. The boot module `driver-packages`, which is
//! signed with the rest of the system, says what each consists of and which devices it drives. A program that has the files hands them
//! in (`driver_package`), and the kernel starts the guest from a copy of its own, if that is what the list says.

use super::host;
use crate::arch::pci::{self, Purpose};
use crate::cap::{Object, rights};
use crate::mm::PAGE_SIZE;
use crate::mm::frame::Account;
use crate::mm::given_back::{self, Need};
use crate::mm::memobj::{CreateError, MemObject};
use crate::mm::tryarc::TryArc;
use crate::programs::{Grant, Tries};
use crate::sync::Mutex;
use crate::syscall::{CAP_DENIED, INVALID_ARGUMENT, INVALID_HANDLE, NO_MEMORY, NOT_SUPPORTED, OK, PEER_DEAD, WOULD_BLOCK};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use sha2::{Digest, Sha384};
use toren_drivers::{FILES, File, PACKAGES, Package};

// sha2 picks AVX2 at run time unless built with its software backend, and the kernel saves no SIMD registers.
#[cfg(not(sha2_backend = "soft"))]
compile_error!("build the kernel with --cfg sha2_backend=\"soft\" (kernel/.cargo/config.toml)");

/// The guests that a package can be. What a guest that starts so late is connected to is in docs/DRIVER_VM.md.
fn purpose(guest: &str) -> Option<Purpose> {
    match guest {
        "graphics" => Some(Purpose::Graphics),
        // QEMU has no card that the graphics guest drives, so its cases start the sound guest like this.
        #[cfg(feature = "test-cases")]
        "sound" => Some(Purpose::Sound),
        _ => None,
    }
}

/// `None`: the list is missing or damaged, and no package can be started.
pub(crate) fn list() -> Option<&'static str> {
    let module = crate::limine::modules().iter().find(|module| module.name == "driver-packages")?;
    core::str::from_utf8(module.bytes()).ok().filter(|list| toren_drivers::are_packages(list, |guest| purpose(guest).is_some()))
}

/// The package to start for a card, which no guest in the system has a driver for.
pub(crate) fn for_card(list: &str, guest: &str, device: &toren_drivers::Device) -> Option<u8> {
    let at = toren_drivers::packages(list).position(|package| package.guest == guest && package.driver(device).is_some())?;
    u8::try_from(at).ok()
}

/// The files of a package that the kernel has checked: memory that only the kernel writes, as what `vm-host` gets.
pub(super) struct Fetched {
    pub(super) index: u8,
    pub(super) files: Vec<Grant<'static>>,
}

/// Something that one can have at a time, until it is dropped.
struct Held(&'static AtomicBool);

impl Held {
    fn take(flag: &'static AtomicBool) -> Option<Held> {
        // Made only when it was free: one that is made and dropped frees what somebody else holds.
        (!flag.swap(true, Ordering::AcqRel)).then(|| Held(flag))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// A start is under way. It ends with the call, however that ends.
static STARTING: AtomicBool = AtomicBool::new(false);
/// Which package that is.
static WHICH: AtomicUsize = AtomicUsize::new(usize::MAX);

/// Kinds that have a guest already. For now one of each: two graphics guests need two ways for programs to call them.
static GRAPHICS: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "test-cases")]
static SOUND: AtomicBool = AtomicBool::new(false);

fn guests(purpose: Purpose) -> &'static AtomicBool {
    match purpose {
        #[cfg(feature = "test-cases")]
        Purpose::Sound => &SOUND,
        _ => &GRAPHICS,
    }
}

/// The graphics guest of the system itself runs, until what it answers is dropped.
pub(super) fn graphics_runs() -> impl Drop + Send + 'static {
    GRAPHICS.store(true, Ordering::Release);
    Held(&GRAPHICS)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ran {
    Never,
    Now,
    /// It has ended too often. The service does not start it again unless the user asks for it.
    Failed,
}
static RAN: Mutex<[Ran; PACKAGES]> = Mutex::new([Ran::Never; PACKAGES]);

fn set_ran(index: u8, ran: Ran) {
    if let Some(place) = RAN.lock().get_mut(usize::from(index)) {
        *place = ran;
    }
}

/// Has it been started, and not failed since?
pub(crate) fn runs(index: u8) -> bool {
    RAN.lock().get(usize::from(index)) == Some(&Ran::Now)
}

/// 1 no device here needs it, 2 it can be started, 3 it is being started, 4 it runs, 5 it has failed.
fn state(index: usize, purpose: Purpose) -> u64 {
    let ran = RAN.lock().get(index).copied();
    match ran {
        _ if STARTING.load(Ordering::Acquire) && WHICH.load(Ordering::Acquire) == index => 3,
        Some(Ran::Now) => 4,
        _ if !has_card(index, purpose) => 1,
        Some(Ran::Failed) => 5,
        _ => 2,
    }
}

fn has_card(index: usize, purpose: Purpose) -> bool {
    super::vm::supported().is_some() && u8::try_from(index).is_ok_and(|index| !pci::cards_for_guests(purpose, Some(index)).is_empty())
}

/// Is there a device here for one of the packages?
pub(crate) fn is_needed() -> bool {
    list().is_some_and(|list| {
        toren_drivers::packages(list).enumerate().any(|(index, package)| purpose(package.guest).is_some_and(|purpose| has_card(index, purpose)))
    })
}

/// May programs want to call a graphics guest that is started later?
pub(super) fn may_draw() -> bool {
    list().is_some_and(|list| {
        toren_drivers::packages(list).enumerate()
            .any(|(index, package)| purpose(package.guest) == Some(Purpose::Graphics) && has_card(index, Purpose::Graphics))
    })
}

/// Why a package was not started. All memory has been given back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The list cannot be read.
    NoList,
    NoPackage,
    /// No card here needs it.
    NoCard,
    /// There is one, but it cannot be lent now. Its note in `hwinfo` says why.
    CardTaken,
    /// Another start is under way.
    Starting,
    /// A guest of this kind runs. A rule for now, and no part of what the call means.
    Runs,
    /// The file of this number is too long or too short.
    Length(usize),
    /// Or it is not what the list says.
    Content(usize),
    /// Or it is no ordinary memory.
    Memory(usize),
    NoMemory,
    /// The caller is being ended.
    Ending,
}

impl Refusal {
    fn answer(self) -> (u64, u64) {
        let file = |why, file: usize| (INVALID_ARGUMENT, (file as u64) << 8 | why);
        match self {
            Refusal::NoList => (NOT_SUPPORTED, 1),
            Refusal::NoCard => (NOT_SUPPORTED, 2),
            Refusal::CardTaken => (NOT_SUPPORTED, 3),
            Refusal::Starting => (WOULD_BLOCK, 1),
            Refusal::Runs => (WOULD_BLOCK, 2),
            Refusal::NoPackage => (INVALID_ARGUMENT, 0),
            Refusal::Length(at) => file(1, at),
            Refusal::Content(at) => file(2, at),
            Refusal::Memory(at) => file(3, at),
            Refusal::NoMemory => (NO_MEMORY, 0),
            Refusal::Ending => (PEER_DEAD, 0),
        }
    }
}

/// Starts the package with this number from `files`, one for each in the list and in its order.
///
/// The caller may write to them all the while. So each page is copied first, and only the copy is looked at.
pub(crate) fn start(index: usize, files: &[TryArc<MemObject>; FILES]) -> Result<(), Refusal> {
    let list = list().ok_or(Refusal::NoList)?;
    let package = toren_drivers::packages(list).nth(index).ok_or(Refusal::NoPackage)?;
    let (Some(purpose), Ok(number)) = (purpose(package.guest), u8::try_from(index)) else { return Err(Refusal::NoPackage) };
    let _start = Held::take(&STARTING).ok_or(Refusal::Starting)?;
    WHICH.store(index, Ordering::Release);
    let guest = Held::take(guests(purpose)).ok_or(Refusal::Runs)?;
    if !has_card(index, purpose) {
        return Err(Refusal::NoCard);
    }
    // All of them before any memory is taken.
    for (at, (file, given)) in package.files().zip(files).enumerate() {
        if !given.is_ordinary() {
            return Err(Refusal::Memory(at));
        }
        if given.pages() != file.length.div_ceil(PAGE_SIZE) {
            return Err(Refusal::Length(at));
        }
    }
    let mut copies = Vec::new();
    copies.try_reserve_exact(FILES).map_err(|_| Refusal::NoMemory)?;
    for (at, (file, given)) in package.files().zip(files).enumerate() {
        let name = if file.what == "linux" { "linux" } else { "ramdisk" };
        let object = Object::Memory(checked_copy(at, &file, given)?);
        copies.push(Grant { name, object, rights: rights::READ | rights::MAP, under: None, flags: 0 });
    }
    run(Fetched { index: number, files: copies }, purpose, package, guest)
}

/// Every refusal drops what there is of the copy.
fn checked_copy(at: usize, file: &File, given: &MemObject) -> Result<TryArc<MemObject>, Refusal> {
    let pages = file.length.div_ceil(PAGE_SIZE);
    // The system's own, as the guests that come with it. But it leaves the reserve alone, like a program: the memory is promised before
    // any is taken, whatever others take meanwhile.
    let charge = crate::mm::try_arc(core::sync::atomic::AtomicU64::new(0)).map_err(|_| Refusal::NoMemory)?;
    // As when a program makes an object: what the file service keeps for others comes back first, if that is enough.
    let short = |error: &CreateError| matches!(error, CreateError::NoMemory);
    let made = given_back::wait_for(Need::Fixed(pages), short, &crate::process::ending, || MemObject::create(Account::Apps, pages, &charge, 0, pages));
    let copy = made.map_err(|error| match error {
        _ if crate::process::ending() => Refusal::Ending,
        CreateError::BadSize | CreateError::Quota | CreateError::NoMemory => Refusal::NoMemory,
    })?;
    let mut hash = Sha384::new();
    let mut left = file.length;
    for page in 0..pages {
        if page.is_multiple_of(256) && crate::process::ending() {
            return Err(Refusal::Ending);
        }
        let bytes = left.min(PAGE_SIZE);
        left = left.saturating_sub(bytes);
        let to = crate::mm::phys_to_virt(copy.frame(page));
        // SAFETY: both pages belong to objects that are held here, and are RAM (`is_ordinary`). The caller may write to its own at the same
        // time; that only changes the bytes copied. Nobody else has the copy, which was created for this and is zero after the file's end.
        let copied = unsafe {
            core::ptr::copy_nonoverlapping(crate::mm::phys_to_virt(given.frame(page)).cast_const(), to, bytes as usize);
            core::slice::from_raw_parts(to.cast_const(), bytes as usize)
        };
        hash.update(copied);
    }
    if hash.finalize()[..] != file.sha384 { Err(Refusal::Content(at)) } else { Ok(copy) }
}

/// The guest from files that were checked, now and each time it ends, like those of the system (`host::MAX_RESTARTS`).
fn run(fetched: Fetched, purpose: Purpose, package: Package<'static>, held: Held) -> Result<(), Refusal> {
    let index = fetched.index;
    let started = host::start_package(purpose, &fetched).ok_or(Refusal::CardTaken)?;
    let guest = started.map_err(|error| {
        crate::println!("Driver package {}: not started: {error:?}", package.name);
        Refusal::NoMemory
    })?;
    crate::println!("Driver package {}: started as process {}", package.name, guest.id);
    set_ran(index, Ran::Now);
    #[cfg(feature = "test-cases")]
    LAST.lock().replace(guest.clone());
    let first = guest.clone();
    let watched = crate::sched::spawn("package-guest", move || {
        // It ends so when Linux does not give memory back that nobody draws with any more.
        let meant = |status| status == crate::process::ExitStatus::Exited(0);
        crate::programs::keep_running("Driver package: the guest", "no such driver until it is started again", Tries::UpTo(host::MAX_RESTARTS), &meant, guest, &|| {
            host::wait_for_cards();
            let again = host::start_package(purpose, &fetched).unwrap_or(Err(crate::programs::StartError::NoMemory));
            #[cfg(feature = "test-cases")]
            again.as_ref().ok().inspect(|guest| drop(LAST.lock().replace((*guest).clone())));
            again
        });
        // The card is reset, and nobody has it until somebody starts the package again.
        host::wait_for_cards();
        drop(fetched);
        set_ran(index, Ran::Failed);
        drop(held);
    });
    watched.map(|_| ()).map_err(|_| {
        // Nobody would notice its end.
        first.kill();
        set_ran(index, Ran::Never);
        Refusal::NoMemory
    })
}

/// `driver_package(packages, operation, index, pointer, length)` (docs/ABI.md).
pub(crate) fn sys_driver_package([handle, operation, index, pointer, length, rest]: [u64; 6]) -> (u64, u64) {
    let Ok(handle) = u32::try_from(handle) else { return (INVALID_HANDLE, 0) };
    let Some(p) = crate::sched::current_process() else { return (NOT_SUPPORTED, 0) };
    match p.caps().object(handle, rights::SEND) {
        Ok(Object::DriverPackages) => {}
        Ok(_) => return (CAP_DENIED, 0),
        Err(e) => return (crate::ipc::cap_code(e), 0),
    }
    let (Ok(index), 0) = (usize::try_from(index), rest) else { return (INVALID_ARGUMENT, 0) };
    match operation {
        1 => {
            let Some(list) = list() else { return Refusal::NoList.answer() };
            let Some(package) = toren_drivers::packages(list).nth(index) else { return Refusal::NoPackage.answer() };
            let Some(purpose) = purpose(package.guest) else { return Refusal::NoPackage.answer() };
            let text = package.whole().as_bytes();
            // The state, and how long the text is, also when there is no room for it.
            let answer = state(index, purpose) | (text.len() as u64) << 32;
            if length < text.len() as u64 {
                return (INVALID_ARGUMENT, answer);
            }
            if p.space().copy_to_user(pointer, text).is_ok() { (OK, answer) } else { (INVALID_ARGUMENT, 0) }
        }
        2 if length == FILES as u64 => {
            let mut raw = [0; FILES * 4];
            if p.space().copy_from_user(pointer, &mut raw).is_err() {
                return (INVALID_ARGUMENT, 0);
            }
            let mut files = [const { None }; FILES];
            for (file, raw) in files.iter_mut().zip(raw.as_chunks::<4>().0) {
                *file = match p.caps().object(u32::from_le_bytes(*raw), rights::READ) {
                    Ok(Object::Memory(object)) => Some(object),
                    Ok(_) => return (CAP_DENIED, 0),
                    Err(e) => return (crate::ipc::cap_code(e), 0),
                };
            }
            let [Some(linux), Some(ramdisk)] = files else { return (INVALID_ARGUMENT, 0) };
            start(index, &[linux, ramdisk]).map_or_else(Refusal::answer, |()| (OK, 0))
        }
        _ => (INVALID_ARGUMENT, 0),
    }
}

/// The guest that [`run`] has started last, for [`test`].
#[cfg(feature = "test-cases")]
static LAST: Mutex<Option<alloc::sync::Arc<crate::process::Process>>> = Mutex::new(None);

/// A program's memory with a boot file in it, and `more` pages.
#[cfg(feature = "test-cases")]
fn test_object(name: &str, more: u64) -> Option<TryArc<MemObject>> {
    let bytes = crate::limine::modules().iter().find(|module| module.name == name)?.bytes();
    let pages = (bytes.len() as u64).div_ceil(PAGE_SIZE).checked_add(more)?;
    let object = MemObject::create(Account::Apps, pages, &alloc::sync::Arc::new(core::sync::atomic::AtomicU64::new(0)), 0, pages).ok()?;
    for (page, chunk) in bytes.chunks(PAGE_SIZE as usize).enumerate() {
        // SAFETY: the page is this new object's, and as large as a chunk.
        unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), crate::mm::phys_to_virt(object.frame(page as u64)), chunk.len()) };
    }
    Some(object)
}

/// Changes a byte of the object's page, and back the next time.
#[cfg(feature = "test-cases")]
fn test_flip(object: &MemObject, page: u64) {
    // SAFETY: the test holds the object, whose pages are RAM. Nothing else writes to it, and who copies it meanwhile expects that.
    unsafe {
        let byte = crate::mm::phys_to_virt(object.frame(page)).add(7);
        byte.write_volatile(byte.read_volatile() ^ 1);
    }
}

/// The case `driver_vm_package_sound`: what is refused, and that it costs no memory; a caller that writes to the files meanwhile, or ends
/// in the middle; then a guest that starts, is started again when it ends, fails, and can be started once more.
#[cfg(feature = "test-cases")]
pub(crate) fn test() -> bool {
    use crate::process::ExitStatus;
    use crate::programs::{BootModuleGrant, Target};
    use crate::test::line;
    use alloc::sync::Arc;
    let wait = |ms: u64, done: &mut dyn FnMut() -> bool| {
        (0..ms / 10).any(|_| {
            crate::sched::sleep_ms(10);
            done()
        })
    };
    let (Some(linux), Some(ramdisk), Some(longer)) = (test_object("package-linux", 0), test_object("package-ramdisk", 0), test_object("package-linux", 1)) else {
        line(format_args!("driver_vm_package no files"));
        return false;
    };
    let good = || [linux.clone(), ramdisk.clone()];
    let free = || crate::mm::frame::stats().1;
    let now = || state(0, Purpose::Sound);
    let mut pass = true;
    let mut check = |what: &str, ok: bool| {
        line(format_args!("driver_vm_package {what}={ok}"));
        pass &= ok;
    };
    check("can_start", now() == 2 && !may_draw());

    // The first time warms up the heap.
    let last = ramdisk.pages().saturating_sub(1);
    let changed = || {
        test_flip(&ramdisk, last);
        let refused = start(0, &good());
        test_flip(&ramdisk, last);
        refused == Err(Refusal::Content(1))
    };
    check("changed", changed());
    // So much is gone that the system's reserve would have to give the rest.
    let no_memory = || {
        let hog = crate::mm::frame::unpromised().saturating_sub(crate::mm::reserve().pages()).saturating_sub(linux.pages());
        let hog = MemObject::create(Account::Apps, hog, &Arc::new(core::sync::atomic::AtomicU64::new(0)), 0, hog);
        hog.is_ok() && start(0, &good()) == Err(Refusal::NoMemory)
    };
    check("no_memory", no_memory());
    let before = free();
    check("changed_again", changed());
    check("longer", start(0, &[longer.clone(), ramdisk.clone()]) == Err(Refusal::Length(0)));
    check("swapped", start(0, &[ramdisk.clone(), linux.clone()]) == Err(Refusal::Length(0)));
    let registers = MemObject::device(linux.frame(0), linux.pages(), crate::mm::CacheMode::WriteBack);
    check("registers", registers.is_some_and(|object| start(0, &[object, ramdisk.clone()]) == Err(Refusal::Memory(0))));
    check("unknown", start(1, &good()) == Err(Refusal::NoPackage));
    check("no_memory_again", no_memory());
    let back = wait(5_000, &mut || free() == before);
    line(format_args!("driver_vm_package refused free={} before={before}", free()));
    check("memory_back", back);

    // A refused one leaves the door shut for the next.
    let twice = |why| (0..2).all(|_| start(0, &good()) == Err(why));
    // Two at once: the second sees that the first is under way.
    let other = good();
    test_flip(&other[1], last);
    let first = crate::sched::spawn("first-start", move || {
        let _ = start(0, &other);
    });
    let under_way = wait_short(&|| STARTING.load(Ordering::Acquire));
    check("two", first.is_ok() && under_way && now() == 3 && twice(Refusal::Starting));
    check("two_over", wait(60_000, &mut || !STARTING.load(Ordering::Acquire)) && now() == 2);
    test_flip(&ramdisk, last);

    // Whatever somebody writes meanwhile, what is accepted is what the list says.
    if let Some(file) = list().and_then(|list| toren_drivers::packages(list).next()).and_then(|package| package.files().nth(1)) {
        static WRITING: AtomicBool = AtomicBool::new(true);
        let theirs = ramdisk.clone();
        let writer = crate::sched::spawn("writer", move || {
            while WRITING.load(Ordering::Acquire) {
                test_flip(&theirs, last);
                test_flip(&theirs, last);
            }
        });
        let (mut taken, mut refused) = (0, 0);
        let sound = (0..12).all(|_| match checked_copy(1, &file, &ramdisk) {
            Ok(copy) => {
                taken += 1;
                checked_copy(1, &file, &copy).is_ok()
            }
            Err(why) => {
                refused += 1;
                why == Refusal::Content(1)
            }
        });
        WRITING.store(false, Ordering::Release);
        line(format_args!("driver_vm_package while_writing taken={taken} refused={refused}"));
        check("while_writing", writer.is_ok() && sound);
        check("after_writing", wait(5_000, &mut || checked_copy(1, &file, &ramdisk).is_ok()));
    }

    // From a program, through the system call: what it may not do, and its end in the middle of a start.
    let program = |args: &str, right| {
        let Some(Target::Module(module)) = crate::programs::find_any("elftest") else { return None };
        let grant = Grant { name: "driver-packages", object: Object::DriverPackages, rights: right, under: None, flags: 0 };
        let files = [BootModuleGrant::find("package-linux", "linux", 64 << 20)?, BootModuleGrant::find("package-ramdisk", "ramdisk", 64 << 20)?];
        crate::programs::start_module_with_boot_modules(module, args, &[grant], &files).ok()
    };
    let ends = |args: &str, right| program(args, right).and_then(|process| process.wait(60_000));
    check("no_right", ends("packages denied", rights::GRANT) == Some(ExitStatus::Exited(0)));
    check("call", ends("packages query", rights::SEND) == Some(ExitStatus::Exited(0)));
    // The program before may still be giving its memory back. All of it is when nothing has changed for a while.
    let (mut last_seen, mut same) = (0, 0);
    let settled = wait(5_000, &mut || {
        same = if free() == last_seen { same + 1 } else { 0 };
        last_seen = free();
        same >= 10 && last_seen.abs_diff(before) < 16
    });
    check("settled", settled);
    let before = free();
    if let Some(process) = program("packages start", rights::SEND) {
        let under_way = wait_short(&|| STARTING.load(Ordering::Acquire));
        process.kill();
        let status = process.wait(20_000);
        drop(process);
        let over = wait(5_000, &mut || !STARTING.load(Ordering::Acquire) && free() == before);
        line(format_args!("driver_vm_package ended under_way={under_way} status={status:?} over={over} free={} before={before}", free()));
        check("ended", under_way && status == Some(ExitStatus::Killed) && over && now() == 2);
    } else {
        check("ended", false);
    }

    // It starts, and again each time it ends, until that was too often.
    let used = || pci::lent_card_runs();
    check("started", ends("packages start", rights::SEND) == Some(ExitStatus::Exited(0)) && now() == 4);
    check("one_guest", twice(Refusal::Runs));
    for round in 0..=host::MAX_RESTARTS {
        let runs = wait(60_000, &mut { used });
        let guest = LAST.lock().take();
        check("runs", runs && guest.is_some() && now() == 4);
        drop(guest.inspect(|guest| guest.kill()));
        let next = round == host::MAX_RESTARTS || wait(60_000, &mut || LAST.lock().is_some());
        check("next", next);
    }
    check("failed", wait(60_000, &mut || now() == 5));
    check("failed_memory", wait(20_000, &mut || !pci::retirement_pending() && free().abs_diff(before) < 64));
    line(format_args!("driver_vm_package free={} before={before}", free()));
    check("again", start(0, &good()) == Ok(()) && wait(60_000, &mut { used }) && now() == 4);
    pass
}

/// A start is so short that looking for it must not sleep.
#[cfg(feature = "test-cases")]
fn wait_short(done: &dyn Fn() -> bool) -> bool {
    let began = crate::arch::monotonic_ns();
    while crate::arch::monotonic_ns().saturating_sub(began) < 20_000_000_000 {
        if done() {
            return true;
        }
        crate::sched::yield_now();
    }
    false
}
