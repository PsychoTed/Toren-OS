// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system side: the guest's memory, the virtual machine and its one thread.
//!
//! The kernel starts it with:
//! * `vm-creator`: the right to create virtual machines;
//! * `linux` and `ramdisk`: the guest's kernel and its initial RAM disk, READ only;
//! * `firmware`, if the image has it: the files that Linux asks for when a card needs one, READ only;
//! * `net-link`, if Toren has a network service: the right to offer it a network card;
//! * `usb-link`, if the USB driver can have a device for the guest: the right to receive it;
//! * `wifi`, if somebody may name a Wi-Fi network: the right to receive it;
//! * `pci-device`, and `pci-device-2` to `-4`, for the network cards of the machine that can be lent to the guest (ADR-0067);
//! * `tfs-secrets`, if there is a file service: where it keeps the networks to remember (ADR-0048).
//!
//! Until a device or the name of a network comes, it only waits: a guest without work would take 64 MiB.
//!
//! What Linux prints goes to the hardware log (`log hw`, ADR-0046). Until that is on, the latest lines wait here, and
//! they come on the screen if the guest ends.
//!
//! With the argument `sound` it runs the sound guest instead (ADR-0071). `linux` and `ramdisk` are that one's, `pci-device` is the
//! sound controller, `sound-link` is the right to offer it to the sound service, and nothing else is given.
//!
//! With the argument `sound SECONDS[:PERIOD,PERIOD...][+THREADS]` the sound guest plays a tone for so long with each period instead. Then
//! `vm-host` says how late the guest was, and ends.
//!
//! With the argument `graphics MIB` it runs the graphics guest: `pci-device` is a graphics card, `graphics` is the right to receive the calls of the
//! programs that draw, and nothing else is given. What the guest says of itself comes on the screen. The guest may have so much
//! memory of its own, beside what it starts with.
//!
//! With the argument `check` it does not wait, and ends with 0 as soon as the guest's own program reports that it runs.

use crate::boot::{self, Layout};
use crate::console::{Held, Lines};
use crate::devices::{self, CARDS, Devices, GRAPHICS_CARDS, SOUND_CARDS};
use crate::firmware::Firmware;
use crate::growth::{self, Blocks};
use crate::memory::Memory;
use crate::net;
use crate::net_device::{Card, Link};
use crate::painter::Painter;
use crate::pci;
use crate::sound::{News, Plan, Player};
use crate::speaker::Speaker;
use crate::uplink::Uplink;
use crate::usb::Usb;
use crate::wifi::Wifi;
use core::fmt::Write;
use core::sync::atomic::{AtomicU8, Ordering};
use libtoren::startup::Startup;
use libtoren::vm::{Caller, Exit, Start, Vm};
use libtoren::{
    Deadline, Error, Handle, Notification, OwnedHandle, clock_get, debug_write, hwlog, mem_create,
    mem_map, mem_map_object, mem_unmap, pci_config_read, pci_config_write, pci_enable_bus_master,
    pci_irq_bind, thread_create, thread_exit, window,
};

