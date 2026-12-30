// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system side: the two endpoints, the shared memory of every stream and the event loop.
//!
//! The kernel starts it with:
//! * `sound`: RECEIVE, the programs that play or set the volume (`../../sound-protocol.rs`);
//! * `sound-link`: RECEIVE, what has a sound controller;
//! * `settings-read`, if there are settings: the volume of the last time. Who changes the volume saves it, not this service.
//!
//! One thread sleeps on one notification. The controller is the clock: its driver signals when it has taken a period.

use crate::mixer::{Fate, Mixer, STREAMS};
use crate::protocol::{self as sp, Volume, rights as may};
use crate::ring::{BYTES, PAGES, PLAYING, Reader, SIGNAL, Writer};
use crate::silent::Silent;
use core::fmt::Write;
use libtoren::startup::Startup;
use libtoren::wire::{HEADER_SIZE, Packet, header, u32_at, u64_at};
use libtoren::{
    Deadline, Endpoint, Error, Message, Notification, OwnedHandle, ReplyToken, clock_get,
    debug_write, flags, mem_create, mem_map_object, mem_map_object_part, rights,
};
use toren_settings::{Client, Key, Value};

const CALLS: u64 = 1;
/// Where the objects of the controller (place 0) and of the streams are: ours, and the other side's half a place behind.
const PLACES: u64 = 0x3000_0000;
const PLACE: u64 = 0x10_0000;
const _: () = assert!(BYTES as u64 <= PLACE / 2);
/// Streams of one program, of all [`STREAMS`].
const PROGRAM_STREAMS: usize = 4;
/// Calls answered before the sound gets its turn.
const CALL_BURST: usize = 4;
/// How often to look whether the programs and the driver still run. They can end without a word.
const LOOK_NS: u64 = 1_000_000_000;
const SETTINGS_NS: u64 = 2_000_000_000;

pub fn run(start: Startup<'_>) -> u32 {
    let (Some(clients), Some(drivers)) =
        (start.capability("sound"), start.capability("sound-link"))
    else {
        report(format_args!(
            "sound-service: FAIL missing sound or sound-link endpoint\n"
        ));
        return 1;
    };
    let volume = start
        .capability("settings-read")
        .and_then(|settings| saved(Client(Endpoint(settings))))
        .unwrap_or(Volume::FIRST);
    // How many apps the kernel started before this service, which is not the first one then. A kernel that says something else:
    // nobody hears any of them.
    let before = start.args().strip_prefix("apps=").map(str::parse);
    let before = before.and_then(Result::ok).unwrap_or(u64::MAX);
    match serve(Endpoint(clients), Endpoint(drivers), volume, before) {
        Ok(()) => 0,
        Err(error) => {
            report(format_args!("sound-service: FAIL {error:?}\n"));
            1
        }
    }
}

fn saved(settings: Client) -> Option<Volume> {
    let deadline = Deadline::At(clock_get().ok()?.saturating_add(SETTINGS_NS));
    let get = |key| settings.get(key, deadline).ok().map(|(value, _)| value);
    match (get(Key::SoundVolume)?, get(Key::SoundMuted)?) {
        (Value::SoundVolume(percent), Value::SoundMuted(muted)) => Some(Volume { percent, muted }),
        _ => None,
    }
}

/// The far end of a ring.
struct Peer {
    badge: u64,
    wake: OwnedHandle,
    _mine: OwnedHandle,
}

impl Peer {
    fn signal(&self) -> bool {
        Notification(self.wake.handle()).signal(SIGNAL).is_ok()
    }

    fn is_there(&self) -> bool {
        Notification(self.wake.handle()).is_heard()
    }
}

struct Controller {
    peer: Peer,
    writer: Writer,
    period: u32,
}

struct Service {
    wake: Notification,
    /// Where the capabilities lead that only play, and how many there have been.
    players: Endpoint,
    player_count: u64,
    volume: Volume,
    mixer: Mixer,
    streams: [Option<Reader>; STREAMS],
    programs: [Option<Peer>; STREAMS],
    silent: Silent,
    controller: Option<Controller>,
}

