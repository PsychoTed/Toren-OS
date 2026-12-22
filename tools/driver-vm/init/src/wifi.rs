// SPDX-License-Identifier: MIT OR Apache-2.0
//! Joins the Wi-Fi network that Toren names, with `wpa_supplicant` doing the login.
//!
//! The virtual port `wifi` carries, from Toren: the length of a network name (a byte), the
//! name, the length of a password (a byte), the password. No password means an open network, no
//! name means leaving. Every message replaces the one before. To Toren: one byte, a [`Status`],
//! whenever it changes. The password is in memory only.

use crate::frames::{attribute, check};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::process::{Child, Command, Stdio};
use std::{fs, thread, time::Duration};

const PROGRAM: &str = "/wpa_supplicant";
const CONTROL: &str = "/run/wpa";
const OURS: &str = "/run/driver-vm";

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
}

impl Network {
    fn read(port: &mut fs::File) -> io::Result<Self> {
        let mut text = || {
            let mut length = [0];
            port.read_exact(&mut length)?;
            let mut text = vec![0; length[0].into()];
            port.read_exact(&mut text)?;
            Ok::<_, io::Error>(text)
        };
        Ok(Self {
            name: text()?,
            password: text()?,
        })
    }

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

/// A running `wpa_supplicant` for one card.
struct Login {
    card: String,
    process: Child,
    control: UnixDatagram,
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

    /// Sends a command. Events that come before the answer belong to the network before.
    fn ask(&self, command: &[u8]) -> io::Result<()> {
        self.control.send(command)?;
        let mut answer = [0; 4096];
        loop {
            let length = self.control.recv(&mut answer)?;
            match &answer[..length] {
                [b'<', ..] => {}
                b"FAIL\n" => {
                    // Without its value, which may be the password.
                    let name = command.split(|byte| *byte == b'"').next().unwrap_or(b"");
                    let name = String::from_utf8_lossy(name).into_owned();
                    return Err(io::Error::other(format!("{name}: refused")));
                }
                _ => return Ok(()),
            }
        }
    }

    fn join(&self, network: &Network) -> io::Result<()> {
        self.ask(b"REMOVE_NETWORK all")?;
        if network.name.is_empty() {
            return Ok(());
        }
        self.ask(b"ADD_NETWORK")?;
        let name: String = network.name.iter().map(|b| format!("{b:02x}")).collect();
        self.ask(format!("SET_NETWORK 0 ssid {name}").as_bytes())?;
        // Also find networks that hide their name.
        self.ask(b"SET_NETWORK 0 scan_ssid 1")?;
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
        self.ask(b"SELECT_NETWORK 0")
    }

