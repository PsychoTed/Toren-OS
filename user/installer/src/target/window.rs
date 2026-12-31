// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installer behind a window (`apps/install-toren`, docs/INSTALLER.md, "The window"): it answers what the window asks
//! (`toren-setup`), and does what the person has confirmed there. The rules are those of the text installer: the
//! same checks, the same code, and the same order of writing.
//!
//! One thread answers. An installation runs on another, and goes on if the window is closed.

use super::partitions::{Step, carry_out, unfit};
use super::*;
use crate::blockproto::{ERR_DENIED, TABLE_GPT, TABLE_NONE};
use crate::commands::Contents;
use crate::lock::Lock;
use crate::protocol::{MKDIR, WRITE};
use crate::wifi;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use fat_format::Kind;
use libtoren::{Deadline, Error, Message, Notification, PowerAction};
use toren_setup::{
    BROWSER, Card, Change, Computer, Disk as Shown, Format, GAMES, Order, PARTS_MAX, Part, Phase,
    Refusal, Request, Secrets as NewSecrets, State, Use,
};
use zeroize::Zeroizing;

/// The endpoint that the kernel gives, when it starts the installer for the window.
pub const CAP: &str = "setup";
/// The endpoint, set by the first thread before the working thread exists. 0: this is the text installer.
pub static ENDPOINT: AtomicU32 = AtomicU32::new(0);
/// For the restart afterwards.
pub static POWER: AtomicU32 = AtomicU32::new(0);

/// The stack of the thread that installs, above the working thread's with a page between.
const STACK_BASE: u64 = 0x3020_1000;
/// Names are cut here, so that every disk fits in an answer.
const NAME: usize = 44;

/// What the thread that installs does, for the window.
static NOW: Lock<State> = Lock::new(State {
    phase: Phase::Waits,
    only_disk: false,
    percent: 255,
    why: String::new(),
});
/// What it is to do.
static JOB: Lock<Option<Job>> = Lock::new(None);
/// The key whose words the window has.
static KEY: Lock<Option<Zeroizing<[u8; 32]>>> = Lock::new(None);
/// The time zone for the new system. Empty: none was chosen.
static ZONE: Lock<String> = Lock::new(String::new());
/// What the new system fetches when it has a network.
static PROGRAMS: AtomicU32 = AtomicU32::new(0);
/// The Wi-Fi network for the new system, as a request to join it.
static NETWORK: Lock<Option<Zeroizing<alloc::vec::Vec<u8>>>> = Lock::new(None);

/// What wakes the thread that installs. 0: it has not been made.
static WAKE: AtomicU32 = AtomicU32::new(0);
/// Whether its stack is mapped.
static MAPPED: AtomicBool = AtomicBool::new(false);

struct Job {
    block: Handle,
    work: Work,
}

enum Work {
    /// Boxed, since it is much larger.
    Install(alloc::boxed::Box<Install>),
    /// Only the partitions, without Toren.
    Changes(alloc::boxed::Box<Order>),
    /// The last write of an installation that was cut off.
    Finish,
}

struct Install {
    order: Order,
    area: toren_setup::Range,
    secrets: Option<Secrets>,
    params: Argon2Params,
}

/// Tells the window how far it is. The text installer has said it on the screen.
pub fn phase(phase: Phase, percent: u8) {
    NOW.with(|now| (now.phase, now.percent) = (phase, percent));
}

/// Something that the person should know afterwards, though the installation goes on.
pub fn warn(why: &str) {
    NOW.with(|now| now.why = why.into());
}