fn serve(
    clients: Endpoint,
    drivers: Endpoint,
    volume: Volume,
    apps_before: u64,
) -> Result<(), Error> {
    let bell = Notification::create()?;
    let wake = Notification(bell.handle());
    clients.bind(Some((wake, CALLS)))?;
    drivers.bind(Some((wake, CALLS)))?;
    // The kernel's endpoint cannot be used to make capabilities, so those that only play lead to one of our own.
    let own = Endpoint::create()?;
    let players = Endpoint(own.handle());
    players.bind(Some((wake, CALLS)))?;
    let mut service = Service {
        wake,
        players,
        player_count: 0,
        volume,
        mixer: Mixer::new(volume),
        streams: [const { None }; STREAMS],
        programs: [const { None }; STREAMS],
        silent: Silent::new(apps_before),
        controller: None,
    };
    let mut look = 0;
    loop {
        let now = clock_get()?;
        if now >= look {
            look = now.saturating_add(LOOK_NS);
            service.look();
        }
        service.mix();
        let mut again = false;
        for (endpoint, driver) in [(drivers, true), (clients, false), (players, false)] {
            again |= service.answer(endpoint, driver)?;
        }
        // Nobody can go away while nobody is there.
        let idle = service.controller.is_none() && service.programs.iter().all(Option::is_none);
        let deadline = match (again, idle) {
            (true, _) => Deadline::Now,
            (false, true) => Deadline::Never,
            (false, false) => Deadline::At(look),
        };
        match wake.wait(deadline) {
            Ok(_) | Err(Error::TimedOut | Error::WouldBlock) => {}
            Err(error) => return Err(error),
        }
    }
}

impl Service {
    fn mix(&mut self) {
        let Some(controller) = &mut self.controller else {
            return;
        };
        let mut fates = [Fate::Waits; STREAMS];
        let silent = self.programs.each_ref().map(|program| {
            let badge = program.as_ref().map_or(0, |program| program.badge);
            self.silent.has(badge)
        });
        let mixed = self.mixer.mix(
            (&mut self.streams, &silent),
            &mut fates,
            self.volume,
            &mut controller.writer,
            controller.period,
        );
        let fine = match mixed {
            Ok(false) => true,
            Ok(true) => {
                let playing = if self.mixer.running() { PLAYING } else { 0 };
                controller.writer.set_flags(playing);
                controller.peer.signal()
            }
            Err(_) => false,
        };
        if !fine {
            self.lose_controller("is gone or broke the protocol");
        }
        for (slot, fate) in fates.into_iter().enumerate() {
            let there = match fate {
                Fate::Waits => true,
                Fate::Took => self.programs[slot].as_ref().is_some_and(Peer::signal),
                Fate::Over => false,
            };
            if !there {
                self.end(slot);
            }
        }
    }

    fn look(&mut self) {
        if self.controller.as_ref().is_some_and(|c| !c.peer.is_there()) {
            self.lose_controller("has ended");
        }
        for slot in 0..STREAMS {
            if self.programs[slot].as_ref().is_some_and(|p| !p.is_there()) {
                self.end(slot);
            }
        }
    }

    /// What the programs play waits until there is another.
    fn lose_controller(&mut self, why: &str) {
        if self.controller.take().is_some() {
            unmap(0);
            self.mixer.stop();
            report(format_args!(
                "sound-service: the controller's driver {why}\n"
            ));
        }
    }

    fn end(&mut self, slot: usize) {
        if self.streams[slot].take().is_some() {
            unmap(slot + 1);
        }
        self.programs[slot] = None;
    }