const PAGE: u64 = 4096;
/// The guest's memory, in objects: the first MiB, and the rest above it or where the kernel says ([`boot::Layout`]).
const PARTS: &[u64] = &[boot::HIGH_MEMORY, SIZE - boot::HIGH_MEMORY];
const SIZE: u64 = 64 << 20;
/// A guest with more than one card (DOS-381). Each has room for hundreds of frames that come in, and Linux's drivers take it when the card starts: with two
/// of them nothing was left of 64 MiB, and the program that Wi-Fi needs was ended.
const PARTS_CARDS: &[u64] = &[boot::HIGH_MEMORY, 64 << 20, 31 << 20];
/// The graphics guest has Mesa and the firmware of its card in its RAM disk. No object is above 64 MiB, and each begins with a page of 2 MiB.
const GRAPHICS_PARTS: &[u64] = &[boot::HIGH_MEMORY, 64 << 20, 64 << 20, 63 << 20];
const PARTS_MAX: usize = 4;
/// What the kernel gives for a network card without an IOMMU, which has to be at the same address for the guest.
#[derive(Clone, Copy)]
struct OwnMemory {
    at: u64,
    size: u64,
    object: Handle,
}
const MEMORY_VA: u64 = 0x1000_0000;
/// The images. One that is too large meets what lies behind it, and then it is not mapped.
const LINUX_VA: u64 = 0x2000_0000;
const RAMDISK_VA: u64 = 0x2400_0000;
const FIRMWARE_VA: u64 = 0x3000_0000;
/// Our object of the network link and the service's.
const LINK_VA: [u64; 2] = [0x2800_0000, 0x2900_0000];
const BELL_STACK_VA: u64 = 0x2d00_0000;
const BELL_STACK: u64 = 4 * PAGE;
/// The kernel's 16 KiB are too few for the frames, the guest's lines and the remembered networks together: with the
/// graphics they take 65 KiB at most.
const STACK_VA: u64 = 0x2d40_0000;
const STACK: u64 = 32 * PAGE;
const BUSY_STACK_VA: u64 = 0x2d60_0000;
/// Of the programs that draw: a page for each, and the books.
const PAINTER_VA: [u64; 2] = [0x2d80_0000, 0x2e00_0000];
/// The graphics guest's own memory that comes and goes.
const GROWTH_VA: u64 = 0x10_0000_0000;
/// Memory that comes is used at once, three quarters of it only for what Linux can move away again. And the files that came
/// with it are in memory that another file system can be opened from.
const GRAPHICS_MEMORY: &str = "rootfstype=ramfs memhp_default_state=online memory_hotplug.online_policy=auto-movable memory_hotplug.auto_movable_ratio=300 ";
/// What Linux printed: all of its start, and some more.
const HELD_VA: u64 = 0x2d10_0000;
const HELD: u64 = 8 * PAGE;
/// `mem_map`: writable (docs/ABI.md).
pub const MAP_WRITE: u64 = 1;
/// The link is looked after at least this often: a service that was started again is found, and a new
/// attempt made after a failed one.
const LOOK_NS: u64 = 1_000_000_000;
/// Where the guest sees the registers of the first network card that it has, and how far on those of the next are.
const CARD: u64 = 0xe000_0000;
const CARD_SPACE: u64 = 0x0400_0000;
const _: () = assert!(CARD == devices::FREE);
/// A graphics card needs more: windows of 16, 256 and 32 MiB are usual, each at a multiple of its size.
const GRAPHICS_CARD: u64 = 0x8000_0000;
const CARD_NAMES: [&str; pci::CARDS] =
    ["pci-device", "pci-device-2", "pci-device-3", "pci-device-4"];
/// What the kernel signals when the first card has news. The next bits are the other cards'.
const CARD_NEWS: u64 = 1 << 40;
const ALL_NEWS: u64 = CARD_NEWS * ((1 << pci::CARDS) - 1);
/// The interrupts that Linux wants for them, or 0. The bell gives them to the guest without stopping it.
static CARD_VECTORS: [AtomicU8; pci::CARDS] = [const { AtomicU8::new(0) }; pci::CARDS];
/// What the guest's program prints when it runs (tools/driver-vm/init).
const STARTED: &str = "driver-vm: started";
/// What a line of the graphics guest begins with that the user sees.
const GRAPHICS_SAYS: &str = "graphics: ";

/// Text of bounded length, without a heap. What does not fit is an error for the writer.
struct Text<const N: usize> {
    bytes: [u8; N],
    length: usize,
}

impl<const N: usize> Text<N> {
    fn new(text: core::fmt::Arguments<'_>) -> Self {
        let mut out = Self {
            bytes: [0; N],
            length: 0,
        };
        let _ = out.write_fmt(text);
        out
    }

    fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

impl<const N: usize> Write for Text<N> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.length + text.len();
        self.bytes
            .get_mut(self.length..end)
            .ok_or(core::fmt::Error)?
            .copy_from_slice(text.as_bytes());
        self.length = end;
        Ok(())
    }
}

pub fn say(text: core::fmt::Arguments<'_>) {
    let _ = debug_write(Text::<256>::new(text).as_str());
}

/// The guest's memory, mapped here. The guest runs only inside `Vm::run`, on this program's only thread, so
/// nothing changes it during a copy.
struct Ram {
    base: *mut u8,
    layout: Layout,
    /// The blocks that have come, a bit for each ([`growth`]).
    blocks: [u64; growth::BLOCKS.div_ceil(64)],
}

impl Ram {
    /// Where `length` bytes at `address` are, if they are all inside.
    fn at(&self, address: u64, length: usize) -> Option<*mut u8> {
        if let Some(offset) = address.checked_sub(growth::START) {
            let last = offset.checked_add((length as u64).max(1) - 1)?;
            let mut blocks = offset / growth::BLOCK..=last / growth::BLOCK;
            return blocks
                .all(|block| self.has(block as usize))
                .then(|| (window(GROWTH_VA) + offset) as *mut u8);
        }
        self.layout
            .offset(address, length as u64)
            .map(|offset| self.base.wrapping_add(offset as usize))
    }

