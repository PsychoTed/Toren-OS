// SPDX-License-Identifier: MIT OR Apache-2.0
//! Starts `vm-host`, the program that runs the driver VM (docs/DRIVER_VM.md), when the boot medium has a
//! guest for it. The ordinary images have none yet.

use super::packages::Fetched;
use crate::arch::pci::{self, Purpose};
use crate::cap::{Endpoint, Object, Table, rights};
use crate::mm::PAGE_SIZE;
use crate::mm::memobj::MemObject;
use crate::mm::tryarc::TryArc;
use crate::programs::{BootModuleGrant, Grant, StartError, Target, Tries};
use crate::sync::Mutex;
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Boot modules. None is part of Toren (tools/driver-vm builds them).
const LINUX: &str = "driver-vm-linux";
const RAMDISK: &str = "driver-vm-ramdisk";
/// What Linux gives to the network cards that need it. A guest without it is an older one.
const FIRMWARE: &str = "driver-vm-firmware";
/// The guest for the built-in sound controller (ADR-0071): another Linux, without any network.
const SOUND_LINUX: &str = "driver-vm-sound-linux";
const SOUND_RAMDISK: &str = "driver-vm-sound-ramdisk";
/// The guest for a graphics card beside the one with Toren's picture. Its RAM disk has Mesa's driver and the card's firmware.
const GRAPHICS_LINUX: &str = "driver-vm-graphics-linux";
const GRAPHICS_RAMDISK: &str = "driver-vm-graphics-ramdisk";
const MAX_LINUX: usize = 32 << 20;
const MAX_RAMDISK: usize = 16 << 20;
/// As much as `vm-host` has room for.
const MAX_GRAPHICS_RAMDISK: usize = 64 << 20;
const MAX_FIRMWARE: usize = 48 << 20;

/// Where the USB drivers offer `vm-host` a device for the guest (user/usb-link.rs).
static USB_LINK: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
/// What the USB drivers' senders are made from, and those made so far, by the PCI address of the controller.
struct UsbSenders {
    holder: &'static Table,
    /// `SEND | GRANT | RECEIVE` in `holder`. Nobody receives with it.
    root: u32,
    made: Vec<((u16, u8, u8, u8), u32)>,
}
static USB_SENDERS: Mutex<Option<UsbSenders>> = Mutex::new(None);
/// Where the shell names the Wi-Fi network for the guest to join (user/wifi-protocol.rs).
static WIFI: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
/// The sound service's two ends (docs/SOUND.md): for programs, and for what has a sound controller. None without a
/// controller, and then there is no service either.
const SOUND_SERVICE: &str = "sound-service";
static SOUND: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
static SOUND_LINK: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);
/// Where programs that draw call `vm-host`. None before the graphics guest has started.
static GRAPHICS: Mutex<Option<TryArc<Endpoint>>> = Mutex::new(None);