    /// What the next event says about the network, if it says something.
    fn event(&self) -> io::Result<Option<Status>> {
        let mut event = [0; 4096];
        let length = self.control.recv(&mut event)?;
        Ok(meaning(&String::from_utf8_lossy(&event[..length])))
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// An event is `<LEVEL>NAME DETAILS`.
fn meaning(event: &str) -> Option<Status> {
    let (_, event) = event.split_once('>')?;
    let (name, details) = event.split_once(' ').unwrap_or((event, ""));
    match name {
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
    }
}

fn wifi_card() -> Option<String> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/net")
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| fs::exists(format!("/sys/class/net/{name}/phy80211")).unwrap_or(false))
        .collect();
    names.sort();
    names.into_iter().next()
}

fn without_login() -> Status {
    match wifi_card() {
        Some(_) => Status::Idle,
        None => Status::NoCard,
    }
}

/// Returns only when the port fails.
pub fn serve(mut port: fs::File) -> io::Error {
    let mut network: Option<Network> = None;
    let mut login: Option<Login> = None;
    let mut told = None;
    loop {
        if let Err(error) = step(&mut port, &mut network, &mut login, &mut told) {
            // The login program ended or stopped answering: once more from the start. A broken
            // port fails here again.
            println!("driver-vm: wifi: {error}");
            login = None;
            thread::sleep(Duration::from_secs(1));
            if let Err(error) = tell(&mut port, &mut told, without_login()) {
                return error;
            }
        }
    }
}

fn tell(port: &mut fs::File, told: &mut Option<Status>, status: Status) -> io::Result<()> {
    if *told != Some(status) {
        println!("driver-vm: wifi {status:?}");
        port.write_all(&[status as u8])?;
        *told = Some(status);
    }
    Ok(())
}

fn step(
    port: &mut fs::File,
    network: &mut Option<Network>,
    login: &mut Option<Login>,
    told: &mut Option<Status>,
) -> io::Result<()> {
    if login
        .as_ref()
        .is_some_and(|login| attribute(&login.card, "ifindex").is_none())
    {
        *login = None;
    }
    if let (None, Some(wanted), Some(card)) = (&login, &network, wifi_card()) {
        let started = Login::start(card)?;
        started.ask(b"ATTACH")?;
        // A card that saves power sleeps between two packets, and answers can come late (DOS-249).
        match started.ask(b"SET ps 0") {
            Ok(()) => println!("driver-vm: wifi power saving off"),
            Err(error) => println!("driver-vm: wifi power saving stays: {error}"),
        }
        started.join(wanted)?;
        *login = Some(started);
        tell(port, told, Status::Joining)?;
    }
    if login.is_none() && *told != Some(Status::BadRequest) {
        tell(port, told, without_login())?;
    }
    let mut waiting = [
        Some(port.as_raw_fd()),
        login.as_ref().map(|login| login.control.as_raw_fd()),
    ]
    .map(|fd| libc::pollfd {
        fd: fd.unwrap_or(-1),
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: two valid entries. A second at most, to look for the card again.
    check(unsafe { libc::poll(waiting.as_mut_ptr(), 2, 1000) })?;
    if waiting[0].revents & libc::POLLHUP != 0 {
        // Nobody at the other end; the network stays.
        thread::sleep(Duration::from_millis(100));
    } else if waiting[0].revents != 0 {
        let wanted = Network::read(port)?;
        // Told anew even if it is the same as for the network before.
        *told = None;
        if !wanted.is_valid() {
            return tell(port, told, Status::BadRequest);
        }
        let leave = wanted.name.is_empty();
        if let Some(login) = login {
            login.join(&wanted)?;
        }
        *network = (!leave).then_some(wanted);
        if !leave && login.is_none() && wifi_card().is_some() {
            // The next step starts the login and says so.
            return Ok(());
        }
        let status = match login {
            None => without_login(),
            Some(_) if leave => Status::Idle,
            Some(_) => Status::Joining,
        };
        return tell(port, told, status);
    }
    if waiting[1].revents != 0
        && let Some(login) = login
        && let Some(status) = login.event()?
    {
        // Trying again after a wrong password is not news.
        if network.is_some() && !(status == Status::Joining && *told == Some(Status::WrongPassword))
        {
            tell(port, told, status)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events() {
        let said = |event| meaning(event);
        assert_eq!(
            said("<3>CTRL-EVENT-CONNECTED - Connection to 02"),
            Some(Status::Joined)
        );
        assert_eq!(
            said("<3>CTRL-EVENT-NETWORK-NOT-FOUND "),
            Some(Status::NotFound)
        );
        let wrong = "<3>CTRL-EVENT-SSID-TEMP-DISABLED id=0 ssid=\"x\" reason=WRONG_KEY";
        assert_eq!(said(wrong), Some(Status::WrongPassword));
        let wrong = "<3>CTRL-EVENT-AUTH-REJECT 02 auth_type=3 auth_transaction=2 status_code=15";
        assert_eq!(said(wrong), Some(Status::WrongPassword));
        assert_eq!(said("<3>CTRL-EVENT-SCAN-RESULTS "), None);
        assert_eq!(said("OK\n"), None);
    }

    #[test]
    fn limits() {
        let valid = |name: &[u8], password: &[u8]| {
            let network = Network {
                name: name.into(),
                password: password.into(),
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