/// Answers until the window has gone, and what it began is done.
pub fn serve(requests: Handle, code: &str) -> u32 {
    let requests = Endpoint(requests);
    // Larger than any message, on the heap: this thread's stack is TFS's too.
    let mut buf = Zeroizing::new(vec![0u8; MAX_MESSAGE]);
    let ended = loop {
        buf.fill(0);
        let mut message = match Message::new(&mut buf) {
            Ok(message) => message,
            Err(error) => break error,
        };
        let mut token = match requests.recv(&mut message, Deadline::Never) {
            Ok(token) => token,
            Err(error) => break error,
        };
        for handle in message.caps() {
            let _ = handle.close();
        }
        let answer = match Request::decode(message.bytes()) {
            Ok(request) => answer(request, code),
            Err(_) => None,
        };
        // Not a request, or no such disk: an empty answer.
        let mut answer = answer.unwrap_or_default();
        if answer.len() > token.capacity() {
            continue;
        }
        let len = answer.len();
        answer.resize(len.max(1), 0);
        if let Ok(mut message) = Message::new(&mut answer)
            && message.set_len(len).is_ok()
        {
            let _ = token.reply(message);
        }
    };
    if let Ok(owner) = Notification::create() {
        let never = Notification(owner.handle());
        while busy() {
            let soon = libtoren::clock_get().map_or(0, |now| now + 200_000_000);
            let _ = never.wait(Deadline::At(soon));
        }
    }
    u32::from(ended != Error::PeerDead)
}

fn busy() -> bool {
    let phase = NOW.with(|now| now.phase);
    !matches!(phase, Phase::Waits | Phase::Done | Phase::Failed)
}

fn answer(request: Request, code: &str) -> Option<Zeroizing<alloc::vec::Vec<u8>>> {
    match request {
        Request::Computer => computer(code).encode(),
        Request::Disk(which) => {
            // While it is written, only the thread that does so talks with the disk.
            let block = disks::nth(which.into()).filter(|_| !busy())?;
            look(block)?.encode()
        }
        Request::Secrets => secrets()?.encode(),
        Request::Start(order) => {
            let refusal = begin(order, code).err().unwrap_or(Refusal::None);
            if refusal != Refusal::None {
                say!("installer: not begun: {refusal:?}\n");
            }
            refusal.encode()
        }
        Request::Finish { disk, code: typed } => {
            finish(disk, &typed, code).unwrap_or_else(|e| e).encode()
        }
        Request::State => NOW.with(|now| now.encode()),
        Request::Restart => restart().encode(),
    }
    .ok()
}

/// The files are closed and the disk's writes are flushed by then, and the system runs from memory: the stick can be out.
fn restart() -> Refusal {
    let power = Handle::from_raw(POWER.load(Ordering::Acquire));
    match power {
        _ if NOW.with(|now| now.phase) != Phase::Done => Refusal::Busy,
        Ok(power) if libtoren::power(power, PowerAction::Restart).is_ok() => Refusal::None,
        _ => Refusal::Image,
    }
}

fn computer(code: &str) -> Computer {
    Computer {
        disks: disks::count() as u8,
        stick: STICK.load(Ordering::Acquire),
        usb: USB_DISK.load(Ordering::Acquire),
        card: match CARD.load(Ordering::Acquire) {
            0 => Card::Shielded,
            1 => Card::Part,
            _ => Card::All,
        },
        code: code.into(),
    }
}

fn secrets() -> Option<NewSecrets> {
    let key = Zeroizing::new(tfs::words::new_recovery_key(&mut HardwareEntropy).ok()?);
    let password =
        tfs::words::suggest_passphrase(crate::secrets::SUGGESTED_WORDS, &mut HardwareEntropy)
            .ok()?;
    // With room from the start, so that it never moves and leaves a copy.
    let mut words = Zeroizing::new(String::with_capacity(256));
    for word in tfs::words::recovery_words(&key) {
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(word);
    }
    KEY.with(|kept| *kept = Some(key));
    Some(NewSecrets {
        words,
        password: Zeroizing::new(password),
    })
}

fn short(name: &str) -> String {
    let mut end = name.len().min(NAME);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].into()
}