fn grant(name: &'static str, at: &Mutex<Option<TryArc<Endpoint>>>, rights: u32) -> Option<Grant<'static>> {
    let mut endpoint = at.lock();
    if endpoint.is_none() {
        *endpoint = Endpoint::create();
    }
    let object = Object::Endpoint(endpoint.as_ref()?.clone());
    Some(Grant { name, object, rights, under: None, flags: 0 })
}

/// `None` without `vm-host`, a guest or virtualization: nobody would answer.
fn client_grant(name: &'static str, at: &Mutex<Option<TryArc<Endpoint>>>, rights: u32) -> Option<Grant<'static>> {
    guest()?;
    super::vm::supported()?;
    crate::programs::find_any("vm-host")?;
    grant(name, at, rights)
}

fn guest() -> Option<[BootModuleGrant<'static>; 2]> {
    files(LINUX, RAMDISK)
}

/// Does the system have this guest itself? Then no package takes its place.
pub(crate) fn is_built_in(guest: &str) -> bool {
    match guest {
        "graphics" => files(GRAPHICS_LINUX, GRAPHICS_RAMDISK),
        "sound" => files(SOUND_LINUX, SOUND_RAMDISK),
        _ => self::guest(),
    }
    .is_some()
}

fn files(linux: &'static str, ramdisk: &'static str) -> Option<[BootModuleGrant<'static>; 2]> {
    Some([
        BootModuleGrant::find(linux, "linux", MAX_LINUX)?,
        BootModuleGrant::find(ramdisk, "ramdisk", if ramdisk == GRAPHICS_RAMDISK { MAX_GRAPHICS_RAMDISK } else { MAX_RAMDISK })?,
    ])
}

/// For a USB driver: it may offer the guest a device. `None` without a guest, and the driver uses all it can itself.
/// A driver that is started again for the same controller gets the same sender, with the same badge: that is how
/// `vm-host` knows that its device replaces the old one (DOS-255).
pub(crate) fn usb_driver_grant(controller: (u16, u8, u8, u8)) -> Option<Grant<'static>> {
    // It sends its shared memory and its notification along.
    const RIGHTS: u32 = rights::SEND | rights::GRANT;
    let grant = client_grant("usb-link", &USB_LINK, RIGHTS)?;
    let mut senders = USB_SENDERS.lock();
    if senders.is_none() {
        let holder = Table::with_owner(0).ok()?;
        let root = holder.insert_root(grant.object.clone(), RIGHTS | rights::RECEIVE, 0).ok()?;
        // Lives as long as the kernel, like the endpoint.
        *senders = Some(UsbSenders { holder: Box::leak(Box::new(holder)), root, made: Vec::new() });
    }
    let UsbSenders { holder, root, made } = senders.as_mut()?;
    let sender = match made.iter().find(|(known, _)| *known == controller) {
        Some(&(_, sender)) => sender,
        None => {
            // From 1: a badge is not 0.
            let sender = holder.mint_badge(*root, RIGHTS, 0, made.len() as u64 + 1).ok()?;
            made.push((controller, sender));
            sender
        }
    };
    Some(Grant { under: Some((*holder, sender)), ..grant })
}

/// For the shell and the desktop's compositor: they may name a Wi-Fi network and ask what became of it.
pub(crate) fn wifi_grant() -> Option<Grant<'static>> {
    client_grant("wifi", &WIFI, rights::SEND)
}

/// For the installer: a network card that the guest will have is less protected than it should be. `true`: it reaches all memory.
pub(crate) fn exposed_card() -> Option<bool> {
    // The installer's own boot has no guest: it is in the image that it writes.
    super::vm::supported()?;
    pci::exposed_card()
}

/// How often in a row a guest is started again at once after it has ended.
pub(super) const MAX_RESTARTS: u32 = 3;

/// The ordinary boot.
pub(crate) fn start_at_boot() {
    if guest().is_some() && super::vm::supported().is_none() {
        crate::println!("Driver VM: this machine has no virtualization, or it is turned off in the firmware setup");
        return;
    }
    let only = only_shielded();
    match start("") {
        Some(Ok(process)) => {
            crate::println!("Driver VM: started as process {}", process.id);
            if let Err(error) = crate::sched::spawn("vm-restart", move || watch(process, only)) {
                crate::println!("Driver VM: it will not be started again if it ends: {error:?}");
            }
        }
        Some(Err(error)) => crate::println!("Driver VM: not started: {error:?}"),
        None => {}
    }
}

/// The guest with the network cards, while the user may change which cards it gets.
struct NetworkGuest {
    /// `None` from its end until the next one has its cards and runs.
    process: Option<Arc<crate::process::Process>>,
    /// [`watch`] starts the next one.
    kept: bool,
    /// It was ended for another choice of cards, which does not count as a failure.
    restart: bool,
}
static NETWORK_GUEST: Mutex<NetworkGuest> = Mutex::new(NetworkGuest { process: None, kept: false, restart: false });

fn only_shielded() -> bool {
    pci::ONLY_SHIELDED.load(core::sync::atomic::Ordering::Relaxed)
}

/// Does the guest have a card that it should not have, or lack one that it may have now?
fn wrong_cards() -> bool {
    let cards = pci::network_cards();
    if only_shielded() { cards.exposed } else { cards.left_out }
}

