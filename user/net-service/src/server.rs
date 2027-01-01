// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system side: the two endpoints, the shared memory of the link and the event loop.
//!
//! The kernel starts it with:
//! * `net`: RECEIVE, the programs with the network capability (`../../net-protocol.rs`);
//! * `net-link`: RECEIVE, the network drivers (`../../net-link.rs`);
//! * `clock`: SEND, the wall clock. Without it (`time=off`) no time server is asked.
//!
//! It has no files, no device and no display. One thread sleeps on one notification.

use crate::doors::Doors;
use crate::net_link::{self as nl, Ring};
use crate::ntp::Clock;
use crate::protocol as np;
use crate::rights::Rights;
use crate::stack::{CLOCK, Link, Outcome, RANDOM, REQUESTS, Stack};
use alloc::boxed::Box;
use core::fmt::Write;
use libtoren::startup::Startup;
use libtoren::wire::{HEADER_SIZE, Packet, header, u32_at, u64_at};
use libtoren::{
    Deadline, Endpoint, Error, Handle, Message, Notification, OwnedHandle, ReplyToken, clock_get,
    debug_write, flags, mem_create, rights,
};

/// Our object of the link, and the driver's.
const MINE_VA: u64 = 0x3000_0000;
pub const THEIRS_VA: u64 = 0x3800_0000;

const CLIENTS: u64 = 1;
const DRIVERS: u64 = 2;
/// Calls through a capability from `LIMIT`.
const LIMITED: u64 = 4;

/// Requests answered before the link gets its turn.
const REQUEST_BURST: usize = 16;
/// Requests of one program that wait for the network at the same time, of all [`REQUESTS`].
const PROGRAM_REQUESTS: usize = 4;
/// The shortest sleep, so that a timer that cannot be served yet does not spin.
const TICK_NS: u64 = 1_000_000;
/// How often to look whether the driver of the link still runs. It can end without a word.
const LOOK_NS: u64 = 2_000_000_000;

pub fn run(start: Startup<'_>) -> u32 {
    let (Some(clients), Some(drivers)) = (start.capability("net"), start.capability("net-link"))
    else {
        let _ = debug_write("net-service: FAIL missing net or net-link endpoint\n");
        return 1;
    };
    if crate::heap::init().is_err() {
        let _ = debug_write("net-service: FAIL no memory\n");
        return 1;
    }
    match serve(
        Endpoint(clients),
        Endpoint(drivers),
        start.capability("clock"),
        apps_before(start.args()),
    ) {
        Ok(()) => 0,
        Err(error) => {
            report(format_args!("net-service: FAIL {error:?}\n"));
            1
        }
    }
}

/// `apps=`: how many apps the kernel started before this service, which is not the first one then.
fn apps_before(args: &str) -> u64 {
    let count = args.strip_prefix("apps=").map(str::parse);
    // A kernel that says something else: none of them.
    count.and_then(Result::ok).unwrap_or(u64::MAX)
}

/// An attached link: the ring, what keeps its memory alive, and the protocols on it.
struct Attached {
    port: Port,
    stack: Box<Stack>,
    /// The badge of the capability it was attached through: the same driver, restarted, may
    /// replace it.
    badge: u64,
    /// The next time to look whether it runs.
    look: u64,
    gone: bool,
    _mine: OwnedHandle,
}

struct Port {
    ring: Ring,
    wake: OwnedHandle,
    broken: bool,
}

impl Port {
    /// The value, or the default and a broken link.
    fn check<T: Default>(&mut self, result: Result<T, nl::Broken>) -> T {
        result.unwrap_or_else(|_| {
            self.broken = true;
            T::default()
        })
    }
}

impl Link for Port {
    fn receive(&mut self, out: &mut [u8; nl::FRAME_MAX]) -> Option<usize> {
        let result = self.ring.receive(out);
        self.check(result)
    }
    fn can_send(&mut self) -> bool {
        let result = self.ring.can_send();
        !self.broken && self.check(result)
    }
    fn send(&mut self, frame: &[u8]) {
        let result = self.ring.send(frame);
        self.check(result);
    }
}

