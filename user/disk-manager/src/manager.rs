// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::blockproto::{TABLE_GPT, TABLE_NONE};
use crate::disk_changes::{self, Size, Way};
use crate::gpt;
use crate::lock::Lock;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};
use libtoren::startup::Startup;
use libtoren::wire::MAX_MESSAGE;
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, clock_get, debug_write, random_fill,
};
use toren_ask::disk as line;
use toren_ask::{CODE, Line, Question, Subject, Verdict};
use toren_setup::{
    ASKED_MAX, Change, Computer, Disk, Format, Order, Phase, Refusal, Request, Room, State, Use,
};

libtoren::entry!(run);

/// The endpoints for the window and for the desktop's view (`kernel/src/session_launcher.rs`).
const WINDOW: &str = "setup";
const VIEW: &str = "disk-plan";
/// The disks and their keys (`MANAGE_CAPS` in kernel/src/fs.rs).
const DISKS: [(&str, &str); 8] = [
    ("block", "key"),
    ("block2", "key2"),
    ("block3", "key3"),
    ("block4", "key4"),
    ("block5", "key5"),
    ("block6", "key6"),
    ("block7", "key7"),
    ("block8", "key8"),
];
const _: () = assert!(ASKED_MAX < toren_ask::LINES_MAX);

const STACK: u64 = 256 * 1024;
/// The stacks, with a page between: for the window, the view and the writing.
const STACKS: u64 = 0x3000_1000;
/// How long the person has to answer.
const PATIENCE_NS: u64 = 5 * 60 * 1_000_000_000;
/// The longest that a change that has begun is looked at again when the window is gone.
const PAUSE_NS: u64 = 200_000_000;

static WINDOW_ENDPOINT: AtomicU32 = AtomicU32::new(0);
static VIEW_ENDPOINT: AtomicU32 = AtomicU32::new(0);
/// Told when there is something to write.
static WAKE: AtomicU32 = AtomicU32::new(0);
/// The disks are on USB.
static USB: AtomicU32 = AtomicU32::new(0);
/// How much memory the computer has.
static MEMORY_MIB: AtomicU32 = AtomicU32::new(0);
static WAYS: Lock<Vec<Way>> = Lock::new(Vec::new());

/// What there is to do, and how far it is. One lock for both, so that no thread ever sees one without the other.
static WORK: Lock<Work> = Lock::new(Work {
    now: State {
        phase: Phase::Waits,
        only_disk: true,
        percent: 255,
        why: String::new(),
    },
    asked: None,
    allowed: None,
});

struct Work {
    now: State,
    /// Waits for the person. `now.phase` is `Asks` exactly as long as this is here.
    asked: Option<Asked>,
    /// Waits for the thread that writes.
    allowed: Option<Job>,
}

struct Asked {
    question: Question,
    until: u64,
    job: Job,
}

struct Job {
    way: Way,
    order: Order,
    /// The disk as it was when the lines of the question were made.
    shown: Disk,
}

impl Work {
    fn set(&mut self, phase: Phase, percent: u8, why: &str) {
        (self.now.phase, self.now.percent) = (phase, percent);
        self.now.why = why.into();
    }

    /// Something is asked or written.
    fn is_busy(&self) -> bool {
        !matches!(self.now.phase, Phase::Waits | Phase::Done | Phase::Failed)
    }

    /// Nobody answered in time.
    fn expire(&mut self) {
        let is_over = |asked: &mut Asked| now() >= asked.until;
        if self.asked.take_if(is_over).is_some() {
            self.set(Phase::Waits, 255, "");
        }
    }
}

fn now() -> u64 {
    clock_get().unwrap_or(u64::MAX)
}

fn say(text: &str) {
    let _ = debug_write(&format!("disk-manager: {text}\n"));
}