/// The user's choice of network cards (`protection_set`), now and for every later guest. When it means another set of cards, the
/// guest ends, and the next one starts as soon as the old cards have been reset. That is not waited for: [`cards_now`] tells.
/// `false`: nobody starts a guest any more, so the choice does not hold before Toren starts again.
pub(crate) fn set_only_shielded(only: bool) -> bool {
    let old = {
        let mut guest = NETWORK_GUEST.lock();
        pci::ONLY_SHIELDED.store(only, core::sync::atomic::Ordering::Relaxed);
        if !wrong_cards() {
            return true;
        }
        if !guest.kept {
            return false;
        }
        guest.restart = guest.process.is_some();
        guest.process.take()
    };
    // Without one, the next is on its way: `runs` looks at what it got.
    if let Some(old) = old {
        crate::println!("Driver VM: other network cards are chosen");
        old.kill();
    }
    true
}

/// For `sys_info`: 0 no guest can have network cards here, 1 it gets all, 2 only shielded ones, 3 it is being started. And whether
/// the other choice would start it again.
pub(crate) fn cards_now() -> (u32, bool) {
    if guest().is_none() || super::vm::supported().is_none() {
        return (0, false);
    }
    let (starting, kept) = {
        let guest = NETWORK_GUEST.lock();
        (guest.kept && guest.process.is_none(), guest.kept)
    };
    let cards = pci::network_cards();
    let shielded = if only_shielded() { !cards.exposed } else { cards.left_out };
    let state = if starting { 3 } else { 1 + u32::from(shielded) };
    (state, kept && (cards.exposed || cards.left_out))
}

/// Ends `vm-host`. `false`: none runs.
#[cfg(feature = "test-cases")]
pub(crate) fn kill() -> bool {
    let process = NETWORK_GUEST.lock().process.clone();
    process.is_some_and(|process| {
        process.kill();
        true
    })
}

/// Starts `vm-host` again when it ends, whatever the reason: Linux is not trusted to stay up. The drivers see that the
/// old one is gone and offer their devices to the new one.
fn watch(process: Arc<crate::process::Process>, only: bool) {
    NETWORK_GUEST.lock().kept = true;
    runs(&process, only);
    let meant = |_| core::mem::take(&mut NETWORK_GUEST.lock().restart);
    crate::programs::keep_running("Driver VM:", "no Wi-Fi or other network through it until Toren restarts", Tries::Always(MAX_RESTARTS), &meant, process, &|| {
        {
            let mut guest = NETWORK_GUEST.lock();
            // The next one needs its memory.
            guest.process = None;
            guest.restart = false;
        }
        wait_for_cards();
        let only = only_shielded();
        start("again").unwrap_or(Err(StartError::NoMemory)).inspect(|process| runs(process, only))
    });
    NETWORK_GUEST.lock().kept = false;
    give_up();
}

/// The guest has its cards. `only`: as chosen when it was started. If that has changed since, it ends at once.
fn runs(process: &Arc<crate::process::Process>, only: bool) {
    let late = {
        let mut guest = NETWORK_GUEST.lock();
        let late = only != only_shielded() && wrong_cards();
        guest.restart = late;
        guest.process = (!late).then(|| process.clone());
        late
    };
    if late {
        process.kill();
    }
}

/// A card that a guest had is reset first, and then the next guest can have it. That takes at most some seconds.
pub(super) fn wait_for_cards() {
    for _ in 0..200 {
        if !crate::arch::pci::retirement_pending() {
            break;
        }
        crate::sched::sleep_ms(50);
    }
}

/// Calls fail at once instead of waiting for nobody.
fn give_up() {
    for endpoint in [&USB_LINK, &WIFI] {
        if let Some(endpoint) = endpoint.lock().as_ref() {
            crate::ipc::close(endpoint);
        }
    }
}

