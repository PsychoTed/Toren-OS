// SPDX-License-Identifier: MIT OR Apache-2.0
//! Network cards and whole Ethernet frames. Also used by `try-ap`.

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::{fs, io, mem};

/// The driver of the card towards Toren.
const TO_TOREN: &str = "virtio_net";
/// An Ethernet frame with a VLAN tag; what is longer is not for a 1500 byte link.
const FRAME_MAX: usize = 1518;
/// For the frames that wait at a card, with what Linux adds to each: about 900 of the largest.
static WAITING_BYTES: libc::c_int = 1 << 20;
/// Wi-Fi login messages (EAPOL, and the ones for roaming) are the guest's own business: Toren
/// neither sees nor sends them.
const LOGIN: [[u8; 2]; 2] = [[0x88, 0x8e], [0x88, 0xc7]];

pub fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

pub struct Card {
    pub name: String,
    pub index: i32,
    pub mac: String,
}

pub fn attribute(name: &str, attribute: &str) -> Option<String> {
    let text = fs::read_to_string(format!("/sys/class/net/{name}/{attribute}")).ok()?;
    Some(text.trim().to_owned())
}

/// How much a card is worth to Toren, more first: a cable, a Wi-Fi network that is joined, a wired card without a
/// cable, a Wi-Fi card. Linux knows of a cable only when the card is switched on.
pub fn worth(name: &str) -> u8 {
    let connected = attribute(name, "carrier").as_deref() == Some("1");
    u8::from(connected) << 1 | u8::from(!is_wifi(name))
}

pub fn is_wifi(name: &str) -> bool {
    fs::exists(format!("/sys/class/net/{name}/phy80211")).unwrap_or(false)
}

/// The Wi-Fi card that joins networks: the one that Linux has had the longest, so that another one that is plugged in
/// does not take its place.
pub fn wifi_card() -> Option<String> {
    names()
        .into_iter()
        .filter(|name| is_wifi(name))
        .min_by_key(|name| {
            attribute(name, "ifindex")
                .and_then(|index| index.parse::<u32>().ok())
                .unwrap_or(u32::MAX)
        })
}

/// The best of the real cards, all of which are switched on. Of equal ones `current` stays. A second Wi-Fi card is left
/// alone: nothing joins a network with it.
pub fn best(current: Option<&str>) -> Option<Card> {
    let wifi = wifi_card();
    let mut cards = cards(false);
    cards.retain(|card| !is_wifi(&card.name) || wifi.as_ref() == Some(&card.name));
    for card in &cards {
        // One that is just disappearing cannot be.
        let _ = switch_on(card);
    }
    cards
        .into_iter()
        // The last of equal ones wins, so the first by name comes last.
        .rev()
        .max_by_key(|card| (worth(&card.name), current == Some(&card.name)))
}

/// The card that leads to Toren.
pub fn to_toren() -> Option<Card> {
    cards(true).into_iter().next()
}

fn names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The cards with (`true`) or without the driver that leads to Toren, by name.
fn cards(to_toren: bool) -> Vec<Card> {
    let card = |name: String| {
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
    };
    names().into_iter().filter_map(card).collect()
}

fn switch_on(card: &Card) -> io::Result<()> {
    if attribute(&card.name, "flags")
        .and_then(|flags| u32::from_str_radix(flags.trim_start_matches("0x"), 16).ok())
        .is_some_and(|flags| flags & libc::IFF_UP as u32 != 0)
    {
        return Ok(());
    }
    open(card, false).map(drop)
}

/// A raw socket on `card`, with the card switched on. `everything`: also frames to other
/// addresses than the card's own, which is what comes from Toren.
pub fn open(card: &Card, everything: bool) -> io::Result<OwnedFd> {
    let all = (libc::ETH_P_ALL as u16).to_be();
    // SAFETY: a new descriptor, owned by nobody else.
    let socket = unsafe {
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        OwnedFd::from_raw_fd(check(libc::socket(libc::AF_PACKET, kind, all.into()))?)
    };
    // What comes in one go waits here until the other side has room. Linux's own choice is about 90 frames, and a page with
    // many connections sends more at once: each lost frame makes its connection slow (DOS-346).
    for buffer in [libc::SO_RCVBUFFORCE, libc::SO_SNDBUFFORCE] {
        // SAFETY: the value is as long as the call is told.
        check(unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                buffer,
                (&raw const WAITING_BYTES).cast(),
                mem::size_of_val(&WAITING_BYTES) as u32,
            )
        })?;
    }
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
pub fn forward(from: &OwnedFd, to: &OwnedFd) -> io::Result<()> {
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
        if LOGIN.iter().any(|kind| frame[12..14] == *kind) {
            continue;
        }
        // SAFETY: `length` bytes of the buffer are filled.
        unsafe { libc::send(to.as_raw_fd(), frame.as_ptr().cast(), length, 0) };
    }
    Ok(())
}
