// SPDX-License-Identifier: MIT OR Apache-2.0
//! The only program in the driver VM: it waits for a network card and passes whole Ethernet
//! frames between it and the virtual card that leads to Toren. The guest has no address and no
//! IP stack; Toren uses the network card's hardware address as its own.
//!
//! Console lines for the host: `driver-vm: link MAC` once the card is there, then
//! `driver-vm: carrier 0` or `1` whenever that changes.

use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::{fs, mem, ptr, thread, time::Duration};

/// The driver of the card towards Toren.
const TO_TOREN: &str = "virtio_net";
/// An Ethernet frame with a VLAN tag; what is longer is not for a 1500 byte link.
const FRAME_MAX: usize = 1518;

fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn mount(kind: &CStr, at: &CStr) -> io::Result<()> {
    let _ = fs::create_dir(at.to_str().unwrap_or("/"));
    // SAFETY: all strings are zero-terminated, and these file systems take no data.
    let result = unsafe { libc::mount(kind.as_ptr(), at.as_ptr(), kind.as_ptr(), 0, ptr::null()) };
    check(result).map(|_| ())
}

struct Card {
    name: String,
    index: i32,
    mac: String,
}

fn attribute(name: &str, attribute: &str) -> Option<String> {
    let text = fs::read_to_string(format!("/sys/class/net/{name}/{attribute}")).ok()?;
    Some(text.trim().to_owned())
}

/// The card with (`true`) or without the driver that leads to Toren.
fn find(to_toren: bool) -> Option<Card> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/net")
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().find_map(|name| {
        // The loopback device has no driver.
        let driver = fs::read_link(format!("/sys/class/net/{name}/device/driver")).ok()?;
        if driver.ends_with(TO_TOREN) != to_toren {
            return None;
        }
        Some(Card {
            index: attribute(&name, "ifindex")?.parse().ok()?,
            mac: attribute(&name, "address")?,
            name,
        })
    })
}

/// A raw socket on `card`, with the card switched on. `everything`: also frames to other
/// addresses than the card's own, which is what comes from Toren.
fn open(card: &Card, everything: bool) -> io::Result<OwnedFd> {
    let all = (libc::ETH_P_ALL as u16).to_be();
    // SAFETY: a new descriptor, owned by nobody else.
    let socket = unsafe {
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        OwnedFd::from_raw_fd(check(libc::socket(libc::AF_PACKET, kind, all.into()))?)
    };
    // SAFETY: both structures are plain data, valid when zero, and outlive the calls that get
    // their addresses and sizes.
    unsafe {
        let mut address: libc::sockaddr_ll = mem::zeroed();
        address.sll_family = libc::AF_PACKET as u16;
        address.sll_protocol = all;
        address.sll_ifindex = card.index;
        let size = mem::size_of_val(&address) as u32;
        check(libc::bind(
            socket.as_raw_fd(),
            (&raw const address).cast(),
            size,
        ))?;

        let mut request: libc::ifreq = mem::zeroed();
        let name = CString::new(card.name.as_str())?;
        for (to, from) in request.ifr_name.iter_mut().zip(name.as_bytes_with_nul()) {
            *to = *from as libc::c_char;
        }
        check(libc::ioctl(
            socket.as_raw_fd(),
            libc::SIOCGIFFLAGS as _,
            &raw mut request,
        ))?;
        request.ifr_ifru.ifru_flags |= libc::IFF_UP as i16;
        if everything {
            request.ifr_ifru.ifru_flags |= libc::IFF_PROMISC as i16;
        }
        check(libc::ioctl(
            socket.as_raw_fd(),
            libc::SIOCSIFFLAGS as _,
            &raw mut request,
        ))?;

        // Frames as they were on the wire: no merging of several into one.
        #[repr(C)]
        struct Value {
            command: u32,
            data: u32,
        }
        for command in [ETHTOOL_SGRO, ETHTOOL_SRXCSUM] {
            let mut value = Value { command, data: 0 };
            request.ifr_ifru.ifru_data = (&raw mut value).cast();
            // A card that cannot merge refuses, which is as good.
            libc::ioctl(socket.as_raw_fd(), SIOCETHTOOL as _, &raw mut request);
        }
    }
    Ok(socket)
}

// include/uapi/linux/sockios.h and ethtool.h
const SIOCETHTOOL: libc::c_ulong = 0x8946;
const ETHTOOL_SGRO: u32 = 0x2c;
const ETHTOOL_SRXCSUM: u32 = 0x15;