/// `None` without the program or a guest.
fn start(args: &str) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    let Some(Target::Module(program)) = crate::programs::find_any("vm-host") else { return None };
    let mut files = Vec::from(guest()?);
    files.extend(BootModuleGrant::find(FIRMWARE, "firmware", MAX_FIRMWARE).and_then(BootModuleGrant::in_place));
    let mut grants = alloc::vec::Vec::from([creator()]);
    // The guest's network card becomes Toren's.
    grants.extend(crate::net::driver_grant(crate::net::Driver::VmHost));
    grants.extend(grant("usb-link", &USB_LINK, rights::RECEIVE));
    grants.extend(grant("wifi", &WIFI, rights::RECEIVE));
    // Where it keeps the networks that the user wants remembered (ADR-0048).
    grants.extend(crate::fs::secrets_grant().ok());
    let mut cards = cards(Purpose::Network, None);
    let mut place = None;
    if cards.iter().any(|(address, ..)| unshielded(*address)) {
        place = own_memory(cards.len());
        if place.is_none() {
            for (address, device, _, root) in cards.extract_if(.., |(address, ..)| unshielded(*address)) {
                crate::println!("Driver VM: no memory in one piece for a network card without an IOMMU");
                pci::cancel_assignment(&device, root);
                pci::note_driver(address, pci::DriverNote::NotLent(pci::NotLent::NoMemory, None, None));
            }
        }
    }
    let mut arguments = alloc::string::String::from(args);
    // For the desktop, which tells the user.
    if cards.iter().any(|(address, ..)| pci::exposure(*address).is_some()) {
        arguments.push_str(" exposed");
    }
    if let Some((phys, memory)) = place {
        use core::fmt::Write;
        let _ = write!(arguments, " memory={phys:x}+{:x}", memory.pages() * PAGE_SIZE);
        grants.push(Grant { name: "guest-memory", object: Object::Memory(memory), rights: rights::READ | rights::WRITE | rights::MAP, under: None, flags: 0 });
    }
    Some(start_with(program, &arguments, grants, &files, cards))
}

/// The boot option `sound-tone`.
#[inline(never)]
pub(crate) fn play_tone(plan: &str) {
    match start_sound(plan, None) {
        Some(Ok(process)) => crate::println!("Sound: a tone, by the guest of process {}", process.id),
        Some(Err(error)) => crate::println!("Sound: not started: {error:?}"),
        None => crate::println!("Sound: no guest for it in this image, or no sound controller that can be lent"),
    }
}

/// The sound service, and the guest that plays what it mixes. Both start again when they end.
pub(crate) fn start_sound_at_boot() {
    let Some(Target::Module(service)) = crate::programs::find_any(SOUND_SERVICE) else { return };
    let guest = match start_sound("", None) {
        Some(Ok(guest)) => guest,
        Some(Err(error)) => return crate::println!("Sound: not started: {error:?}"),
        None => return,
    };
    let start = move || {
        let ends = [("sound", &SOUND), ("sound-link", &SOUND_LINK)].map(|(name, at)| grant(name, at, rights::RECEIVE));
        let [Some(programs), Some(drivers)] = ends else { return Err(StartError::NoMemory) };
        let mut grants = Vec::from([programs, drivers]);
        // The volume of the last time.
        grants.extend(crate::settings::read_grant());
        // Started again it knows nothing of what the user has changed for the apps before, so it gives them nothing.
        let apps = SOUND_APPS.lock().as_ref().map_or(0, |(.., count)| *count);
        let process = crate::programs::start_module(service, &alloc::format!("apps={apps}"), &grants)?;
        crate::sched::make_urgent(&process);
        Ok(process)
    };
    const LOSS: &str = "no sound until restart";
    let service = match start() {
        Ok(service) => service,
        Err(error) => return crate::println!("Sound: service not started: {error:?}"),
    };
    let watched = crate::sched::spawn("sound-restart", move || {
        crate::programs::keep_running("Sound: the service", LOSS, Tries::UpTo(MAX_RESTARTS), &|_| false, service, &start);
        // Calls fail at once instead of waiting for nobody.
        for endpoint in [&SOUND, &SOUND_LINK] {
            endpoint.lock().as_ref().inspect(|endpoint| crate::ipc::close(endpoint));
        }
    })
    .and_then(|_| {
        crate::sched::spawn("sound-guest", move || {
            crate::programs::keep_running("Sound: the guest", LOSS, Tries::UpTo(MAX_RESTARTS), &|_| false, guest, &|| {
                wait_for_cards();
                start_sound("", None).unwrap_or(Err(StartError::NoMemory))
            });
        })
    });
    if let Err(error) = watched {
        crate::println!("Sound: it will not be started again if it ends: {error:?}");
    }
}

/// Is there a guest that can have a graphics card? Then the card's other functions are not used for anything else.
pub(crate) fn lends_graphics() -> bool {
    files(GRAPHICS_LINUX, GRAPHICS_RAMDISK).is_some() && super::vm::supported().is_some()
}

