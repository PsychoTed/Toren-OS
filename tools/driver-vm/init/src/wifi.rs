// SPDX-License-Identifier: MIT OR Apache-2.0
//! Joins the Wi-Fi network that Toren names, with `wpa_supplicant` doing the login.
//!
//! The virtual port `wifi` carries, from Toren: the length of a network name (a byte), the
//! name, the length of a password (a byte), the password. No password means an open network, no
//! name means leaving. Every message replaces the one before. [`HIDDEN`] added to the first length
//! says that the network hides its name; only then is the name sent out to look for it. The single
//! byte [`LOOK`] instead of all that asks what networks there are.
//!
//! To Toren: one byte, a [`Status`], whenever it changes, and once for every [`LOOK`] the byte
//! [`NETWORKS`] with what `nearby::encode` writes. The password is in memory only.

use crate::frames::{attribute, check, wifi_card};
use crate::nearby::{self, Nearby};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{collections::VecDeque, fs, thread};

const PROGRAM: &str = "/wpa_supplicant";
const CONTROL: &str = "/run/wpa";
const OURS: &str = "/run/driver-vm";

const HIDDEN: u8 = 0x80;
const LOOK: u8 = 0xff;
const NETWORKS: u8 = 0x80;
/// After this Toren gets what is known by then.
const LOOK_TIME: Duration = Duration::from_secs(10);
/// So old may the list be that the card made on its own when it started. `wpa_supplicant` forgets networks then.
const AHEAD_TIME: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
enum Status {
    /// The card is ready, and no network is asked for.
    Idle = 0,
    Joining = 1,
    Joined = 2,
    /// The access point did not accept the password. The guest keeps trying, less and less often.
    WrongPassword = 3,
    NotFound = 4,
    /// The name or the password is not one a network can have.
    BadRequest = 5,
    /// Linux has no Wi-Fi card, or not yet.
    NoCard = 6,
}

struct Network {
    name: Vec<u8>,
    password: Vec<u8>,
    hidden: bool,
}

/// What Toren asks for.
enum Request {
    Join(Network),
    Look,
}

impl Request {
    fn read(port: &mut fs::File) -> io::Result<Self> {
        let mut byte = || {
            let mut byte = [0];
            port.read_exact(&mut byte).map(|()| byte[0])
        };
        let first = byte()?;
        if first == LOOK {
            return Ok(Self::Look);
        }
        let mut text = |length: u8| {
            let mut text = vec![0; length.into()];
            port.read_exact(&mut text).map(|()| text)
        };
        let name = text(first & !HIDDEN)?;
        let length = text(1)?[0];
        Ok(Self::Join(Network {
            name,
            password: text(length)?,
            hidden: first & HIDDEN != 0,
        }))
    }
}