/// Moves up to 64 frames. A frame that the other card has no room for is dropped, as on any
/// network.
fn forward(from: &OwnedFd, to: &OwnedFd) -> io::Result<()> {
    let mut frame = [0u8; FRAME_MAX];
    for _ in 0..64 {
        // SAFETY: as in `open`; the buffer is as long as the call is told.
        let (length, kind) = unsafe {
            let mut address: libc::sockaddr_ll = mem::zeroed();
            let mut size = mem::size_of_val(&address) as u32;
            let length = libc::recvfrom(
                from.as_raw_fd(),
                frame.as_mut_ptr().cast(),
                frame.len(),
                libc::MSG_TRUNC,
                (&raw mut address).cast(),
                &raw mut size,
            );
            (length, address.sll_pkttype)
        };
        let Ok(length) = usize::try_from(length) else {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(()),
                // The card went down for a moment; its state is watched elsewhere.
                _ if error.raw_os_error() == Some(libc::ENETDOWN) => Ok(()),
                _ => Err(error),
            };
        };
        // What this program sent itself comes by once more.
        if length > FRAME_MAX || kind == libc::PACKET_OUTGOING {
            continue;
        }
        // SAFETY: `length` bytes of the buffer are filled.
        unsafe { libc::send(to.as_raw_fd(), frame.as_ptr().cast(), length, 0) };
    }
    Ok(())
}

fn serve(card: &Card, toren: &OwnedFd) -> io::Result<()> {
    let uplink = open(card, false)?;
    println!("driver-vm: link {}", card.mac);
    let mut carrier = None;
    loop {
        let now = attribute(&card.name, "carrier");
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
        // SAFETY: two valid entries. A second at most, to look at the carrier again.
        check(unsafe { libc::poll(waiting.as_mut_ptr(), 2, 1000) })?;
        forward(&uplink, toren)?;
        forward(toren, &uplink)?;
    }
}

/// The virtual port, named `usb`, that a USB device's transfers come through.
fn usb_port() -> Option<fs::File> {
    let port = fs::read_dir("/sys/class/virtio-ports")
        .ok()?
        .filter_map(Result::ok)
        .find(|port| {
            fs::read_to_string(port.path().join("name")).is_ok_and(|name| name.trim() == "usb")
        })?;
    let path = std::path::Path::new("/dev").join(port.file_name());
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()
}

/// Plugs the host's USB device into Linux's virtual USB controller. The port carries the
/// device's speed and number (`u32` each, big-endian, as `enum usb_device_speed` and any value
/// but 0), then USB/IP messages in both directions until the device is unplugged.
fn plug_usb(mut port: fs::File) -> io::Result<()> {
    let mut head = [0; 8];
    port.read_exact(&mut head)?;
    let [speed, device] =
        [&head[..4], &head[4..]].map(|b| b.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)));
    // The controller takes over a connected stream socket; this program carries the bytes
    // between it and the port.
    let (kernel, ours) = UnixStream::pair()?;
    // `enum usb_device_speed`: 5 and up go to the second, USB 3 half of the eight-port hubs.
    let first = if speed >= 5 { 8 } else { 0 };
    fs::write(
        "/sys/devices/platform/vhci_hcd.0/attach",
        format!("{first} {} {device} {speed}", kernel.as_raw_fd()),
    )?;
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
    let incoming = copy(Box::new(port.try_clone()?), Box::new(ours.try_clone()?));
    copy(Box::new(ours.try_clone()?), Box::new(port));
    let _ = incoming.join();
    ours.shutdown(std::net::Shutdown::Both)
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
    if let Some(port) = usb_port() {
        thread::spawn(|| match plug_usb(port) {
            Ok(()) => println!("driver-vm: usb device gone"),
            Err(error) => println!("driver-vm: FAIL usb: {error}"),
        });
    }
    let toren = loop {
        match find(true).map(|card| open(&card, true)) {
            Some(Ok(socket)) => break socket,
            Some(Err(error)) => println!("driver-vm: FAIL virtual card: {error}"),
            None => {}
        }
        thread::sleep(Duration::from_millis(100));
    };
    loop {
        if let Some(card) = find(false) {
            match serve(&card, &toren) {
                Ok(()) => println!("driver-vm: card gone"),
                Err(error) => println!("driver-vm: FAIL {}: {error}", card.name),
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
}