/// The files of a guest: those of the system, or of a package, which are among its other grants then.
fn files_of(linux: &'static str, ramdisk: &'static str, fetched: Option<&Fetched>, grants: &mut Vec<Grant<'static>>) -> Option<Vec<BootModuleGrant<'static>>> {
    match fetched {
        None => Some(Vec::from(files(linux, ramdisk)?)),
        Some(fetched) => {
            grants.extend(fetched.files.iter().cloned());
            Some(Vec::new())
        }
    }
}

/// The guest of a driver package, with files that were checked. `None` without a card that can be lent now.
pub(super) fn start_package(purpose: Purpose, fetched: &Fetched) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    match purpose {
        Purpose::Graphics => start_graphics(Some(fetched)),
        // It plays a tone: the sound service only starts with the guest of the system.
        #[cfg(feature = "test-cases")]
        Purpose::Sound => start_sound("600", Some(fetched)),
        _ => None,
    }
}

/// The graphics guest: it gets the first card that can be lent, and the calls of the programs that draw.
fn start_graphics(fetched: Option<&Fetched>) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    let Some(Target::Module(program)) = crate::programs::find_any("vm-host") else { return None };
    let mut grants = Vec::from([creator()]);
    let files = files_of(GRAPHICS_LINUX, GRAPHICS_RAMDISK, fetched, &mut grants)?;
    // It makes a capability for each program that a program asks for, and hands it out.
    let own = grant("graphics", &GRAPHICS, rights::RECEIVE | rights::SEND | rights::GRANT)?;
    grants.push(Grant { flags: crate::cap::flags::TRANSFERABLE, ..own });
    let card = cards(Purpose::Graphics, fetched.map(|fetched| fetched.index)).into_iter().next()?;
    // Its drivers get no more than half of the computer's memory for themselves. What programs draw with is theirs, and not in this.
    let most = (crate::mm::frame::stats().0 * PAGE_SIZE / 2) >> 20;
    Some(start_with(program, &alloc::format!("graphics {most}"), grants, &files, Vec::from([card])))
}

/// The graphics guest of the system. It starts again when it ends.
pub(crate) fn start_graphics_at_boot() {
    if !lends_graphics() && super::packages::may_draw() {
        // The programs that start before the package have the way to it. Until then, and after it has failed, their calls fail at once.
        let _ = grant("graphics", &GRAPHICS, rights::SEND);
    }
    let guest = match start_graphics(None) {
        Some(Ok(guest)) => guest,
        Some(Err(error)) => return crate::println!("Graphics: not started: {error:?}"),
        None if lends_graphics() => return crate::println!("Graphics: no card beside the one with this picture can be lent"),
        None => return,
    };
    crate::println!("Graphics: started as process {}", guest.id);
    let runs = super::packages::graphics_runs();
    let watched = crate::sched::spawn("graphics-guest", move || {
        // It ends so when Linux does not give memory back that nobody draws with any more.
        let meant = |status| status == crate::process::ExitStatus::Exited(0);
        crate::programs::keep_running("Graphics: the guest", "no graphics card until restart", Tries::UpTo(MAX_RESTARTS), &meant, guest, &|| {
            wait_for_cards();
            start_graphics(None).unwrap_or(Err(StartError::NoMemory))
        });
        // Calls fail at once, since nobody can receive them, until a package has a guest for them.
        drop(runs);
    });
    if let Err(error) = watched {
        crate::println!("Graphics: it will not be started again if it ends: {error:?}");
    }
}

/// For the shell and the desktop: they may play, and set the volume. `None` without a sound service.
pub(crate) fn sound_grant() -> Option<Grant<'static>> {
    SOUND.lock().as_ref()?;
    grant("sound", &SOUND, SOUND_RIGHTS)
}

/// For the shell, which gives a program that draws a sender of its own (user/graphics-protocol.rs). `None` without a graphics guest.
pub(crate) fn graphics_grant() -> Option<Grant<'static>> {
    GRAPHICS.lock().as_ref()?;
    grant("graphics", &GRAPHICS, rights::SEND | rights::GRANT)
}