    fn has(&self, block: usize) -> bool {
        let word = self.blocks.get(block / 64);
        word.is_some_and(|word| word & 1 << (block % 64) != 0)
    }
}

/// The guest's memory, and the machine that can get more.
struct Growing<'a> {
    ram: &'a mut Ram,
    vm: &'a Vm,
}

impl Memory for Growing<'_> {
    fn read(&self, address: u64, data: &mut [u8]) -> bool {
        self.ram.read(address, data)
    }

    fn write(&mut self, address: u64, data: &[u8]) -> bool {
        self.ram.write(address, data)
    }
}

impl Blocks for Growing<'_> {
    fn has(&self, block: usize) -> bool {
        self.ram.has(block)
    }

    fn give(&mut self, block: usize) -> bool {
        let offset = block as u64 * growth::BLOCK;
        let here = window(GROWTH_VA) + offset;
        let new = || {
            let memory = mem_create(growth::BLOCK / PAGE)?;
            // SAFETY: the addresses are the block's, and it is not there.
            unsafe { mem_map_object(memory.handle(), here, true)? };
            self.vm.map(
                memory.handle(),
                growth::START + offset,
                growth::BLOCK / PAGE,
                true,
            )
        };
        if new().is_err() {
            // SAFETY: as above. What is not mapped is skipped.
            let _ = unsafe { mem_unmap(here, growth::BLOCK) };
            return false;
        }
        self.ram.blocks[block / 64] |= 1 << (block % 64);
        true
    }

    fn take(&mut self, block: usize) {
        self.ram.blocks[block / 64] &= !(1 << (block % 64));
        let offset = block as u64 * growth::BLOCK;
        // If a card does not let go of it, the guest has been stopped, which `Vm::run` says.
        let _ = self.vm.unmap(growth::START + offset);
        // SAFETY: only `Ram::at` leads there, and not any more.
        let _ = unsafe { mem_unmap(window(GROWTH_VA) + offset, growth::BLOCK) };
    }
}

impl Memory for Ram {
    fn read(&self, address: u64, data: &mut [u8]) -> bool {
        let Some(from) = self.at(address, data.len()) else {
            return false;
        };
        // SAFETY: `at` keeps to the mapping, `data` is not part of it, and the guest is not running.
        unsafe { from.copy_to_nonoverlapping(data.as_mut_ptr(), data.len()) };
        true
    }

    fn write(&mut self, address: u64, data: &[u8]) -> bool {
        let Some(to) = self.at(address, data.len()) else {
            return false;
        };
        // SAFETY: `at` keeps to the mapping, `data` is not part of it, and the guest is not running.
        unsafe { to.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
        true
    }
}

/// Toren's side of the guest's network card.
struct Network {
    link: Link,
    uplink: Uplink,
    frame: [u8; net::FRAME_MAX],
}

impl Network {
    fn new(service: Handle, wake: Notification) -> Self {
        Self {
            link: Link::new("vm-host", service, wake, LINK_VA),
            uplink: Uplink::default(),
            frame: [0; net::FRAME_MAX],
        }
    }