fn usage(kind: &[u8; 16]) -> Use {
    match *kind {
        gpt::EFI_SYSTEM => Use::Start,
        gpt::MS_RESERVED => Use::Reserved,
        gpt::MS_BASIC_DATA => Use::Data,
        gpt::LINUX_FS => Use::Linux,
        gpt::TOREN_TFS => Use::Toren,
        gpt::TOREN_SLOT => Use::System,
        gpt::MS_RECOVERY => Use::Recovery,
        _ => Use::Other,
    }
}

/// The table's checksum, and the free spaces. `None` for a disk whose partitions cannot be changed one by one.
fn free(block: Handle) -> Option<(u32, alloc::vec::Vec<gpt::Range>)> {
    let mut spaces = alloc::vec::Vec::new();
    loop {
        let (crc, space) = partitions::free(block, spaces.len() as u32).ok()?;
        match space {
            Some(space) if spaces.len() <= PARTS_MAX => spaces.push(space),
            _ => return Some((crc, spaces)),
        }
    }
}

fn look(block: Handle) -> Option<Shown> {
    let disk = describe(block, false).ok()?;
    let mut parts = alloc::vec::Vec::new();
    let mut out = vec![0u8; MAX_MESSAGE];
    while parts.len() < PARTS_MAX.min(disk.partitions as usize) {
        let len = crate::block::describe(block, parts.len() as u32, &mut out).ok()?;
        let records = out.get(DESCRIBE_HEADER..len)?.as_chunks::<RECORD>().0;
        if records.is_empty() {
            break;
        }
        for r in records.iter().take(PARTS_MAX - parts.len()) {
            let mut kind = [0u8; 16];
            kind.copy_from_slice(&r[R_TYPE..R_TYPE + 16]);
            let number = u32_at(r, R_NUMBER);
            let (system, name) = volume_parts(block, number);
            let area = (u64_at(r, R_FIRST), u64_at(r, R_LAST));
            parts.push(Part {
                number,
                area: (area.0, area.1.max(area.0)),
                usage: if r[R_MBR_TYPE] != 0 {
                    Use::Other
                } else {
                    usage(&kind)
                },
                system: system.into(),
                name: short(&name),
            });
        }
    }
    let space = place::look(
        block,
        STICK.load(Ordering::Acquire) || disk.partitions == 0 || disk.table == TABLE_NONE,
    );
    let table = free(block).filter(|_| disk.table == TABLE_GPT && disk.status == 0);
    Some(Shown {
        model: short(disk.name()),
        driver: short(&disk.driver),
        sectors: disk.sectors,
        sector_size: disk.sector_size as u32,
        room: space.ok()?.shown(),
        editable: table.is_some(),
        windows: disk.windows,
        table: table.as_ref().map_or(0, |(crc, _)| *crc),
        partitions: disk.partitions,
        parts,
        free: table.map_or_else(Default::default, |(_, spaces)| spaces),
        whole: gpt::new_partition(disk.sector_size, disk.sectors).unwrap_or((0, 0)),
    })
}

fn contents(format: Format, name: &str) -> Contents<'_> {
    match format {
        Format::ExFat => Contents::New(Kind::ExFat, name),
        Format::Fat32 => Contents::New(Kind::Fat32, name),
        Format::Windows => Contents::Windows,
        Format::Linux => Contents::Linux,
    }
}