    /// `true`: more calls may wait.
    fn answer(&mut self, endpoint: Endpoint, driver: bool) -> Result<bool, Error> {
        let wire = if driver {
            (sp::LINK_PROTOCOL, sp::LINK_VERSION)
        } else {
            (sp::PROTOCOL, sp::VERSION)
        };
        for _ in 0..CALL_BURST {
            let mut buffer = [0; HEADER_SIZE + 9];
            let mut message = Message::new(&mut buffer)?;
            let token = match endpoint.recv(&mut message, Deadline::Now) {
                Ok(token) => token,
                Err(Error::TimedOut | Error::WouldBlock | Error::PeerDead) => return Ok(false),
                Err(error) => return Err(error),
            };
            let badge = token.badge()?;
            let mut caps = message.caps().map(OwnedHandle::from_received);
            let shared = (caps.next(), caps.next(), caps.count() == 0);
            let packet = Packet::decode(message.bytes())
                .ok()
                .filter(|p| (p.protocol, p.version, p.flags) == (wire.0, wire.1, 0));
            let Some(packet) = packet else {
                fail(wire, token, sp::ERR_MALFORMED);
                continue;
            };
            let result = match (driver, packet.op, shared, packet.payload) {
                (true, sp::ATTACH, (Some(memory), Some(wake), true), payload @ [_, _, _, _]) => {
                    self.attach(badge, &memory, wake, u32_at(payload, 0).unwrap_or(0))
                }
                (false, sp::PLAY, (Some(memory), Some(wake), true), []) => {
                    self.play(badge, &memory, wake)
                }
                (false, sp::PLAYER, (None, None, _), []) => match self.player(badge) {
                    Ok((badge, player)) => {
                        send(wire, token, sp::OK, &badge.to_le_bytes(), &[player]);
                        continue;
                    }
                    Err(code) => Err(code),
                },
                (false, sp::SILENCE, (None, None, _), &[ref player @ .., silent @ 0..=1])
                    if player.len() == 8 =>
                {
                    let player = u64_at(player, 0).unwrap_or(0);
                    match self.silence(badge, player, silent == 1) {
                        Ok(()) => {
                            send(wire, token, sp::OK, &[], &[]);
                            continue;
                        }
                        Err(code) => Err(code),
                    }
                }
                // For the tests: it ends as if it had crashed.
                #[cfg(feature = "test-end")]
                (false, sp::SET_VOLUME, _, &[13, _]) if badge == 0 => return Err(Error::PeerDead),
                (false, sp::VOLUME, (None, None, _), []) => {
                    let [percent, muted] = self.volume.encode();
                    let state = [percent, muted, self.controller.is_some().into()];
                    send(wire, token, sp::OK, &state, &[]);
                    continue;
                }
                (false, sp::SET_VOLUME, (None, None, _), &[percent, muted]) => {
                    match Volume::decode([percent, muted]) {
                        _ if !may::allows(badge, may::SET_VOLUME) => Err(sp::ERR_RIGHT),
                        None => Err(sp::ERR_MALFORMED),
                        Some(volume) => {
                            self.volume = volume;
                            send(wire, token, sp::OK, &[], &[]);
                            continue;
                        }
                    }
                }
                _ => Err(sp::ERR_MALFORMED),
            };
            match result {
                Ok(caps) => send(wire, token, sp::OK, &[], &caps),
                Err(code) => fail(wire, token, code),
            }
        }
        Ok(true)
    }

    fn attach(
        &mut self,
        badge: u64,
        memory: &OwnedHandle,
        driver: OwnedHandle,
        period: u32,
    ) -> Result<[OwnedHandle; 2], u32> {
        if !(sp::PERIOD_MIN..=sp::PERIOD_MAX).contains(&period) {
            return Err(sp::ERR_MALFORMED);
        }
        if self
            .controller
            .as_ref()
            .is_some_and(|c| c.peer.badge != badge)
        {
            return Err(sp::ERR_BUSY);
        }
        self.lose_controller("connects again");
        let (peer, [mine, theirs], answer) = map(0, badge, memory, driver, self.wake)?;
        // SAFETY: `map` mapped both, zeroed, and they stay until the controller is taken away.
        let writer = unsafe { Writer::new(mine, theirs) };
        self.controller = Some(Controller {
            peer,
            writer,
            period,
        });
        report(format_args!(
            "sound-service: there is a controller, {period} frames at a time\n"
        ));
        Ok(answer)
    }

    fn play(
        &mut self,
        badge: u64,
        memory: &OwnedHandle,
        program: OwnedHandle,
    ) -> Result<[OwnedHandle; 2], u32> {
        if !may::allows(badge, may::PLAY) {
            return Err(sp::ERR_RIGHT);
        }
        let own = self.programs.iter().flatten().filter(|p| p.badge == badge);
        if badge != 0 && own.count() >= PROGRAM_STREAMS {
            return Err(sp::ERR_BUSY);
        }
        let slot = self.streams.iter().position(Option::is_none);
        let slot = slot.ok_or(sp::ERR_BUSY)?;
        let (peer, [mine, theirs], answer) = map(slot + 1, badge, memory, program, self.wake)?;
        // SAFETY: as in `attach`, until the stream ends.
        self.streams[slot] = Some(unsafe { Reader::new(mine, theirs) });
        self.programs[slot] = Some(peer);
        Ok(answer)
    }