    /// Moves the frames that wait on either side.
    fn exchange(&mut self, card: &mut net::Net, ram: &mut Ram) -> Result<(), Error> {
        let real = self.uplink.address.map(|mac| Card {
            number: 0,
            mac,
            mtu: 1500,
            carrier: self.uplink.carrier,
        });
        if let Some(ring) = self.link.ring() {
            let mut broken = false;
            loop {
                // What there is no room for stays with the guest (DOS-346): the service signals when it has taken some. To lose it
                // here would make every connection slow, because TCP takes that for a crowded network.
                match ring.can_send() {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => {
                        broken = true;
                        break;
                    }
                }
                let Some(length) = card.sent(ram, &mut self.frame) else {
                    break;
                };
                broken |= ring.send(&self.frame[..length]).is_err();
            }
            if broken {
                self.link.break_off();
            }
        } else {
            while card.sent(ram, &mut self.frame).is_some() {}
        }
        let frame = &mut self.frame;
        // `LOOK_NS` is often enough for every time it asks for.
        let mut end = u64::MAX;
        self.link
            .service(real, clock_get()?, &mut end, say, |ring| {
                while let Some(length) = ring.receive(frame)? {
                    card.deliver(ram, &frame[..length]);
                }
                Ok(())
            });
        Ok(())
    }
}

/// Starts the thread that calls the guest back when somebody signals `wake`.
fn hang_bell(vm: &Vm, wake: Notification) -> Result<(), Error> {
    let stack = window(BELL_STACK_VA);
    let Caller(guest) = vm.caller();
    let handles = u64::from(guest.raw()) << 32 | u64::from(wake.0.raw());
    // SAFETY: nothing else in this program uses these addresses, and `bell_start` keeps to the convention of
    // a new thread.
    unsafe {
        mem_map(stack, BELL_STACK, MAP_WRITE)?;
        thread_create(bell_start as *const () as u64, stack + BELL_STACK, handles)?;
    }
    Ok(())
}

// Entered on a 16-aligned stack with no return address: align for the System V call.
core::arch::global_asm!(
    ".global vm_host_bell_start",
    "vm_host_bell_start:",
    "and rsp, -16",
    "call {main}",
    "ud2",
    main = sym bell,
);
unsafe extern "C" {
    #[link_name = "vm_host_bell_start"]
    fn bell_start();
}

// Counts for ever, and uses no stack.
core::arch::global_asm!(
    ".global vm_host_busy",
    "vm_host_busy:",
    "inc rax",
    "jmp vm_host_busy",
);
unsafe extern "C" {
    #[link_name = "vm_host_busy"]
    fn busy();
}

/// Keeps `threads` threads busy until the program ends: how late is the sound then?
fn load(threads: u32) -> Result<(), Error> {
    let stack = window(BUSY_STACK_VA);
    if threads > 0 {
        // SAFETY: nothing else in this program uses this page.
        unsafe { mem_map(stack, PAGE, MAP_WRITE)? };
    }
    for _ in 0..threads {
        // SAFETY: `busy` touches no memory, so the threads can have the same stack.
        unsafe { thread_create(busy as *const () as u64, stack + PAGE, 0)? };
    }
    Ok(())
}

/// The second thread: the guest runs until something happens, and the network service, the USB driver
/// and the shell only signal a notification.
extern "C" fn bell(handles: u64) -> ! {
    if let (Ok(guest), Ok(wake)) = (
        Handle::from_raw((handles >> 32) as u32),
        Handle::from_raw(handles as u32),
    ) {
        loop {
            let end = clock_get().unwrap_or(0).saturating_add(LOOK_NS);
            match Notification(wake).wait(Deadline::At(end)) {
                Ok(news) => {
                    for (slot, vector) in CARD_VECTORS.iter().enumerate() {
                        let vector = vector.load(Ordering::Relaxed);
                        if news & CARD_NEWS << slot != 0 && vector != 0 {
                            // The guest chose the vector. One that does not exist is its own loss.
                            let _ = Caller(guest).interrupt(vector);
                        }
                    }
                    if news & !ALL_NEWS == 0 {
                        continue;
                    }
                }
                Err(Error::TimedOut) => {}
                Err(_) => break,
            }
            if Caller(guest).call_back().is_err() {
                break;
            }
        }
    }
    thread_exit()
}

/// The first thread's stack. Answers its top.
pub extern "C" fn map_stack() -> u64 {
    let stack = window(STACK_VA);
    // SAFETY: nothing else in this program uses these addresses, and the page below them is not mapped.
    if unsafe { mem_map(stack, STACK, MAP_WRITE) }.is_err() {
        say(format_args!("vm-host: FAIL no memory for the stack\n"));
        libtoren::exit(1);
    }
    stack + STACK
}

pub fn run(start: Startup<'_>) -> u32 {
    let (Some(creator), Some(linux), Some(ramdisk)) = (
        start.capability("vm-creator"),
        start.capability("linux"),
        start.capability("ramdisk"),
    ) else {
        say(format_args!(
            "vm-host: FAIL missing vm-creator, linux or ramdisk\n"
        ));
        return 1;
    };
    let cards = CARD_NAMES.map(|name| start.capability(name));
    let outside = [
        "net-link",
        "usb-link",
        "wifi",
        "tfs-secrets",
        "firmware",
        "sound-link",
        "graphics",
    ]
    .map(|name| start.capability(name));
    let held = window(HELD_VA);
    // SAFETY: nothing else in this program uses these addresses.
    if let Err(error) = unsafe { mem_map(held, HELD, MAP_WRITE) } {
        say(format_args!("vm-host: FAIL {error:?}\n"));
        return 1;
    }
    // SAFETY: just mapped, zeroed and writable, for as long as the program lives, and used only through this.
    let mut held =
        Held::new(unsafe { core::slice::from_raw_parts_mut(held as *mut u8, HELD as usize) });
    // What the guest is for, and where a network card without an IOMMU needs its memory.
    let (purpose, at) = start
        .args()
        .split_once(" memory=")
        .unwrap_or((start.args(), ""));
    let (purpose, exposed) = match purpose.strip_suffix(" exposed") {
        Some(purpose) => (purpose, true),
        None => (purpose, false),
    };
    let own_memory = at.split_once('+').and_then(|(at, size)| {
        Some(OwnMemory {
            at: u64::from_str_radix(at, 16).ok()?,
            size: u64::from_str_radix(size, 16).ok()?,
            object: start.capability("guest-memory")?,
        })
    });
    // The kernel says so when the guest before this one has ended.
    if purpose == "again" {
        say(format_args!(
            "vm-host: started again. A Wi-Fi network that is not remembered has to be joined again\n"
        ));
    }
    match host(
        [creator, linux, ramdisk],
        cards,
        outside,
        own_memory,
        &mut held,
        purpose,
        exposed,
    ) {
        Ok(()) => 0,
        // No virtualization, or turned off in the firmware. Not a fault.
        Err(Failure::Create(Error::NotSupported)) => {
            say(format_args!(
                "vm-host: this machine has no virtualization, or it is turned off in the firmware setup\n"
            ));
            2
        }
        Err(error) => {
            held.take(|line| say(format_args!("linux: {line}\n")));
            say(format_args!("vm-host: FAIL {error:?}\n"));
            1
        }
    }
}

#[derive(Debug)]
#[allow(dead_code)] // read by `Debug`
enum Failure {
    System(Error),
    Create(Error),
    /// `vm_run`.
    Run(Error),
    /// What the guest's cards lead to, while it ran.
    Outside(Error),
    Load(boot::Error),
    Guest(Exit),
    /// Linux did not start the driver of the network card.
    NoCard,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::System(error)
    }
}