fn run(start: Startup<'_>) -> u32 {
    let (Some(window), Some(view)) = (start.capability(WINDOW), start.capability(VIEW)) else {
        let _ = debug_write("disk-manager: started without a window\n");
        return 2;
    };
    if crate::heap::init().is_err() {
        return 1;
    }
    WINDOW_ENDPOINT.store(window.raw(), Ordering::Release);
    VIEW_ENDPOINT.store(view.raw(), Ordering::Release);
    for word in start.args().split(' ') {
        match word.split_once('=') {
            Some(("disk", "usb")) => USB.store(1, Ordering::Release),
            Some(("memory-mib", n)) => MEMORY_MIB.store(n.parse().unwrap_or(0), Ordering::Release),
            _ => {}
        }
    }
    let ways = DISKS.iter().map_while(|(block, key)| {
        let (block, key) = (start.capability(block)?, start.capability(key));
        Some(Way { block, key })
    });
    WAYS.with(|all| all.extend(ways));
    #[cfg(feature = "test-guard")]
    WAYS.with(|all| crate::guard::check(all, "at the start"));
    let Ok(wake) = Notification::create() else {
        return 1;
    };
    WAKE.store(wake.handle().raw(), Ordering::Release);
    // For as long as the program runs.
    core::mem::forget(wake);
    let threads = [
        write_start as *const (),
        view_start as *const (),
        window_start as *const (),
    ];
    for (at, entry) in (0..).zip(threads) {
        let base = libtoren::window(STACKS + at * (STACK + 0x1000));
        // SAFETY: the range is reserved for this stack, and only the new thread uses it.
        let started = unsafe {
            libtoren::mem_map(base, STACK, crate::heap::MAP_WRITE)
                .and_then(|_| libtoren::thread_create(entry as u64, base + STACK, 0))
        };
        if started.is_err() {
            say("no memory for its threads");
            return 1;
        }
    }
    libtoren::thread_exit()
}

libtoren::thread_entry!("disk_manager_write", write_main);
libtoren::thread_entry!("disk_manager_view", view_main);
libtoren::thread_entry!("disk_manager_window", window_main);
unsafe extern "C" {
    #[link_name = "disk_manager_write"]
    fn write_start();
    #[link_name = "disk_manager_view"]
    fn view_start();
    #[link_name = "disk_manager_window"]
    fn window_start();
}