/// A program sends its shared memory and its notification along.
const SOUND_RIGHTS: u32 = rights::SEND | rights::GRANT;
/// What the apps' senders are made from, and how many there have been.
static SOUND_APPS: Mutex<Option<(&'static Table, u32, u64)>> = Mutex::new(None);

/// For an app whose manifest asks for `sound`: it may play, and not set the volume. Its badge has a number of its own from
/// bit 8 on, so the service counts its streams apart.
pub(crate) fn app_sound() -> Option<crate::net::AppSender> {
    /// `rights::PLAY` in user/sound-protocol.rs.
    const PLAY: u64 = 1;
    let service = SOUND.lock().as_ref()?.clone();
    let mut apps = SOUND_APPS.lock();
    if apps.is_none() {
        let holder = Table::with_owner(0).ok()?;
        let root = holder.insert_root(Object::Endpoint(service.clone()), SOUND_RIGHTS | rights::RECEIVE, 0).ok()?;
        // Lives as long as the kernel, like the endpoint.
        *apps = Some((Box::leak(Box::new(holder)), root, 0));
    }
    let (holder, root, count) = apps.as_mut()?;
    *count += 1;
    let badge = *count << 8 | PLAY;
    let send = holder.mint_badge(*root, SOUND_RIGHTS, 0, badge).ok()?;
    Some(crate::net::AppSender { name: "sound", service, rights: SOUND_RIGHTS, holder, send, badge })
}

/// The sound guest: it gets the first sound controller that can be lent, and nothing else but the way to the sound service.
/// With a `plan` it plays a tone by it instead (user/vm-host/src/sound.rs). `None` without the program, the guest or a
/// controller.
fn start_sound(plan: &str, fetched: Option<&Fetched>) -> Option<Result<Arc<crate::process::Process>, StartError>> {
    let Some(Target::Module(program)) = crate::programs::find_any("vm-host") else { return None };
    let mut grants = Vec::from([creator()]);
    let files = files_of(SOUND_LINUX, SOUND_RAMDISK, fetched, &mut grants)?;
    let card = cards(Purpose::Sound, fetched.map(|fetched| fetched.index)).into_iter().next()?;
    let mut arguments = alloc::string::String::from("sound");
    if plan.is_empty() {
        grants.extend(grant("sound-link", &SOUND_LINK, rights::SEND | rights::GRANT));
    } else {
        arguments.push(' ');
        arguments.push_str(plan);
    }
    let started = start_with(program, &arguments, grants, &files, Vec::from([card]));
    if let Ok(process) = &started {
        crate::sched::make_urgent(process);
    }
    Some(started)
}

fn creator() -> Grant<'static> {
    Grant { name: "vm-creator", object: Object::VmCreator, rights: rights::SEND, under: None, flags: 0 }
}