/// A boot file, with zeros up to the end of its last page.
fn image(handle: Handle, at: u64) -> Result<&'static [u8], Error> {
    let at = window(at);
    // SAFETY: only this image is mapped from `at` on, and the kernel maps nothing over what is there.
    let pages = unsafe { mem_map_object(handle, at, false)? };
    // SAFETY: just mapped, for as long as the program lives. The kernel made the object for us alone and gave
    // no right to write to it.
    Ok(unsafe { core::slice::from_raw_parts(at as *const u8, (pages * PAGE) as usize) })
}

fn host(
    [creator, linux, ramdisk]: [Handle; 3],
    cards: [Option<Handle>; pci::CARDS],
    [service, usb, wifi, secrets, firmware, speaker, programs]: [Option<Handle>; 7],
    own_memory: Option<OwnMemory>,
    held: &mut Held<'_>,
    args: &str,
    exposed: bool,
) -> Result<(), Failure> {
    let check = args == "check";
    // MiB that the graphics guest may have of its own, beside what it starts with.
    let most = args.strip_prefix("graphics ");
    let graphics = most.is_some();
    let most = most.map_or(Ok(0), str::parse::<u64>);
    let most = most.map_err(|_| Error::InvalidArgument)? << 20;
    let bell = Notification::create()?;
    let wake = Notification(bell.handle());
    let mut devices = Devices::new();
    let mut outside = Outside {
        network: service.map(|service| Network::new(service, wake)),
        usb: usb.map(|drivers| Usb::new(drivers, wake)).transpose()?,
        wifi: wifi
            .map(|clients| Wifi::new(clients, wake, secrets, args == "again", exposed))
            .transpose()?,
        firmware: Firmware::new(match firmware {
            Some(archive) => image(archive, FIRMWARE_VA)?,
            None => &[],
        }),
        speaker: speaker.map(|service| Speaker::new(service, wake, LINK_VA)),
        painter: programs
            .map(|programs| {
                Painter::new(
                    programs,
                    wake,
                    window(PAINTER_VA[1]),
                    window(PAINTER_VA[0]),
                    most,
                )
            })
            .transpose()?,
        sound: match args.strip_prefix("sound ") {
            Some(plan) => {
                let plan = Plan::parse(plan).ok_or(Error::InvalidArgument)?;
                load(plan.load)?;
                Some(Player::new(plan, clock_get()?))
            }
            None => None,
        },
        asked: None,
        done: false,
    };
    devices.firmware.connect(true);
    if !check && cards.iter().all(Option::is_none) {
        while !outside.needs_guest(&mut devices)? {
            let end = match &outside.wifi {
                // Nobody says when the disk is unlocked.
                Some(wifi) if wifi.waits_for_disk() => {
                    Deadline::At(clock_get()?.saturating_add(LOOK_NS))
                }
                _ => Deadline::Never,
            };
            match wake.wait(end) {
                Ok(_) | Err(Error::TimedOut) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    // Also when nobody asked, because there is a card to lend. From now on the guest says whether there is a Wi-Fi card.
    if let Some(wifi) = &mut outside.wifi {
        wifi.guest_starts();
    }

    let own_parts;
    let sizes = if graphics {
        GRAPHICS_PARTS
    } else if let Some(own) = &own_memory {
        own_parts = [boot::HIGH_MEMORY, own.size];
        &own_parts
    } else if cards.iter().flatten().count() > 1 {
        PARTS_CARDS
    } else {
        PARTS
    };
    let mut parts: [Option<OwnedHandle>; PARTS_MAX] = [const { None }; PARTS_MAX];
    let mut regions = [(creator, 0); PARTS_MAX];
    let mut at = 0;
    let layout = match own_memory {
        Some(OwnMemory { at, size, .. }) => Layout {
            high: at,
            end: at + size,
        },
        None => Layout::low(sizes.iter().sum()),
    };
    for (i, &size) in sizes.iter().enumerate() {
        let object = match own_memory {
            Some(OwnMemory { object, .. }) if i == 1 => object,
            _ => parts[i].insert(mem_create(size / PAGE)?).handle(),
        };
        let place = if i == 0 {
            0
        } else {
            layout.high - boot::HIGH_MEMORY + at
        };
        regions[i] = (object, place);
        // SAFETY: nothing else in this program uses the memory from `MEMORY_VA` to the images.
        unsafe { mem_map_object(object, window(MEMORY_VA + at), true)? };
        at += size;
    }
    let mut ram = Ram {
        base: window(MEMORY_VA) as *mut u8,
        layout,
        blocks: [0; growth::BLOCKS.div_ceil(64)],
    };
    let boot::Start {
        entry,
        page_tables,
        parameters,
    } = layout.start();
    let start = Start {
        entry,
        page_tables,
        argument: parameters,
    };
    let (vm, khz) = Vm::create(creator, &regions[..sizes.len()], start).map_err(Failure::Create)?;
    // `reboot=t`: a guest that crashes ends at once. Linux would else jump to a firmware that is not there, and go on for ever.
    // `earlycon` shows what goes wrong before Linux has its console. Without the clock's speed Linux measures it against a timer chip that is not there.
    // Atheros' older Wi-Fi cards use the old kind of interrupt if they are not told otherwise.
    let sound_guest = outside.sound.is_some() || outside.speaker.is_some();
    let command_line = Text::<512>::new(format_args!(
        "earlycon=uart8250,io,0x3f8 console=ttyS0 panic=-1 reboot=t tsc=reliable tsc_early_khz={khz} {}{}",
        if graphics {
            GRAPHICS_MEMORY
        } else if sound_guest {
            ""
        } else {
            "ath9k.use_msi=1 "
        },
        match (graphics, sound_guest) {
            (true, _) => GRAPHICS_CARDS,
            (_, true) => SOUND_CARDS,
            _ => CARDS,
        },
    ));
    boot::load(
        &mut ram,
        layout,
        image(linux, LINUX_VA)?,
        image(ramdisk, RAMDISK_VA)?,
        command_line.as_str().as_bytes(),
    )
    .map_err(Failure::Load)?;

    for (slot, card) in cards.iter().enumerate() {
        let Some(card) = *card else { continue };
        let at = if graphics {
            GRAPHICS_CARD
        } else {
            CARD + slot as u64 * CARD_SPACE
        };
        match lend(&vm, slot, card, at, wake) {
            Ok(card) => devices.pci.cards[slot] = Some(card),
            // It has nothing else to do.
            Err(error) if graphics => return Err(error.into()),
            Err(error) => say(format_args!(
                "vm-host: Linux does not get card {}: {error:?}\n",
                slot + 1
            )),
        }
    }
    let mut masters = [false; pci::CARDS];
    // It is said once: a guest can ask as often as it likes.
    let mut refused = false;

    let mut lines = Lines::new();
    let mut started = false;
    hang_bell(&vm, wake)?;
    let pause = Notification::create()?;
    let mut answer = 0;
    while !outside.done {
        match run_guest(&vm, answer, &pause).map_err(Failure::Run)? {
            Exit::PortRead { port, width } => answer = devices.port_read(port, width).into(),
            Exit::PortWrite { port, width, value } => {
                let effect = devices.port_write(port, width, value);
                pass_on(effect.passed, &cards, &mut refused);
                for (slot, state) in devices.pci.cards.iter().enumerate() {
                    let (Some(state), Some(handle)) = (state, cards[slot]) else {
                        continue;
                    };
                    CARD_VECTORS[slot].store(state.vector().unwrap_or(0), Ordering::Relaxed);
                    // Once on it stays on: the card reaches only the guest.
                    if state.bus_master() && !core::mem::replace(&mut masters[slot], true) {
                        pci_enable_bus_master(handle)?;
                    }
                }
                let mut called = false;
                if let Some(byte) = effect.printed {
                    lines.push(byte, |line| {
                        held.push(line);
                        if graphics && line.starts_with(GRAPHICS_SAYS) {
                            say(format_args!("vm-host: {line}\n"));
                        }
                        if line == STARTED {
                            started = true;
                            say(format_args!("vm-host: Linux has started\n"));
                        }
                        if let Some(network) = &mut outside.network {
                            called |= network.uplink.line(line);
                        }
                    });
                }
                if let Some(vector) = effect.vector {
                    // The guest chose the vector. One that does not exist is its own loss.
                    let _ = vm.interrupt(vector);
                }
                if called {
                    outside
                        .exchange(&vm, &mut devices, &mut ram)
                        .map_err(Failure::Outside)?;
                }
                if check && started {
                    return if devices.net.running() {
                        Ok(())
                    } else {
                        Err(Failure::NoCard)
                    };
                }
            }
            Exit::MemoryRead { address, width } => answer = devices.memory_read(address, width),
            Exit::MemoryWrite {
                address,
                width,
                value,
            } => {
                pass_on(
                    devices.pci.memory_write(address, width, value),
                    &cards,
                    &mut refused,
                );
                if devices.memory_write(address, width, value) {
                    outside
                        .exchange(&vm, &mut devices, &mut ram)
                        .map_err(Failure::Outside)?;
                } else {
                    interrupt(&vm, &devices);
                }
            }
            // At least every `LOOK_NS`.
            Exit::CalledBack => {
                hwlog::refresh(clock_get()?);
                if hwlog::is_on() {
                    held.take(|line| hwlog::write(format_args!("linux: {line}")));
                }
                outside
                    .exchange(&vm, &mut devices, &mut ram)
                    .map_err(Failure::Outside)?;
            }
            exit => return Err(Failure::Guest(exit)),
        }
    }
    Ok(())
}

/// The guest's CPU runs. The kernel needs a page to enter the guest. When the computer has none, nothing has happened yet, and the
/// network must not end because of it (DOS-343): the guest waits. Nobody signals `pause`.
fn run_guest(vm: &Vm, answer: u64, pause: &OwnedHandle) -> Result<Exit, Error> {
    const AGAIN_NS: u64 = 10_000_000;
    loop {
        match vm.run(answer) {
            Err(Error::NoMemory) => {
                let end = clock_get()?.saturating_add(AGAIN_NS);
                let _ = Notification(pause.handle()).wait(Deadline::At(end));
            }
            result => return result,
        }
    }
}

/// Writes to the real configuration of a card what has to reach it. `refused`: it has been said that one was not written.
fn pass_on(passed: Option<pci::Passed>, cards: &[Option<Handle>; pci::CARDS], refused: &mut bool) {
    if let Some(pci::Passed { slot, at, value }) = passed
        && let Some(card) = cards[slot]
        && let Err(error) = pci_config_write(card, at, value)
        && !core::mem::replace(refused, true)
    {
        say(format_args!(
            "vm-host: card {}: {value:#x} was not written to {at:#x}: {error:?}\n",
            slot + 1
        ));
    }
}

/// Gives the guest a network card, the sound controller or a graphics card, with its registers from `at` on.
fn lend(
    vm: &Vm,
    slot: usize,
    card: Handle,
    at: u64,
    wake: Notification,
) -> Result<pci::Card, Error> {
    let bars = vm.lend(card, at)?;
    // Windows that are too large for the place lie over the devices that are imitated.
    if at < devices::FIRST
        && bars
            .iter()
            .any(|[start, size]| start + size > devices::FIRST)
    {
        return Err(Error::NoMemory);
    }
    pci_irq_bind(card, wake, CARD_NEWS << slot)?;
    Ok(pci::Card::new(
        |at| pci_config_read(card, at).unwrap_or(u32::MAX),
        &bars,
    ))
}

/// Whom the guest's cards lead to.
struct Outside {
    network: Option<Network>,
    usb: Option<Usb>,
    wifi: Option<Wifi>,
    firmware: Firmware<'static>,
    speaker: Option<Speaker>,
    painter: Option<Painter>,
    /// The test with a tone.
    sound: Option<Player>,
    /// Since when the guest has more memory than it should.
    asked: Option<u64>,
    /// The guest has nothing more to do.
    done: bool,
}

impl Outside {
    /// Answers who calls before there is a guest. `true`: there is something for it to do.
    fn needs_guest(&mut self, devices: &mut Devices) -> Result<bool, Error> {
        let device = match &mut self.usb {
            Some(usb) => usb.offered(&mut devices.usb)?,
            None => false,
        };
        let network = match &mut self.wifi {
            Some(wifi) => wifi.wanted()?,
            None => false,
        };
        Ok(device || network)
    }

    /// Moves what waits, and tells the guest if a card has news.
    fn exchange(&mut self, vm: &Vm, devices: &mut Devices, ram: &mut Ram) -> Result<(), Error> {
        if let Some(speaker) = &mut self.speaker {
            speaker.exchange(&mut devices.sound, ram, clock_get()?)?;
            interrupt(vm, devices);
            return Ok(());
        }
        if let Some(painter) = &mut self.painter {
            let now = clock_get()?;
            painter.exchange(vm, &mut devices.graphics, ram, now)?;
            if let Some(blocks) = painter.blocks(now) {
                devices.growth.want(blocks);
            }
            devices.growth.answer(&mut Growing { ram, vm });
            // While programs draw they would lose their pictures. The kernel starts the guest again after such an end.
            if devices.growth.overdue(&mut self.asked, now) && !painter.in_use() {
                say(format_args!(
                    "vm-host: the graphics guest does not give its memory back\n"
                ));
                self.done = true;
            }
            interrupt(vm, devices);
            return Ok(());
        }
        if let Some(sound) = &mut self.sound {
            match sound.exchange(&mut devices.sound, ram, clock_get()?) {
                None => {}
                Some(News::Begins(format)) => say(format_args!(
                    "vm-host: plays in periods of {} frames\n",
                    format.period
                )),
                Some(News::Ended(format, r)) => say(format_args!(
                    "vm-host: sound in periods of {} frames: {} played, {} missed, {} starved; from interrupt to program: mean {} us, 99.9 % {}, worst {}\n",
                    format.period, r.played, r.missed, r.starved, r.mean, r.p999, r.worst
                )),
                Some(News::Failed(format, error)) => say(format_args!(
                    "vm-host: FAIL sound in periods of {} frames: error {error}\n",
                    format.period
                )),
                Some(News::Done) => {
                    say(format_args!("vm-host: the sound test has ended\n"));
                    self.done = true;
                }
            }
            interrupt(vm, devices);
            return Ok(());
        }
        match &mut self.network {
            Some(network) => network.exchange(&mut devices.net, ram)?,
            // Nobody is connected.
            None => while devices.net.sent(ram, &mut [0; net::FRAME_MAX]).is_some() {},
        }
        match &mut self.usb {
            Some(usb) => usb.exchange(&mut devices.usb, ram)?,
            None => devices.usb.control(ram),
        }
        match &mut self.wifi {
            Some(wifi) => {
                wifi.cable = self.network.as_ref().is_some_and(|n| n.uplink.cable());
                wifi.exchange(&mut devices.wifi, ram)?;
            }
            None => devices.wifi.control(ram),
        }
        self.firmware.exchange(&mut devices.firmware, ram);
        interrupt(vm, devices);
        Ok(())
    }
}

fn interrupt(vm: &Vm, devices: &Devices) {
    for vector in devices.interrupts() {
        // The guest chose the vector. One that does not exist is its own loss.
        let _ = vm.interrupt(vector);
    }
}