/// Answers on `endpoint` until nobody is there to ask. An empty answer for what is not understood.
fn serve(endpoint: u32, answer: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Error {
    let Ok(endpoint) = Handle::from_raw(endpoint).map(Endpoint) else {
        return Error::InvalidHandle;
    };
    let mut buf = vec![0u8; MAX_MESSAGE];
    loop {
        let (mut token, answer) = {
            let mut message = match Message::new(&mut buf) {
                Ok(message) => message,
                Err(error) => return error,
            };
            let token = match endpoint.recv(&mut message, Deadline::Never) {
                Ok(token) => token,
                Err(error) => return error,
            };
            for handle in message.caps() {
                let _ = handle.close();
            }
            (token, answer(message.bytes()))
        };
        let mut answer = answer.unwrap_or_default();
        let len = answer.len();
        if len > token.capacity() {
            continue;
        }
        answer.resize(len.max(1), 0);
        if let Ok(mut message) = Message::new(&mut answer)
            && message.set_len(len).is_ok()
        {
            let _ = token.reply(message);
        }
    }
}

extern "C" fn window_main(_: u64) -> ! {
    let ended = serve(WINDOW_ENDPOINT.load(Ordering::Acquire), |request| {
        answer_window(Request::decode(request).ok()?)
    });
    // The window has gone, and with it what it wanted. What the person has allowed is finished.
    WORK.with(cancel);
    if let Ok(owner) = Notification::create() {
        while WORK.with(|work| work.is_busy()) {
            let soon = now().saturating_add(PAUSE_NS);
            let _ = Notification(owner.handle()).wait(Deadline::At(soon));
        }
    }
    libtoren::exit(u32::from(ended != Error::PeerDead))
}

fn cancel(work: &mut Work) {
    if work.asked.take().is_some() {
        work.set(Phase::Waits, 255, "");
    }
}

fn answer_window(request: Request) -> Option<Vec<u8>> {
    let state = || WORK.with(|work| work.now.encode());
    let answer = match request {
        Request::Computer => Computer {
            manages: true,
            disks: WAYS.with(|ways| ways.len()) as u8,
            stick: false,
            usb: USB.load(Ordering::Acquire) != 0,
            card: toren_setup::Card::Shielded,
            code: String::new(),
        }
        .encode(),
        Request::Disk(which) => {
            // While it is written, only the thread that does so talks with the disk.
            let is_written = WORK.with(|work| work.now.phase == Phase::Partitions);
            look(way(which).filter(|_| !is_written)?.block)?.encode()
        }
        Request::Start(order) => {
            let refusal = ask(order).err().unwrap_or(Refusal::None);
            if refusal != Refusal::None {
                say(&format!("not asked: {refusal:?}"));
            }
            refusal.encode()
        }
        Request::State => {
            WORK.with(Work::expire);
            state()
        }
        Request::Cancel => {
            WORK.with(cancel);
            state()
        }
        // This program installs nothing, and has no right to restart the computer.
        Request::Secrets => return None,
        Request::Finish { .. } | Request::Restart => Refusal::Order.encode(),
    };
    answer.ok().map(|bytes| bytes.to_vec())
}

fn way(which: u8) -> Option<Way> {
    WAYS.with(|ways| ways.get(usize::from(which)).copied())
}

fn look(block: Handle) -> Option<Disk> {
    let mut disk = disk_changes::look(block, |disk| {
        Some(match disk.table {
            _ if disk.partitions == 0 => Room::Empty,
            TABLE_NONE => Room::Empty,
            TABLE_GPT if disk.status == 0 => Room::Free,
            TABLE_GPT => Room::Damaged,
            _ => Room::NoTable,
        })
    })?;
    // As the installer does it: not on what can be pulled out, or on a memory card, which wears out.
    let can = disk.editable
        && USB.load(Ordering::Acquire) == 0
        && disk.driver != "sdhci"
        && disk.parts.iter().any(|part| part.runs)
        && !disk.parts.iter().any(|part| part.usage == Use::Swap);
    if can {
        let memory = u64::from(MEMORY_MIB.load(Ordering::Acquire)) << 20;
        disk.swap = (gpt::swap_bytes(memory, u64::MAX) >> 20) as u32;
    }
    Some(disk)
}

/// Puts the order before the person, if it can be carried out.
fn ask(order: Order) -> Result<(), Refusal> {
    let is_mine = order.area.is_none()
        && order.password.is_none()
        && (1..=ASKED_MAX).contains(&order.changes.len());
    if !is_mine {
        return Err(Refusal::Order);
    }
    WORK.with(Work::expire);
    if WORK.with(|work| work.is_busy()) {
        return Err(Refusal::Busy);
    }
    let way = way(order.disk).ok_or(Refusal::Disk)?;
    disk_changes::check(way.block, &order)?;
    let shown = look(way.block).ok_or(Refusal::Disk)?;
    if shown.table != order.table || shown.sectors != order.sectors {
        return Err(Refusal::Changed);
    }
    // On USB or a memory card: the partition server does not know of that.
    if shown.swap == 0 && order.changes.iter().any(disk_changes::is_swap) {
        return Err(Refusal::Order);
    }
    let lines = lines(&shown, &order).ok_or(Refusal::Order)?;
    let mut random = [0u8; 4 + CODE];
    random_fill(&mut random).map_err(|_| Refusal::Random)?;
    let [a, b, c, d, code @ ..] = random;
    let number = u32::from_le_bytes([a, b, c, d]);
    let question = Question::new(number, Subject::Disk, code, &lines).ok_or(Refusal::Order)?;
    let until = now().saturating_add(PATIENCE_NS);
    let job = Job { way, order, shown };
    // Only this thread asks, so nothing has begun since it was looked at above.
    WORK.with(|work| {
        work.asked = Some(Asked {
            question,
            until,
            job,
        });
        work.set(Phase::Asks, 255, "");
    });
    Ok(())
}

/// What the person reads before anything is written: from the disk as it is now, not from the window.
fn lines(disk: &Disk, order: &Order) -> Option<Vec<Line>> {
    let size = |sectors: u64| Size(sectors.saturating_mul(disk.sector_size.into()));
    let named = |name: &str| match name {
        "" => String::new(),
        name => format!(", \"{name}\""),
    };
    let system = |format| match format {
        Format::ExFat => ", exFAT",
        Format::Fat32 => ", FAT32",
        Format::Windows => ", Windows",
        Format::Linux => ", Linux",
        Format::Swap => ", Toren swap",
    };
    let part = |number| {
        let part = disk.parts.iter().find(|part| part.number == number)?;
        let kind = match part.system.as_str() {
            "" => String::new(),
            kind => format!(", {kind}"),
        };
        let size = size(part.area.1 + 1 - part.area.0);
        Some(format!("{number}: {size}{kind}{}", named(&part.name)))
    };
    let which = match disk.model.as_str() {
        "" => &disk.driver,
        model => model,
    };
    let mut lines = vec![Line::new(
        line::WHICH,
        &format!(
            "{} {which}, {}",
            u32::from(order.disk) + 1,
            size(disk.sectors)
        ),
    )];
    for change in &order.changes {
        lines.push(match change {
            Change::Empty => Line::new(line::EMPTY, &format!("{}", disk.partitions)),
            Change::Repair => Line::new(line::REPAIR, ""),
            Change::Delete(number) => Line::new(line::DELETE, &part(*number)?),
            Change::Format {
                number,
                format,
                name,
            } => {
                let to = format!(
                    "{}{}",
                    system(*format).trim_start_matches(", "),
                    named(name)
                );
                Line::new(line::FORMAT, &format!("{} > {to}", part(*number)?))
            }
            Change::New { area, format, name } => {
                let size = size((area.1 + 1).checked_sub(area.0)?);
                Line::new(
                    line::NEW,
                    &format!("{size}{}{}", system(*format), named(name)),
                )
            }
        });
    }
    Some(lines)
}

extern "C" fn view_main(_: u64) -> ! {
    // The desktop always has the other end; if it ends, the session does.
    serve(VIEW_ENDPOINT.load(Ordering::Acquire), |request| {
        let mut out = vec![0u8; toren_ask::BUFFER];
        let len = match toren_ask::Request::decode(request).ok()? {
            toren_ask::Request::Look => {
                let question = WORK.with(|work| {
                    work.expire();
                    work.asked.as_ref().map(|asked| asked.question)
                });
                toren_ask::encode_look(question.as_ref(), &mut out)
            }
            toren_ask::Request::Allow(number, typed) => {
                toren_ask::encode_verdict(allow(number, typed), &mut out)
            }
        };
        out.truncate(len.ok()?);
        Some(out)
    });
    libtoren::thread_exit()
}

fn allow(number: u32, typed: &[u8]) -> Verdict {
    let verdict = WORK.with(|work| {
        work.expire();
        let Some(asked) = work.asked.take_if(|asked| asked.question.number == number) else {
            return Verdict::Gone;
        };
        if !asked.question.is_code(typed) {
            work.asked = Some(asked);
            return Verdict::WrongCode;
        }
        work.allowed = Some(asked.job);
        work.set(Phase::Partitions, 0, "");
        Verdict::Allowed
    });
    if verdict == Verdict::Allowed {
        let told = Handle::from_raw(WAKE.load(Ordering::Acquire));
        if told.and_then(|wake| Notification(wake).signal(1)).is_err() {
            WORK.with(|work| {
                work.allowed = None;
                work.set(Phase::Failed, 255, "the program could not begin");
            });
        }
    }
    verdict
}

extern "C" fn write_main(_: u64) -> ! {
    if let Ok(wake) = Handle::from_raw(WAKE.load(Ordering::Acquire)) {
        while Notification(wake).wait(Deadline::Never).is_ok() {
            let Some(job) = WORK.with(|work| work.allowed.take()) else {
                continue;
            };
            let done = write(&job);
            #[cfg(feature = "test-guard")]
            WAYS.with(|all| crate::guard::check(all, "after a change"));
            match done {
                Ok(()) => say("the disk is changed as the person allowed"),
                Err(why) => say(&format!("FAIL {why}")),
            }
            WORK.with(|work| match done {
                Ok(()) => work.set(Phase::Done, 100, ""),
                Err(why) => work.set(Phase::Failed, 255, why),
            });
        }
    }
    libtoren::thread_exit()
}

fn write(job: &Job) -> Result<(), &'static str> {
    // The partition server compares the table with each change. This also sees another disk, or other names in it.
    if look(job.way.block).as_ref() != Some(&job.shown) {
        return Err("the disk changed since it was shown, so nothing was written");
    }
    disk_changes::change(job.way, &job.order, |percent| {
        #[cfg(feature = "test-guard")]
        crate::guard::die(&job.order, percent);
        WORK.with(|work| work.now.percent = percent);
    })
}