impl Network {
    /// The standard's limits, which also keep the password to what `wpa_supplicant` reads
    /// between quotation marks.
    fn is_valid(&self) -> bool {
        let printable = self
            .password
            .iter()
            .all(|byte| (b' '..=b'~').contains(byte));
        self.name.len() <= 32
            && (self.password.is_empty() || (8..=63).contains(&self.password.len()))
            && printable
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Event {
    About(Status),
    /// The card has listened on all channels.
    Looked,
}

/// A running `wpa_supplicant` for one card.
struct Login {
    card: String,
    process: Child,
    control: UnixDatagram,
    events: VecDeque<Event>,
    /// The search under way is only on the channels where the network was before.
    limited: bool,
}

impl Login {
    fn start(card: String) -> io::Result<Self> {
        let mut process = Command::new(PROGRAM)
            .args(["-Dnl80211", "-C", CONTROL, "-i", &card])
            .stdout(Stdio::null())
            .spawn()?;
        match Self::connect(&card) {
            Ok(control) => Ok(Self {
                card,
                process,
                control,
                events: VecDeque::new(),
                limited: false,
            }),
            Err(error) => {
                let _ = process.kill();
                let _ = process.wait();
                Err(error)
            }
        }
    }

    fn connect(card: &str) -> io::Result<UnixDatagram> {
        fs::create_dir_all("/run")?;
        let _ = fs::remove_file(OURS);
        let control = UnixDatagram::bind(OURS)?;
        control.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut tries = 0;
        while let Err(error) = control.connect(format!("{CONTROL}/{card}")) {
            tries += 1;
            if tries == 100 {
                return Err(error);
            }
            thread::sleep(Duration::from_millis(50));
        }
        Ok(control)
    }

    /// Waits for the next message. An event is put aside.
    fn hear(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut heard = [0; 4096];
        let length = self.control.recv(&mut heard)?;
        let heard = &heard[..length];
        if heard.first() == Some(&b'<') {
            self.events.extend(meaning(&String::from_utf8_lossy(heard)));
            return Ok(None);
        }
        Ok(Some(heard.to_vec()))
    }

    /// Sends a command and waits for the answer.
    fn ask(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
        self.control.send(command)?;
        loop {
            match self.hear()? {
                None => {}
                Some(answer) if answer == b"FAIL\n" => {
                    // Without its value, which may be the password.
                    let name = command.split(|byte| *byte == b'"').next().unwrap_or(b"");
                    let name = String::from_utf8_lossy(name).into_owned();
                    return Err(io::Error::other(format!("{name}: refused")));
                }
                Some(answer) => return Ok(answer),
            }
        }
    }

    fn join(&mut self, network: &Network) -> io::Result<()> {
        self.ask(b"REMOVE_NETWORK all")?;
        if !network.name.is_empty() {
            self.select(network)?;
        }
        // They belong to the network before.
        self.events.retain(|event| *event == Event::Looked);
        Ok(())
    }

    fn select(&mut self, network: &Network) -> io::Result<()> {
        // The card listens on all channels for some seconds. The name was picked from a list, so the channels are known.
        let mut channels = Vec::new();
        self.networks(|answer| nearby::channels(answer, &network.name, &mut channels))?;
        self.ask(b"ADD_NETWORK")?;
        let name: String = network.name.iter().map(|b| format!("{b:02x}")).collect();
        self.ask(format!("SET_NETWORK 0 ssid {name}").as_bytes())?;
        if network.hidden {
            // Calls the network by its name, which everybody nearby can hear.
            self.ask(b"SET_NETWORK 0 scan_ssid 1")?;
        }
        if network.password.is_empty() {
            self.ask(b"SET_NETWORK 0 key_mgmt NONE")?;
        } else {
            self.ask(b"SET_NETWORK 0 key_mgmt SAE WPA-PSK-SHA256 WPA-PSK")?;
            // No WEP, no TKIP; protected management frames where the network has them.
            self.ask(b"SET_NETWORK 0 proto RSN")?;
            self.ask(b"SET_NETWORK 0 pairwise CCMP")?;
            self.ask(b"SET_NETWORK 0 ieee80211w 1")?;
            let command = [b"SET_NETWORK 0 psk \"", &network.password[..], b"\""].concat();
            self.ask(&command)?;
        }
        // Only the next search is limited to them: if the network has moved, the one after finds it.
        let mut command = "SELECT_NETWORK 0".to_owned();
        for (number, channel) in channels.iter().enumerate() {
            command += if number == 0 { " freq=" } else { "," };
            command += &channel.to_string();
        }
        self.ask(command.as_bytes())?;
        self.limited = !channels.is_empty();
        Ok(())
    }

    /// The networks that the card has heard. An answer has room for some of them.
    fn nearby(&mut self) -> io::Result<Vec<Nearby>> {
        let mut found = Vec::new();
        self.networks(|answer| nearby::parse(answer, &mut found))?;
        Ok(found)
    }

    /// Hands every answer about the networks to `read`, which says the last id in it.
    fn networks(&mut self, mut read: impl FnMut(&str) -> Option<u32>) -> io::Result<()> {
        let mut next = 0;
        loop {
            let command = format!("BSS RANGE={next}- MASK={}", nearby::FIELDS);
            let answer = self.ask(command.as_bytes())?;
            match read(&String::from_utf8_lossy(&answer)) {
                Some(last) if last >= next => next = last.saturating_add(1),
                _ => return Ok(()),
            }
        }
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// An event is `<LEVEL>NAME DETAILS`.
fn meaning(event: &str) -> Option<Event> {
    let (_, event) = event.split_once('>')?;
    let (name, details) = event.split_once(' ').unwrap_or((event, ""));
    let status = match name {
        "CTRL-EVENT-SCAN-RESULTS" | "CTRL-EVENT-SCAN-FAILED" => return Some(Event::Looked),
        "CTRL-EVENT-CONNECTED" => Some(Status::Joined),
        "CTRL-EVENT-DISCONNECTED" => Some(Status::Joining),
        "CTRL-EVENT-NETWORK-NOT-FOUND" => Some(Status::NotFound),
        "CTRL-EVENT-SSID-TEMP-DISABLED" if details.contains("reason=WRONG_KEY") => {
            Some(Status::WrongPassword)
        }
        // WPA3 (authentication type 3) says so itself: "challenge failure", status 15.
        "CTRL-EVENT-AUTH-REJECT"
            if details.contains("auth_type=3 ") && details.ends_with("status_code=15") =>
        {
            Some(Status::WrongPassword)
        }
        _ => None,
    };
    status.map(Event::About)
}

fn without_login() -> Status {
    match wifi_card() {
        Some(_) => Status::Idle,
        None => Status::NoCard,
    }
}

/// Returns only when the port fails.
pub fn serve(port: fs::File) -> io::Error {
    let mut wifi = Wifi {
        port,
        network: None,
        login: None,
        told: None,
        looking: None,
        missed: false,
        ahead: true,
        heard: None,
    };
    loop {
        if let Err(error) = wifi.step() {
            // The login program ended or stopped answering: once more from the start. A broken
            // port fails here again.
            println!("driver-vm: wifi: {error}");
            wifi.login = None;
            thread::sleep(Duration::from_secs(1));
            if let Err(error) = wifi.tell(without_login()) {
                return error;
            }
        }
    }
}

struct Wifi {
    port: fs::File,
    network: Option<Network>,
    login: Option<Login>,
    /// The last status that Toren got.
    told: Option<Status>,
    /// Toren waits for the networks in reach until then.
    looking: Option<Instant>,
    /// One search has missed the network. It may have started before the network was named, or have
    /// been unlucky, so there is another one before Toren hears of it.
    missed: bool,
    /// The card has not listened yet. It does so once on its own, sending nothing, so that there is a list when the
    /// user wants one.
    ahead: bool,
    /// When it had done that. The list is good for one [`LOOK`]; the next one is a search.
    heard: Option<Instant>,
}

impl Wifi {
    fn tell(&mut self, status: Status) -> io::Result<()> {
        if self.told != Some(status) {
            println!("driver-vm: wifi {status:?}");
            self.port.write_all(&[status as u8])?;
            self.told = Some(status);
        }
        Ok(())
    }

    fn tell_nearby(&mut self) -> io::Result<()> {
        if self.looking.take().is_none() {
            return Ok(());
        }
        let found = match &mut self.login {
            Some(login) => login.nearby()?,
            None => Vec::new(),
        };
        println!("driver-vm: wifi networks: {}", found.len());
        let list = [vec![NETWORKS], nearby::encode(found)].concat();
        self.port.write_all(&list)
    }

    fn step(&mut self) -> io::Result<()> {
        if self
            .login
            .as_ref()
            .is_some_and(|login| attribute(&login.card, "ifindex").is_none())
        {
            self.login = None;
            (self.ahead, self.heard) = (true, None);
        }
        if self.looking.is_some_and(|end| Instant::now() >= end) {
            self.tell_nearby()?;
        }
        if self.login.is_none() && (self.ahead || self.network.is_some() || self.looking.is_some())
        {
            match wifi_card() {
                Some(card) => self.start_login(card)?,
                None => self.tell_nearby()?,
            }
        }
        if self.login.is_none() && self.told != Some(Status::BadRequest) {
            self.tell(without_login())?;
        }
        let mut waiting = [
            Some(self.port.as_raw_fd()),
            self.login.as_ref().map(|login| login.control.as_raw_fd()),
        ]
        .map(|fd| libc::pollfd {
            fd: fd.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        });
        // Not long, to look for the card again.
        let time = if self.told == Some(Status::NoCard) {
            100
        } else {
            1000
        };
        // SAFETY: two valid entries.
        check(unsafe { libc::poll(waiting.as_mut_ptr(), 2, time) })?;
        if waiting[0].revents & libc::POLLHUP != 0 {
            // Nobody at the other end; the network stays.
            thread::sleep(Duration::from_millis(100));
        } else if waiting[0].revents != 0 {
            match Request::read(&mut self.port)? {
                Request::Join(network) => self.join(network)?,
                Request::Look => {
                    self.looking = Some(Instant::now() + LOOK_TIME);
                    let heard = self.heard.take();
                    if heard.is_some_and(|heard| heard.elapsed() < AHEAD_TIME) {
                        self.tell_nearby()?;
                    } else if let Some(login) = &mut self.login {
                        // Busy means that it is looking already.
                        login.ask(b"SCAN")?;
                    }
                }
            }
        }
        if waiting[1].revents != 0
            && let Some(login) = &mut self.login
        {
            login.hear()?;
        }
        self.events()
    }

    fn start_login(&mut self, card: String) -> io::Result<()> {
        // Once: a card that cannot is left alone until somebody asks.
        let ahead = std::mem::take(&mut self.ahead);
        let mut login = Login::start(card)?;
        login.ask(b"ATTACH")?;
        // A card that saves power sleeps between two packets, and answers can come late (DOS-249).
        match login.ask(b"SET ps 0") {
            Ok(_) => println!("driver-vm: wifi power saving off"),
            Err(error) => println!("driver-vm: wifi power saving stays: {error}"),
        }
        if self.looking.is_some() {
            login.ask(b"SCAN")?;
        } else if ahead && self.network.is_none() {
            login.ask(b"SCAN passive=1")?;
        }
        let mut status = Status::Idle;
        self.missed = false;
        if let Some(network) = &self.network {
            login.join(network)?;
            status = Status::Joining;
        }
        self.login = Some(login);
        self.tell(status)
    }

    fn join(&mut self, wanted: Network) -> io::Result<()> {
        // Told anew even if it is the same as for the network before.
        self.told = None;
        if !wanted.is_valid() {
            return self.tell(Status::BadRequest);
        }
        self.missed = false;
        let leave = wanted.name.is_empty();
        if let Some(login) = &mut self.login {
            login.join(&wanted)?;
        }
        self.network = (!leave).then_some(wanted);
        let status = match self.login {
            // The next step starts the login and says so.
            None if !leave && wifi_card().is_some() => return Ok(()),
            None => without_login(),
            Some(_) if leave => Status::Idle,
            Some(_) => Status::Joining,
        };
        self.tell(status)
    }

    fn events(&mut self) -> io::Result<()> {
        while let Some(event) = self.login.as_mut().and_then(|l| l.events.pop_front()) {
            match event {
                Event::Looked if self.looking.is_none() && self.network.is_none() => {
                    self.heard = Some(Instant::now());
                }
                Event::Looked => self.tell_nearby()?,
                // Trying again after a wrong password is not news.
                Event::About(Status::Joining) if self.told == Some(Status::WrongPassword) => {}
                Event::About(_) if self.network.is_none() => {}
                Event::About(Status::NotFound)
                    if !self.missed || self.login.as_ref().is_some_and(|l| l.limited) =>
                {
                    if let Some(login) = &mut self.login {
                        self.missed = !std::mem::take(&mut login.limited);
                        login.ask(b"SCAN")?;
                    }
                }
                Event::About(status) => self.tell(status)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events() {
        let said = |event| meaning(event);
        assert_eq!(
            said("<3>CTRL-EVENT-CONNECTED - Connection to 02"),
            Some(Event::About(Status::Joined))
        );
        assert_eq!(
            said("<3>CTRL-EVENT-NETWORK-NOT-FOUND "),
            Some(Event::About(Status::NotFound))
        );
        let wrong = "<3>CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"x\" reason=WRONG_KEY";
        assert_eq!(said(wrong), Some(Event::About(Status::WrongPassword)));
        let wrong = "<3>CTRL-EVENT-AUTH-REJECT 02 auth_type=3 auth_transaction=2 status_code=15";
        assert_eq!(said(wrong), Some(Event::About(Status::WrongPassword)));
        assert_eq!(said("<3>CTRL-EVENT-SCAN-RESULTS "), Some(Event::Looked));
        assert_eq!(said("OK\n"), None);
    }

    #[test]
    fn limits() {
        let valid = |name: &[u8], password: &[u8]| {
            let network = Network {
                name: name.into(),
                password: password.into(),
                hidden: false,
            };
            network.is_valid()
        };
        assert!(valid(b"home", b"correct horse"));
        assert!(valid(b"home", b"with \" in it"));
        assert!(valid(b"open", b""));
        assert!(!valid(&[b'x'; 33], b""));
        assert!(!valid(b"home", b"short"));
        assert!(!valid(b"home", &[b'x'; 64]));
        assert!(!valid(b"home", b"line\nbreak"));
    }
}