/// Starts `vm-host` with the cards, or gives them back.
fn start_with(
    program: &'static crate::limine::Module, arguments: &str, mut grants: Vec<Grant<'static>>,
    files: &[BootModuleGrant<'static>], cards: Vec<Assigned>,
) -> Result<Arc<crate::process::Process>, StartError> {
    grants.extend(cards.iter().zip(CARD_NAMES).map(|((_, device, table, root), name)| Grant {
        name,
        object: Object::PciDevice(device.clone()),
        rights: device.driver_rights(),
        under: Some((*table, *root)),
        flags: 0,
    }));
    let result = crate::programs::start_module_with_boot_modules(program, arguments, &grants, files);
    if result.is_err() {
        for (address, device, _, root) in cards {
            crate::arch::pci::cancel_assignment(&device, root);
            crate::arch::pci::note_driver(address, crate::arch::pci::DriverNote::StartFailed);
        }
    }
    result
}

/// The guest's memory with one card and with more (`PARTS_CARDS` in `vm-host`), and as far up as it may be: what `vm-host` imitates is above it.
const OWN_MEMORY: [u64; 2] = [64 << 20, 96 << 20];
const OWN_MEMORY_END: u64 = 0xd000_0000;

/// Does the card use real addresses?
fn unshielded(card: (u16, u8, u8, u8)) -> bool {
    pci::exposure(card).is_some_and(|(why, _)| why.reaches_all())
}

/// Memory in one piece that the guest sees at its real address, so that a card without an IOMMU uses the right one. It is
/// never given back, because nothing can confirm that such a card has let go of it. The next guest gets it, wiped, unless
/// a card may still have it. `None` then, or when there is none. Its size is that of the first time, since it is kept.
fn own_memory(cards: usize) -> Option<(u64, TryArc<MemObject>)> {
    static MEMORY: Mutex<Option<(u64, TryArc<MemObject>)>> = Mutex::new(None);
    if crate::arch::pci_dma::any_lent_directly() {
        return None;
    }
    let mut memory = MEMORY.lock();
    if memory.is_none() {
        let size = OWN_MEMORY[usize::from(cards > 1)];
        let phys = crate::mm::frame::set_aside(size / PAGE_SIZE, OWN_MEMORY_END)?;
        crate::println!("Driver VM: {} MiB at {phys:#x} set aside for a network card without an IOMMU", size >> 20);
        *memory = Some((phys, MemObject::set_aside(phys, size / PAGE_SIZE)?));
    }
    let (phys, object) = memory.as_ref()?;
    // SAFETY: the memory is this function's own. No guest or card has it any more, and the last program that did has ended.
    unsafe { core::ptr::write_bytes(crate::mm::phys_to_virt(*phys), 0, (object.pages() * PAGE_SIZE) as usize) };
    Some((*phys, object.clone()))
}

type Assigned = ((u16, u8, u8, u8), TryArc<crate::arch::pci::Device>, &'static Table, u32);

/// What `vm-host` calls the cards that it gets. No more than a guest can have.
const CARD_NAMES: [&str; 4] = ["pci-device", "pci-device-2", "pci-device-3", "pci-device-4"];

/// The network cards that can be lent to the guest (ADR-0067), or the one sound controller or graphics card. The log says why another cannot.
fn cards(purpose: Purpose, package: Option<u8>) -> alloc::vec::Vec<Assigned> {
    if super::vm::supported().is_none() {
        return alloc::vec::Vec::new();
    }
    let (what, most) = match purpose {
        Purpose::Network => ("network card", CARD_NAMES.len()),
        Purpose::Sound => ("sound controller", 1),
        Purpose::Graphics => ("graphics card", 1),
    };
    crate::arch::pci::cards_for_guests(purpose, package).into_iter().filter_map(|address| {
        let (device, table, root) = crate::arch::pci::assign(address).ok()?;
        let (s, b, d, f) = address;
        match pci::exposure(address) {
            None => crate::println!("Driver VM: gets the {what} {s:04x}:{b:02x}:{d:02x}.{f}"),
            Some((why, _)) => crate::println!("Driver VM: gets the {what} {s:04x}:{b:02x}:{d:02x}.{f}, less protected: {}", why.text()),
        }
        Some((address, device, table, root))
    }).take(most).collect()
}

#[cfg(feature = "test-cases")]
fn wait_until(ms: u64, done: impl Fn() -> bool) -> bool {
    (0..ms / 50).any(|_| {
        crate::sched::sleep_ms(50);
        done()
    })
}

/// The case `driver_vm_refused`: no guest gets the network card, and the reason is noted for `hwinfo`. With a USB controller
/// that the card can reach, whichever of the two is in use keeps the other from being given out. On a machine with the guest for
/// sound, it is the sound controller that nobody gets.
#[cfg(feature = "test-cases")]
pub(crate) fn test_refused() -> bool {
    let sound = files(SOUND_LINUX, SOUND_RAMDISK).is_some();
    let mut ok = true;
    let mut held = None;
    if let Some(usb) = pci::usb_controller() {
        let Some((_, card, _, root)) = cards(Purpose::Network, None).pop() else { return false };
        let refused = matches!(pci::claim(usb), Err(pci::ClaimError::Unusable));
        pci::cancel_assignment(&card, root);
        drop(card);
        let back = wait_until(10_000, || !pci::retirement_pending());
        held = pci::claim(usb).ok();
        ok = refused && back && held.is_some();
        crate::test::line(format_args!("driver_vm_refused other_way={refused} back={back} usb={}", held.is_some()));
    }
    let none = cards(if sound { Purpose::Sound } else { Purpose::Network }, None).is_empty();
    let why = pci::refusal();
    drop(held);
    crate::test::line(format_args!("driver_vm_refused none={none} why={why:?}"));
    // tests/run.sh knows which reason it has to be.
    ok && none
}

/// The case `driver_vm_lend`: `vm-host` is killed while Linux uses the network card, and the next guest gets the card.
/// All memory comes back. A card that its port resets does it twice more with a port that has no effect. On a machine with a
/// sound controller and the guest for it, that is lent instead.
#[cfg(feature = "test-cases")]
pub(crate) fn test_lend() -> bool {
    use crate::process::ExitStatus;
    let mut before: Option<(usize, u64)> = None;
    let sound = files(SOUND_LINUX, SOUND_RAMDISK).is_some();
    // The device beside the card, if there is one, is in use all the while.
    let beside = pci::usb_controller().map(pci::claim);
    if matches!(beside, Some(Err(_))) {
        return false;
    }
    for round in 0..6 {
        if round == 4 && (sound || !crate::arch::pci::make_cards_deaf()) {
            break;
        }
        let Some(Ok(process)) = (if sound { start_sound("600", None) } else { start("") }) else { return false };
        // Linux turns the card's accesses on when its driver has it, and a second later it has sent something. Sound takes
        // a little longer.
        let used = wait_until(60_000, || crate::arch::pci::lent_card_runs());
        crate::sched::sleep_ms(if sound { 3_000 } else { 1_000 });
        process.kill();
        let status = process.wait(5_000);
        drop(process);
        let gone = wait_until(10_000, || !crate::arch::pci::retirement_pending());
        // The first round starts threads that stay.
        let threads_gone = match before {
            Some((threads, _)) => crate::sched::wait_threads(threads, 3_000),
            None => {
                crate::sched::sleep_ms(1_000);
                crate::sched::reap();
                true
            }
        };
        let threads = crate::sched::list().len();
        let free = crate::mm::frame::stats().1;
        let orphans = crate::arch::pci_dma::orphan_pages();
        let ok = used && gone && threads_gone && status == Some(ExitStatus::Killed) && orphans == 0
            // The first round warms up the heap and the page tables.
            && (round < 2 || before == Some((threads, free)));
        crate::test::line(format_args!(
            "driver_vm_lend round={round} used={used} status={status:?} gone={gone} threads={threads}/{threads_gone} free={free} orphans={orphans} only_stopped={}",
            crate::arch::pci::cards_only_stopped()
        ));
        if !ok {
            return false;
        }
        before = Some((threads, free));
    }
    true
}

/// The case `driver_vm_cards`: the user chooses only shielded network cards, and all of them again, more often than a guest is started
/// again after failures. Where the card is shielded, no choice ends the guest.
#[cfg(feature = "test-cases")]
pub(crate) fn test_cards() -> bool {
    start_at_boot();
    let runs = || pci::lent_card_runs();
    let id = || NETWORK_GUEST.lock().process.as_ref().map(|process| process.id);
    let started = wait_until(60_000, || runs() && cards_now().0 == 1);
    let exposed = pci::network_cards().exposed;
    crate::test::line(format_args!("driver_vm_cards started={started} now={:?} exposed={exposed}", cards_now()));
    if !started || cards_now() != (1, exposed) {
        return false;
    }
    let first = id();
    for round in 0..=MAX_RESTARTS + 3 {
        let only = round % 2 == 0;
        // The last time the user changes their mind before the guest is there.
        let back = round == MAX_RESTARTS + 3;
        let mut taken = set_only_shielded(only);
        if back {
            taken &= set_only_shielded(false);
        }
        let only = only && !back;
        let state = if only { 2 } else { 1 };
        let done = wait_until(60_000, || cards_now() == (state, exposed) && runs() == !(only && exposed));
        // Only another set of cards needs another guest.
        let same = id() == first;
        crate::test::line(format_args!("driver_vm_cards round={round} only={only} taken={taken} done={done} now={:?} same={same}", cards_now()));
        if !taken || !done || same == exposed {
            return false;
        }
    }
    // The user's changes were no failures: it still starts again after one.
    let before = id();
    let again = kill() && wait_until(60_000, || id().is_some_and(|id| Some(id) != before) && runs());
    crate::test::line(format_args!("driver_vm_cards again={again}"));
    again
}

/// The case `driver_vm`: Linux boots until its first program says that it runs.
pub(crate) fn test() -> bool {
    use crate::process::ExitStatus;
    let start_ms = crate::time::ticks();
    let status = match start("check") {
        Some(Ok(process)) => process.wait(120_000),
        other => {
            crate::test::line(format_args!("driver_vm start={:?}", other.map(|result| result.err())));
            return false;
        }
    };
    crate::test::line(format_args!("driver_vm status={status:?} ticks={}", crate::time::ticks() - start_ms));
    status == Some(ExitStatus::Exited(0))
}