impl Attached {
    /// Handles frames and timers. `true`: poll again soon.
    fn poll(&mut self, now: u64) -> bool {
        self.stack.set_carrier(self.port.ring.carrier());
        let more = self.stack.poll(&mut self.port, now, &mut random);
        if self.port.ring.take_signal()
            && Notification(self.port.wake.handle())
                .signal(nl::SIGNAL)
                .is_err()
        {
            self.port.broken = true;
        }
        more
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        unmap();
    }
}

fn unmap() {
    // SAFETY: only the ring used these ranges, and it is gone or never existed. Pages that are
    // not mapped are skipped.
    unsafe {
        let _ = libtoren::mem_unmap(libtoren::window(MINE_VA), nl::BYTES as u64);
        let _ = libtoren::mem_unmap(libtoren::window(THEIRS_VA), nl::BYTES as u64);
    }
}

fn serve(
    clients: Endpoint,
    drivers: Endpoint,
    wall: Option<Handle>,
    apps_before: u64,
) -> Result<(), Error> {
    let bell = Notification::create()?;
    let wake = Notification(bell.handle());
    clients.bind(Some((wake, CLIENTS)))?;
    // The kernel's endpoint cannot be used to make capabilities, so those with fewer rights lead
    // to one of our own.
    let own = Endpoint::create()?;
    let limited = Endpoint(own.handle());
    limited.bind(Some((wake, LIMITED)))?;
    let mut programs = 0;
    let allowed = Rights::new(apps_before);
    drivers.bind(Some((wake, DRIVERS)))?;
    let mut link: Option<Attached> = None;
    let mut waiting: [Option<ReplyToken>; REQUESTS] = [const { None }; REQUESTS];
    let mut clock = Clock::default();
    let mut doors = Doors::new();
    // What has rung and not been answered to the end: everything that came before the bells were bound.
    let mut ready = CLIENTS | DRIVERS | LIMITED;
    let mut said = np::Status::default();
    let mut silent_names = None;
    loop {
        // First, so that what the programs send goes out at once.
        let calls = ready & !(CLIENTS | DRIVERS | LIMITED);
        if calls != 0 {
            let stack = link.as_mut().map(|link| &mut *link.stack);
            ready &= !calls;
            ready |= doors.serve(calls, stack, wake, clock_get()?)?;
        }
        let mut again = false;
        if let Some(attached) = &mut link {
            let now = clock_get()?;
            again = attached.poll(now);
            if now >= attached.look {
                attached.look = now.saturating_add(LOOK_NS);
                attached.gone = !Notification(attached.port.wake.handle()).is_heard();
            }
            // Requests of a broken link end here too: they are over before it goes.
            if attached.port.broken || attached.gone {
                attached.stack.set_carrier(false);
            }
            while let Some((slot, result)) = attached.stack.finished(now) {
                if slot == CLOCK {
                    let set = clock.finished(&mut attached.stack, result, now, &mut random);
                    if let (Some(set), Some(wall)) = (set, wall) {
                        // The kernel writes the line in the log, and refuses a time that is
                        // too old. There is nothing else to do then than to ask again later.
                        if let Err(error) = libtoren::wall_clock_set(wall, set.unix_ns, set.at) {
                            report(format_args!("net-service: clock not set: {error:?}\n"));
                        }
                    }
                    again = true;
                } else if let Some(token) = waiting[slot].take() {
                    finish(token, result);
                }
            }
            if let Some(frames) = attached.stack.unanswered_lookup()
                && silent_names != Some(frames)
            {
                // Once, until something is different.
                silent_names = Some(frames);
                let servers = attached.stack.status().dns.map(core::net::Ipv4Addr::from);
                report(format_args!(
                    "net-service: no answer to a name lookup from {servers:?} ({frames} frames came)\n"
                ));
            }
            // Whoever is woken finds it.
            doors.say_states(Some(&mut attached.stack));
            while let Some(socket) = attached.stack.changed() {
                doors.ring(socket);
            }
            if wall.is_some() {
                clock.poll(&mut attached.stack, now, &mut random);
                if let Some(trouble) = clock.trouble() {
                    let why = trouble.text();
                    report(format_args!(
                        "net-service: clock not set: {why}; will try again\n"
                    ));
                }
            }
            if attached.port.broken || attached.gone {
                let _ = debug_write(match attached.gone {
                    true => "net-service: the network driver has ended\n",
                    false => "net-service: the network driver broke the protocol\n",
                });
                link = None;
                doors.offline();
            }
        }
        if ready & DRIVERS != 0
            && !serve_drivers(drivers, &mut link, wake, &mut waiting, &mut doors, &allowed)?
        {
            ready &= !DRIVERS;
        }
        for (endpoint, bell) in [(clients, CLIENTS), (limited, LIMITED)] {
            if ready & bell == 0 {
                continue;
            }
            let (more, started) = serve_clients(
                endpoint,
                (limited, &mut programs, &allowed),
                &mut link,
                wake,
                &mut waiting,
                &mut doors,
            )?;
            again |= started;
            if !more {
                ready &= !bell;
            }
        }
        again |= ready != 0;

        let status = status(&link);
        if status != said {
            said = status;
            announce(&said);
        }
        let deadline = if again {
            Deadline::Now
        } else {
            let now = clock_get()?;
            let next = link.as_mut().and_then(|l| {
                let timers = [l.stack.next_poll(now), clock.next_poll(), Some(l.look)];
                timers.into_iter().flatten().min()
            });
            next.map_or(Deadline::Never, |at| Deadline::At(at.max(now + TICK_NS)))
        };
        match wake.wait(deadline) {
            Ok(bits) => ready |= bits,
            Err(Error::TimedOut | Error::WouldBlock) => {}
            Err(error) => return Err(error),
        }
    }
}

