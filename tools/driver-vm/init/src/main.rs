// SPDX-License-Identifier: MIT OR Apache-2.0
//! The only program in the driver VM: it waits for a network card, takes the best one if there are more, and passes whole
//! Ethernet frames between it and the virtual card that leads to Toren. The guest has no address and no
//! IP stack; Toren uses the network card's hardware address as its own.
//!
//! Console lines for the host: `driver-vm: link MAC wired` or `wifi` once the card is there, then
//! `driver-vm: carrier 0` or `1` whenever that changes.

mod firmware;
mod frames;
mod nearby;
mod wifi;

use frames::{Card, attribute, best, check, forward, is_wifi, open, to_toren};
use std::ffi::CStr;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};
use std::{fs, ptr, thread};

fn mount(kind: &CStr, at: &CStr) -> io::Result<()> {
    let _ = fs::create_dir(at.to_str().unwrap_or("/"));
    // SAFETY: all strings are zero-terminated, and these file systems take no data.
    let result = unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, ptr::null()) };
    check(result).map(|_| ())
}

fn serve(card: &Card, toren: &OwnedFd) -> io::Result<()> {
    let uplink = open(card, false)?;
    let kind = if is_wifi(&card.name) { "wifi" } else { "wired" };
    println!("driver-vm: link {} {kind}", card.mac);
    let mut carrier = None;
    let mut looked = Instant::now();
    let mut asked = None::<Instant>;
    loop {
        // A cable was plugged in or out, or a Wi-Fi network joined: another card may be better now.
        if looked.elapsed() >= Duration::from_secs(1) {
            looked = Instant::now();
            if best(Some(&card.name)).is_none_or(|best| best.index != card.index) {
                return Ok(());
            }
        }
        // Not for each frame: it opens a file.
        let due = asked.is_none_or(|asked| asked.elapsed() >= Duration::from_millis(100));
        let now = if due {
            asked = Some(Instant::now());
            attribute(&card.name, "carrier")
        } else {
            carrier.clone()
        };
        if now != carrier {
            if attribute(&card.name, "ifindex") != Some(card.index.to_string()) {
                return Ok(());
            }
            println!("driver-vm: carrier {}", now.as_deref().unwrap_or("0"));
            carrier = now;
        }
        let mut waiting = [&uplink, toren].map(|socket| libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // Not long, to look at the carrier again. Whoever has just joined a network waits for it.
        let time = if kind == "wifi" && carrier.as_deref() != Some("1") {
            100
        } else {
            1000
        };
        // SAFETY: two valid entries.
        check(unsafe { libc::poll(waiting.as_mut_ptr(), 2, time) })?;
        forward(&uplink, toren)?;
        forward(toren, &uplink)?;
    }
}

/// The virtual port with this name, if the host gave the guest one.
fn port(name: &str) -> Option<fs::File> {
    let port = fs::read_dir("/sys/class/virtio-ports")
        .ok()?
        .filter_map(Result::ok)
        .find(|port| {
            fs::read_to_string(port.path().join("name")).is_ok_and(|found| found.trim() == name)
        })?;
    let path = std::path::Path::new("/dev").join(port.file_name());
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()
}

/// A port whose writes end when the host closes its end. An ordinary write would wait for the host to open it
/// again, and the host waits for this side to close the port first.
struct Pipe(fs::File);

impl Pipe {
    fn new(port: fs::File) -> io::Result<Self> {
        // SAFETY: an open file, and no memory is involved. A port has no other flags to keep.
        check(unsafe { libc::fcntl(port.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
        Ok(Self(port))
    }

    /// Waits up to `timeout` milliseconds (-1: for ever) for one of `events`. `false`: the host's end is closed.
    fn poll(&self, events: libc::c_short, timeout: libc::c_int) -> io::Result<bool> {
        let mut state = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: one valid entry.
        check(unsafe { libc::poll(&mut state, 1, timeout) })?;
        Ok(state.revents & libc::POLLHUP == 0)
    }

    /// Waits until the host has connected its end.
    fn connected(&self) -> io::Result<()> {
        while !self.poll(libc::POLLIN, 0)? {
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buffer) {
                // What arrived before the host closed its end is read first: the port then answers 0.
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.poll(libc::POLLIN, -1)?;
                }
                done => return done,
            }
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        loop {
            match self.0.write(data) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if !self.poll(libc::POLLOUT, -1)? {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
                done => return done,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Plugs the host's USB device into Linux's virtual USB controller. The port carries the
/// device's speed and number (`u32` each, big-endian, as `enum usb_device_speed` and any value
/// but 0), then USB/IP messages in both directions until the host closes its end: the device is
/// unplugged. The host offers the next one after this side has closed the port too.
fn plug_usb(port: fs::File) -> io::Result<()> {
    let mut port = Pipe::new(port)?;
    port.connected()?;
    let mut head = [0; 8];
    port.read_exact(&mut head)?;
    let [speed, device] =
        [&head[..4], &head[4..]].map(|b| b.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)));
    // The controller takes over a connected stream socket; this program carries the bytes
    // between it and the port.
    let (kernel, ours) = UnixStream::pair()?;
    // `enum usb_device_speed`: 5 and up go to the second, USB 3 half of the eight-port hubs.
    let first = if speed >= 5 { 8 } else { 0 };
    let request = format!("{first} {} {device} {speed}", kernel.as_raw_fd());
    let mut tries = 0;
    // Linux may still be busy with the device that was there before.
    while let Err(error) = fs::write("/sys/devices/platform/vhci_hcd.0/attach", &request) {
        tries += 1;
        if tries == 50 {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(100));
    }
    drop(kernel);
    println!("driver-vm: usb device {device} speed {speed}");
    let copy = |mut from: Box<dyn Read + Send>, mut to: Box<dyn Write + Send>| {
        thread::spawn(move || {
            let mut buffer = vec![0; 64 * 1024];
            while let Ok(length @ 1..) = from.read(&mut buffer) {
                if to.write_all(&buffer[..length]).is_err() {
                    break;
                }
            }
        })
    };
    let incoming = copy(
        Box::new(Pipe(port.0.try_clone()?)),
        Box::new(ours.try_clone()?),
    );
    let outgoing = copy(Box::new(ours.try_clone()?), Box::new(port));
    let _ = incoming.join();
    ours.shutdown(std::net::Shutdown::Both)?;
    // The port is closed when both have let go of it.
    let _ = outgoing.join();
    Ok(())
}

fn main() {
    for (kind, at) in [
        (c"proc", c"/proc"),
        (c"sysfs", c"/sys"),
        (c"devtmpfs", c"/dev"),
    ] {
        if let Err(error) = mount(kind, at) {
            println!("driver-vm: FAIL mount {at:?}: {error}");
        }
    }
    println!("driver-vm: started");
    thread::spawn(|| println!("driver-vm: FAIL firmware: {}", firmware::serve()));
    // Linux learns the ports' names a little after this program has started.
    thread::spawn(|| {
        loop {
            if let Some(port) = port("wifi") {
                println!("driver-vm: FAIL wifi: {}", wifi::serve(port));
            }
            thread::sleep(Duration::from_millis(200));
        }
    });
    thread::spawn(|| {
        loop {
            match port("usb").map(plug_usb) {
                Some(Ok(())) => println!("driver-vm: usb device gone"),
                Some(Err(error)) => println!("driver-vm: FAIL usb: {error}"),
                None => {}
            }
            thread::sleep(Duration::from_millis(200));
        }
    });
    let toren = loop {
        match to_toren().map(|card| open(&card, true)) {
            Some(Ok(socket)) => break socket,
            Some(Err(error)) => println!("driver-vm: FAIL virtual card: {error}"),
            None => {}
        }
        thread::sleep(Duration::from_millis(100));
    };
    loop {
        if let Some(card) = best(None) {
            match serve(&card, &toren) {
                Ok(()) => println!("driver-vm: card gone"),
                Err(error) => println!("driver-vm: FAIL {}: {error}", card.name),
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
}