    fn player(&mut self, badge: u64) -> Result<(u64, OwnedHandle), u32> {
        if badge != 0 {
            return Err(sp::ERR_RIGHT);
        }
        self.player_count += 1;
        let badge = may::PLAYER | self.player_count << 8 | may::PLAY;
        let given = rights::SEND | rights::GRANT;
        let player = self.players.mint(given, flags::TRANSFERABLE, badge);
        player
            .map(|player| (badge, player))
            .map_err(|_| sp::ERR_BUSY)
    }

    fn silence(&mut self, badge: u64, player: u64, silent: bool) -> Result<(), u32> {
        if badge != 0 {
            return Err(sp::ERR_RIGHT);
        }
        self.silent.set(player, silent)
    }
}

/// Maps a new object of ours and the other side's at a free place. Answers what the other side gets, too: our object,
/// read-only, and the notification that wakes us.
#[allow(clippy::type_complexity)]
fn map(
    place: usize,
    badge: u64,
    memory: &OwnedHandle,
    peer: OwnedHandle,
    wake: Notification,
) -> Result<(Peer, [*mut u8; 2], [OwnedHandle; 2]), u32> {
    let [mine_at, theirs_at] = windows(place);
    let mapped = || -> Result<_, Error> {
        let mine = mem_create(PAGES)?;
        let answer = [
            mine.handle()
                .derive(rights::READ | rights::MAP, flags::TRANSFERABLE)?,
            wake.0.derive(rights::SEND, flags::TRANSFERABLE)?,
        ];
        // SAFETY: both ranges are this place's, and it is free. No more than its room is mapped, however large the other
        // object is.
        unsafe {
            mem_map_object(mine.handle(), mine_at, true)?;
            mem_map_object_part(memory.handle(), theirs_at, false, 0, PAGES as u32)?;
        }
        Ok((mine, answer))
    };
    match mapped() {
        Ok((mine, answer)) => Ok((
            Peer {
                badge,
                wake: peer,
                _mine: mine,
            },
            [mine_at as *mut u8, theirs_at as *mut u8],
            answer,
        )),
        Err(_) => {
            unmap(place);
            Err(sp::ERR_NO_MEMORY)
        }
    }
}

fn windows(place: usize) -> [u64; 2] {
    let at = libtoren::window(PLACES + place as u64 * PLACE);
    [at, at + PLACE / 2]
}

/// Only when no ring uses the place.
fn unmap(place: usize) {
    for at in windows(place) {
        // SAFETY: only the ring used the range, and it is gone or never existed. Pages that are not mapped are skipped.
        let _ = unsafe { libtoren::mem_unmap(at, BYTES as u64) };
    }
}

fn fail(wire: (u16, u16), token: ReplyToken, code: u32) {
    send(wire, token, sp::FAILURE, &code.to_le_bytes(), &[]);
}

/// The capabilities move to the caller. One that is gone, or that left no room for the answer, gets none.
fn send(wire: (u16, u16), mut token: ReplyToken, op: u32, payload: &[u8], caps: &[OwnedHandle]) {
    let mut buffer = [0; HEADER_SIZE + 8];
    let Ok(length) = header(&mut buffer, wire.0, wire.1, op, 0, payload.len()) else {
        return;
    };
    buffer[HEADER_SIZE..length].copy_from_slice(payload);
    let Ok(mut message) = Message::new(&mut buffer) else {
        return;
    };
    let filled = message.set_len(length).is_ok()
        && caps
            .iter()
            .all(|cap| message.push_cap(cap.handle()).is_ok());
    if filled {
        let _ = token.reply(message);
    }
}

fn report(text: core::fmt::Arguments<'_>) {
    struct Console;
    impl Write for Console {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            debug_write(text).map(|_| ()).map_err(|_| core::fmt::Error)
        }
    }
    let _ = Console.write_fmt(text);
}