pub fn random<const N: usize>(bytes: &mut [u8; N]) -> bool {
    libtoren::random_fill(bytes).is_ok()
}

fn status(link: &Option<Attached>) -> np::Status {
    link.as_ref()
        .map_or_else(np::Status::default, |link| link.stack.status())
}

/// One console line per change, for the log. Addresses of a private network, no names.
fn announce(status: &np::Status) {
    let [a, b, c, d] = status.address;
    match status.state {
        np::NO_DEVICE => report(format_args!("net-service: no network device\n")),
        np::NO_CARRIER => report(format_args!("net-service: no connection\n")),
        np::CONFIGURING => report(format_args!("net-service: asking for an address\n")),
        _ => report(format_args!(
            "net-service: online as {a}.{b}.{c}.{d}/{}\n",
            status.prefix
        )),
    }
}

/// The next call, or `None` when none waits.
fn next<'b>(
    endpoint: Endpoint,
    buffer: &'b mut [u8],
) -> Result<Option<(Message<'b>, ReplyToken)>, Error> {
    let mut message = Message::new(buffer)?;
    match endpoint.recv(&mut message, Deadline::Now) {
        Ok(token) => Ok(Some((message, token))),
        // Nobody holds a capability to call with right now, or nobody calls.
        Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The two protocols' identification in a reply; `OK` and `FAILURE` are the same in both.
pub type Wire = (u16, u16);
pub const CLIENT: Wire = (np::PROTOCOL, np::VERSION);
const DRIVER: Wire = (nl::PROTOCOL, nl::VERSION);
const _: () = assert!(np::OK == nl::OK && np::FAILURE == nl::FAILURE);

pub fn fail(wire: Wire, token: ReplyToken, code: u32) {
    send(wire, token, np::FAILURE, &code.to_le_bytes(), &[]);
}

/// The capabilities move to the caller.
pub fn answer(wire: Wire, token: ReplyToken, payload: &[u8], caps: &[OwnedHandle]) {
    send(wire, token, np::OK, payload, caps);
}

/// A caller that is gone, or that left no room for the answer, gets none.
fn send(wire: Wire, mut token: ReplyToken, op: u32, payload: &[u8], caps: &[OwnedHandle]) {
    let mut buffer = [0; HEADER_SIZE + np::STATUS_BYTES];
    let Ok(len) = header(&mut buffer, wire.0, wire.1, op, 0, payload.len()) else {
        return;
    };
    buffer[HEADER_SIZE..len].copy_from_slice(payload);
    let Ok(mut message) = Message::new(&mut buffer) else {
        return;
    };
    let filled = message.set_len(len).is_ok()
        && caps
            .iter()
            .all(|cap| message.push_cap(cap.handle()).is_ok());
    if filled {
        let _ = token.reply(message);
    }
}

/// Whether more calls may wait, and whether the stack has something new to send.
/// `limited`: where capabilities with fewer rights lead, how many there have been, and what the user changed since.
fn serve_clients(
    clients: Endpoint,
    (limited, programs, allowed): (Endpoint, &mut u64, &Rights),
    link: &mut Option<Attached>,
    wake: Notification,
    waiting: &mut [Option<ReplyToken>; REQUESTS],
    doors: &mut Doors,
) -> Result<(bool, bool), Error> {
    let mut started_any = false;
    for _ in 0..REQUEST_BURST {
        let mut buffer = [0; HEADER_SIZE + np::NAME_MAX];
        let Some((message, token)) = next(clients, &mut buffer)? else {
            return Ok((false, started_any));
        };
        // No request carries capabilities. Unwanted ones would fill the table.
        message.caps().for_each(|cap| {
            let _ = cap.close();
        });
        let now = clock_get()?;
        let packet = Packet::decode(message.bytes())
            .ok()
            .filter(|p| (p.protocol, p.version, p.flags) == (np::PROTOCOL, np::VERSION, 0));
        let Some(packet) = packet else {
            fail(CLIENT, token, np::ERR_MALFORMED);
            continue;
        };
        let badge = token.badge()?;
        let same = |token: &&ReplyToken| token.badge() == Ok(badge);
        let own = waiting.iter().flatten().filter(same).count();
        let missing = |right| !allowed.allows(badge, right);
        let stack = link.as_mut().map(|link| &mut *link.stack);
        let started = match (packet.op, packet.payload) {
            (np::STATUS, []) => {
                let mut status = status(link);
                if badge != 0 {
                    // It names the machine, wherever it is.
                    status.mac = [0; 6];
                }
                if allowed.of(badge) == 0 {
                    // Programs say then that there is no network, instead of trying in vain.
                    status = np::Status::default();
                }
                answer(CLIENT, token, &status.encode(), &[]);
                continue;
            }
            (np::OPEN, &[a, b, c, d]) => {
                let kind = u32::from_le_bytes([a, b, c, d]);
                doors.open(stack, wake, token, (kind, badge), now);
                continue;
            }
            (np::LIMIT, &[a, b, c, d, e, f, g, h]) => {
                let rights = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
                match limit(limited, programs, badge, rights) {
                    Ok((badge, capability)) => {
                        answer(CLIENT, token, &badge.to_le_bytes(), &[capability]);
                    }
                    Err(code) => fail(CLIENT, token, code),
                }
                continue;
            }
            (np::CHANGE, words) if words.len() == 16 => {
                let word = |at: usize| u64_at(words, at).unwrap_or(0);
                let changed = match badge {
                    0 => allowed.set(word(0), word(8)),
                    _ => Err(np::ERR_RIGHT),
                };
                match changed {
                    Ok(()) => {
                        if let Some(stack) = stack {
                            stack.cut(word(0), now, &mut random);
                            // What tells the other side goes out at once.
                            started_any = true;
                        }
                        answer(CLIENT, token, &[], &[]);
                    }
                    Err(code) => fail(CLIENT, token, code),
                }
                continue;
            }
            (np::TRIED, &[a, b, c, d, e, f, g, h]) => {
                let program = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
                match badge {
                    0 => {
                        let tried = u32::from(allowed.has_tried(program));
                        answer(CLIENT, token, &tried.to_le_bytes(), &[]);
                    }
                    _ => fail(CLIENT, token, np::ERR_RIGHT),
                }
                continue;
            }
            // For the tests: it ends as if it had crashed.
            #[cfg(feature = "test-end")]
            (np::PING, &[192, 0, 2, 254, ..]) if badge == 0 => return Err(Error::PeerDead),
            (np::RESOLVE | np::PING, _) if badge != 0 && own >= PROGRAM_REQUESTS => {
                Err(np::ERR_BUSY)
            }
            (np::RESOLVE, _) if missing(np::rights::CONNECT) => Err(np::ERR_RIGHT),
            (np::PING, _) if missing(np::rights::PING) => Err(np::ERR_RIGHT),
            (np::RESOLVE, name @ [_, ..]) => stack.map_or(Err(np::ERR_OFFLINE), |stack| {
                let mut seed = [0; 8];
                match random(&mut seed) {
                    true => stack.resolve(name, seed, now),
                    false => Err(np::ERR_BUSY),
                }
            }),
            (np::PING, &[a, b, c, d, l0, l1, l2, l3]) => stack
                .map_or(Err(np::ERR_OFFLINE), |stack| {
                    stack.ping([a, b, c, d], u32::from_le_bytes([l0, l1, l2, l3]), now)
                }),
            _ => Err(np::ERR_MALFORMED),
        };
        match started {
            Ok(slot) => {
                waiting[slot] = Some(token);
                started_any = true;
            }
            Err(code) => fail(CLIENT, token, code),
        }
    }
    Ok((true, started_any))
}

/// A new capability with only `rights`, and its badge, which no other has.
fn limit(
    limited: Endpoint,
    programs: &mut u64,
    badge: u64,
    rights: u64,
) -> Result<(u64, OwnedHandle), u32> {
    if rights & !np::rights::ALL != 0 || rights & np::rights::ASK != 0 {
        return Err(np::ERR_MALFORMED);
    }
    if badge != 0 {
        return Err(np::ERR_RIGHT);
    }
    *programs += 1;
    let badge = *programs << np::rights::BITS | rights;
    limited
        .mint(rights::SEND, flags::TRANSFERABLE, badge)
        .map(|capability| (badge, capability))
        .map_err(|_| np::ERR_BUSY)
}

fn finish(token: ReplyToken, result: Result<Outcome, u32>) {
    match result {
        Ok(Outcome::Addresses(list, count)) => {
            answer(CLIENT, token, list[..count].as_flattened(), &[]);
        }
        Ok(Outcome::Echo(ns)) => answer(CLIENT, token, &ns.to_le_bytes(), &[]),
        // Ours, and never a client's.
        Ok(Outcome::Time(_)) => fail(CLIENT, token, np::ERR_MALFORMED),
        Err(code) => fail(CLIENT, token, code),
    }
}

/// `true`: more calls may wait.
fn serve_drivers(
    drivers: Endpoint,
    link: &mut Option<Attached>,
    wake: Notification,
    waiting: &mut [Option<ReplyToken>; REQUESTS],
    doors: &mut Doors,
    allowed: &Rights,
) -> Result<bool, Error> {
    let mut buffer = [0; HEADER_SIZE + nl::ATTACH_BYTES];
    let Some((message, token)) = next(drivers, &mut buffer)? else {
        return Ok(false);
    };
    let badge = token.badge()?;
    let mut caps = message.caps().map(OwnedHandle::from_received);
    let (memory, driver_wake, extra) = (caps.next(), caps.next(), caps.next());
    let rest = caps.count();
    let packet = Packet::decode(message.bytes())
        .ok()
        .filter(|p| (p.protocol, p.version, p.flags) == (nl::PROTOCOL, nl::VERSION, 0));
    let owner = link.as_ref().is_none_or(|link| link.badge == badge);
    match (packet, memory, driver_wake, extra, rest) {
        (Some(p), Some(memory), Some(driver_wake), None, 0) if p.op == nl::ATTACH => {
            if !owner {
                fail(DRIVER, token, nl::ERR_BUSY);
                return Ok(true);
            }
            drop_link(link, waiting, doors);
            match attach(p.payload, &memory, driver_wake, wake, badge) {
                Ok((mut attached, ours, bell)) => {
                    attached.stack.rights = allowed.clone();
                    // The driver goes on once it has both; frames may come from then on.
                    *link = Some(attached);
                    answer(DRIVER, token, &[], &[ours, bell]);
                }
                Err(code) => {
                    unmap();
                    fail(DRIVER, token, code);
                }
            }
        }
        (Some(p), None, None, None, 0) if p.op == nl::DETACH && p.payload.is_empty() => {
            if !owner {
                fail(DRIVER, token, nl::ERR_BUSY);
                return Ok(true);
            }
            drop_link(link, waiting, doors);
            answer(DRIVER, token, &[], &[]);
        }
        _ => fail(DRIVER, token, nl::ERR_MALFORMED),
    }
    Ok(true)
}

/// Ends the link and the requests that wait on it.
fn drop_link(
    link: &mut Option<Attached>,
    waiting: &mut [Option<ReplyToken>; REQUESTS],
    doors: &mut Doors,
) {
    *link = None;
    doors.offline();
    for token in waiting.iter_mut().filter_map(Option::take) {
        fail(CLIENT, token, np::ERR_OFFLINE);
    }
}

/// Maps both objects and starts the protocols. Returns also what the driver gets: our object,
/// read-only, and the notification that wakes us.
fn attach(
    payload: &[u8],
    memory: &OwnedHandle,
    driver_wake: OwnedHandle,
    wake: Notification,
    badge: u64,
) -> Result<(Attached, OwnedHandle, OwnedHandle), u32> {
    let request: &[u8; nl::ATTACH_BYTES] = payload.try_into().map_err(|_| nl::ERR_MALFORMED)?;
    let mac = [
        request[0], request[1], request[2], request[3], request[4], request[5],
    ];
    let mtu = u32_at(request, 8).unwrap_or(0);
    if mac[0] & 1 != 0
        || mac == [0; 6]
        || u16::from_le_bytes([request[6], request[7]]) != nl::ETHERNET
        || !(nl::MTU_MIN..=nl::MTU_MAX).contains(&mtu)
    {
        return Err(nl::ERR_MALFORMED);
    }
    let no_memory = |_| nl::ERR_NO_MEMORY;
    let mine = mem_create(nl::PAGES).map_err(no_memory)?;
    // SAFETY: both ranges are reserved for the link and free: the previous link is gone. No more than
    // its room is mapped, however large the driver's object is.
    unsafe {
        libtoren::mem_map_object(mine.handle(), libtoren::window(MINE_VA), true)
            .map_err(no_memory)?;
        let (at, pages) = (libtoren::window(THEIRS_VA), nl::PAGES as u32);
        libtoren::mem_map_object_part(memory.handle(), at, false, 0, pages)
            .map_err(|_| nl::ERR_MALFORMED)?;
    }
    // SAFETY: both objects are mapped, `BYTES` long, and unmapped only after the ring is gone.
    let ring = unsafe {
        Ring::new(
            libtoren::window(MINE_VA) as *mut u8,
            libtoren::window(THEIRS_VA) as *const u8,
        )
    };
    let share = |handle: Handle, rights| handle.derive(rights, flags::TRANSFERABLE);
    let ours = share(mine.handle(), rights::READ | rights::MAP).map_err(no_memory)?;
    let bell = share(wake.0, rights::SEND).map_err(no_memory)?;
    let mut random = [0; RANDOM];
    libtoren::random_fill(&mut random).map_err(no_memory)?;
    let now = clock_get().map_err(no_memory)?;
    Ok((
        Attached {
            port: Port {
                ring,
                wake: driver_wake,
                broken: false,
            },
            stack: Box::new(Stack::new(mac, mtu as usize, random, now)),
            badge,
            look: now,
            gone: false,
            _mine: mine,
        },
        ours,
        bell,
    ))
}

fn report(args: core::fmt::Arguments<'_>) {
    let mut line = alloc::string::String::new();
    if line.write_fmt(args).is_ok() {
        let _ = debug_write(&line);
    }
}