/// Every reason not to begin, before anything is written.
fn begin(order: Order, code: &str) -> Result<Refusal, Refusal> {
    if busy() {
        return Err(Refusal::Busy);
    }
    if !confirmed(&order.code, code) {
        return Err(Refusal::Code);
    }
    let block = disks::nth(order.disk.into()).ok_or(Refusal::Disk)?;
    let disk = describe(block, false).map_err(|_| Refusal::Disk)?;
    let table = free(block).map_or(0, |(crc, _)| crc);
    if disk.sectors != order.sectors || table != order.table {
        return Err(Refusal::Changed);
    }
    let fits = |area| gpt::layout_in(disk.sector_size, area).is_some() && area.1 < disk.sectors;
    // Without Toren there is nothing to encrypt, and something else to do.
    let is_whole = match order.area {
        Some(area) => fits(area),
        None => !order.changes.is_empty() && order.password.is_none(),
    };
    if !is_whole {
        return Err(Refusal::Order);
    }
    for change in &order.changes {
        // The partition server checks the rest, against the table.
        let (sectors, format, name) = match change {
            Change::Empty | Change::Delete(_) => continue,
            Change::New { area, format, name } => (area.1 + 1 - area.0, format, name),
            Change::Format {
                number,
                format,
                name,
            } => {
                let sectors = partitions::partition(block, &disk, *number);
                (sectors.ok_or(Refusal::Order)?.0, format, name)
            }
        };
        if let Contents::New(kind, name) = contents(*format, name)
            && unfit(&disk, kind, name, sectors).is_some()
        {
            return Err(Refusal::Order);
        }
    }
    let Some(area) = order.area else {
        return start(Job {
            block,
            work: Work::Changes(alloc::boxed::Box::new(order)),
        });
    };
    if order.programs & !(GAMES | BROWSER) != 0 {
        return Err(Refusal::Order);
    }
    let settings = Settings::new(&order.language, &order.keyboard);
    if settings.is_none() || !zone_ok(&order.zone) || !network_ok(&order.network) {
        return Err(Refusal::Order);
    }
    if write::images().is_none() {
        return Err(Refusal::Image);
    }
    let params = argon2_params().ok_or(Refusal::Memory)?;
    let mut probe = [0u8; 32];
    HardwareEntropy
        .fill(&mut probe)
        .map_err(|_| Refusal::Random)?;
    let secrets = match &order.password {
        None => None,
        Some(password) => Some(Secrets {
            recovery: KEY.with(|kept| kept.clone()).ok_or(Refusal::Order)?,
            password: Zeroizing::new(password.as_bytes().to_vec()),
        }),
    };
    LANG.store(pack(&order.language), Ordering::Release);
    KEYMAP.store(pack(&order.keyboard), Ordering::Release);
    ONLY_SHIELDED.store(
        CARD.load(Ordering::Acquire) != 0 && !order.card,
        Ordering::Release,
    );
    ZONE.with(|zone| zone.clone_from(&order.zone));
    PROGRAMS.store(order.programs.into(), Ordering::Release);
    NETWORK.with(|network| *network = Some(order.network.clone()));
    start(Job {
        block,
        work: Work::Install(alloc::boxed::Box::new(Install {
            order,
            area,
            secrets,
            params,
        })),
    })
}

fn finish(which: u8, typed: &str, code: &str) -> Result<Refusal, Refusal> {
    if busy() {
        return Err(Refusal::Busy);
    }
    if !confirmed(typed, code) {
        return Err(Refusal::Code);
    }
    let block = disks::nth(which.into()).ok_or(Refusal::Disk)?;
    if place::look(block, false) != Ok(place::Space::Finish) {
        return Err(Refusal::Changed);
    }
    start(Job {
        block,
        work: Work::Finish,
    })
}

/// Hands the job to the thread that installs. That thread is made for the first job and then waits for the
/// next, so its stack is never used by another.
fn start(job: Job) -> Result<Refusal, Refusal> {
    let mut wake = WAKE.load(Ordering::Acquire);
    if wake == 0 {
        let base = libtoren::window(STACK_BASE);
        if !MAPPED.load(Ordering::Acquire) {
            // SAFETY: the range is reserved for this stack.
            unsafe { libtoren::mem_map(base, STACK_SIZE, crate::heap::MAP_WRITE) }
                .map_err(|_| Refusal::Memory)?;
            MAPPED.store(true, Ordering::Release);
        }
        let owner = Notification::create().map_err(|_| Refusal::Memory)?;
        wake = owner.handle().raw();
        // SAFETY: the stack is mapped, and no thread has used it: `WAKE` is set as soon as one is made.
        unsafe {
            libtoren::thread_create(
                install_start as *const () as u64,
                base + STACK_SIZE,
                wake.into(),
            )
        }
        .map_err(|_| Refusal::Memory)?;
        // For as long as the program runs.
        core::mem::forget(owner);
        WAKE.store(wake, Ordering::Release);
    }
    let only_disk = matches!(job.work, Work::Changes(_));
    NOW.with(|now| now.only_disk = only_disk);
    JOB.with(|next| *next = Some(job));
    phase(Phase::Partitions, 255);
    warn("");
    let told = Handle::from_raw(wake).and_then(|jobs| Notification(jobs).signal(1));
    if told.is_err() {
        JOB.with(|next| *next = None);
        phase(Phase::Waits, 255);
        return Err(Refusal::Memory);
    }
    Ok(Refusal::None)
}

libtoren::thread_entry!("installer_install_start", install_main);
unsafe extern "C" {
    #[link_name = "installer_install_start"]
    fn install_start();
}

extern "C" fn install_main(wake: u64) -> ! {
    if let Ok(jobs) = Handle::from_raw(wake as u32) {
        while Notification(jobs).wait(Deadline::Never).is_ok() {
            run();
        }
    }
    libtoren::thread_exit()
}

#[inline(never)]
fn run() {
    let Some(job) = JOB.with(Option::take) else {
        return;
    };
    let done = match &job.work {
        Work::Install(install_) => install(job.block, install_),
        Work::Changes(order) => change(job.block, order),
        Work::Finish => {
            phase(Phase::WritesTable, 255);
            request(job.block, TABLE, &[])
        }
    };
    KEY.with(|kept| *kept = None);
    NETWORK.with(|network| *network = None);
    // Its secrets are wiped before the window hears that it is over.
    drop(job);
    match done {
        Ok(()) => {
            say!("installer: done, for the window\n");
            phase(Phase::Done, 100);
        }
        Err(why) => {
            say!("installer: FAIL {why}\n");
            phase(Phase::Failed, 255);
            warn(why);
        }
    }
}

const SILENT: &str = "the disk driver does not answer";

/// Everything about the disk's partitions but Toren.
fn change(block: Handle, order: &Order) -> Result<(), &'static str> {
    for (at, change) in order.changes.iter().enumerate() {
        phase(
            Phase::Partitions,
            (at * 100 / order.changes.len().max(1)) as u8,
        );
        let disk = describe(block, false).map_err(|_| SILENT)?;
        // The table is this program's own work from the second change on; the first was compared in `begin`,
        // and the partition server compares it again.
        let crc = match partitions::free(block, 0) {
            Ok((crc, _)) => crc,
            Err(ERR_DENIED) if *change == Change::Empty => 0,
            Err(_) => return Err(SILENT),
        };
        if at == 0 && *change != Change::Empty && crc != order.table {
            return Err("the disk changed since it was shown");
        }
        let step = match change {
            Change::Empty => Step::Empty,
            Change::Delete(number) => Step::Delete {
                crc,
                number: *number,
            },
            Change::New { area, format, name } => Step::New {
                crc,
                area: *area,
                contents: contents(*format, name),
            },
            Change::Format {
                number,
                format,
                name,
            } => match contents(*format, name) {
                Contents::New(kind, name) => Step::Format {
                    crc,
                    number: *number,
                    kind,
                    name,
                },
                _ => return Err("not a file system that the installer makes"),
            },
        };
        carry_out(block, &disk, &step)?;
    }
    Ok(())
}

fn install(block: Handle, job: &Install) -> Result<(), &'static str> {
    change(block, &job.order)?;
    let disk = describe(block, false).map_err(|_| SILENT)?;
    let place = place::Place::at(block, job.area)?;
    let images = write::images().ok_or("the installer is not complete")?;
    write_all(
        block,
        &disk,
        &place,
        &images,
        job.secrets.as_ref(),
        job.params,
    )
}

fn zone_ok(zone: &str) -> bool {
    zone.len() <= 40
        && zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
}

/// A network that Toren remembers: it has a name, and a password too, since anybody can have an open one of its name.
fn network_ok(network: &[u8]) -> bool {
    let name = wifi::name(network);
    network.is_empty()
        || wifi::is_join(network) && !name.is_empty() && network.len() > 2 + name.len()
}

/// What the person chose for the new system, where its services look for it.
pub fn save_choices(files: &mut Service<Pool>) {
    use crate::access::Access;
    // The language, the keyboard layout and the time zone, for the settings service (ADR-0028). `toren/boot.conf` has the
    // first two only for what comes before the desktop.
    let (mut lang, mut keymap) = ([0; 8], [0; 8]);
    let mut text = String::new();
    let _ = write!(
        text,
        "[settings]\nschema = 1\nlocale.language = \"{}\"\ninput.keymap = \"{}\"\n",
        unpack(LANG.load(Ordering::Acquire), "en", &mut lang),
        unpack(KEYMAP.load(Ordering::Acquire), "us", &mut keymap),
    );
    let zone = ZONE.with(core::mem::take);
    if !zone.is_empty() {
        let _ = writeln!(text, "locale.timezone = \"{zone}\"");
    }
    let folders = ["/system", "/system/settings"];
    let file = "/system/settings/settings.conf";
    if !save(files, Access::Settings, folders, file, &[text.as_bytes()]) {
        say!(
            "installer: WARNING the language, the keyboard layout and the time zone were not saved\n"
        );
        warn("the language, the keyboard layout and the time zone were not saved");
    }
    let network = NETWORK.with(Option::take).unwrap_or_default();
    if !network.is_empty() {
        // The driver VM's host (ADR-0048).
        let folders = ["/system", "/system/secrets"];
        let parts = [wifi::KNOWN_MARK, &network];
        if !save(
            files,
            Access::Secrets,
            folders,
            "/system/secrets/wifi",
            &parts,
        ) {
            say!("installer: WARNING the Wi-Fi network was not saved\n");
            warn("the Wi-Fi network was not saved");
        }
    }
}

/// The ids of the programs that the new system is to fetch.
pub fn programs() -> impl Iterator<Item = &'static str> {
    let wanted = PROGRAMS.load(Ordering::Acquire) as u8;
    let all = [
        (GAMES, toren_packages::PROTON),
        (BROWSER, "org.mozilla.firefox"),
    ];
    all.into_iter()
        .filter(move |(bit, _)| wanted & bit != 0)
        .map(|(_, id)| id)
}

fn save(
    files: &mut Service<Pool>,
    access: crate::access::Access,
    folders: [&str; 2],
    file: &str,
    parts: &[&[u8]],
) -> bool {
    let len = 10 + file.len() + parts.iter().map(|part| part.len()).sum::<usize>();
    // It never grows, so that no copy of a password is left behind.
    let mut request = Zeroizing::new(alloc::vec::Vec::with_capacity(len));
    request.extend_from_slice(&0u64.to_le_bytes());
    request.extend_from_slice(&(file.len() as u16).to_le_bytes());
    request.extend_from_slice(file.as_bytes());
    for part in parts {
        request.extend_from_slice(part);
    }
    let mut out = vec![0u8; MAX_MESSAGE];
    let mut ask = |op, payload: &[u8]| {
        let (answer, _) = files.handle(access, op, payload, &mut out, file_time_ns());
        answer == op
    };
    // The folders can be there already; if they are not, the file cannot be written.
    for folder in folders {
        ask(MKDIR, folder.as_bytes());
    }
    ask(WRITE, &request)
}
