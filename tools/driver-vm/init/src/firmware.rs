// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hands Linux the firmware that is not in the RAM disk: too much for the guest's memory if every card's were there.
//!
//! When a driver asks for a file that Linux does not find, it appears as a directory in [`WAITING`] and waits for a program
//! to write it. This one asks Toren through the port `firmware`: the length of the name (a byte) and the name. The answer is a
//! length (`u32`, big-endian; 0: no such file) and the file, compressed with zstd.

use crate::frames::check;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use std::{fs, mem, thread};

const WAITING: &str = "/sys/class/firmware";
/// Linux learns the ports' names a little after this program has started. An older Toren has no such port.
const PORT_TIME: Duration = Duration::from_secs(5);
/// Of one file. The largest is about 2 MB.
const PACKED_MAX: usize = 8 << 20;
const SIZE_MAX: u64 = 16 << 20;

/// What Linux says when something appears in `/sys`.
fn news() -> io::Result<OwnedFd> {
    // SAFETY: the address is plain data that outlives the call, and the socket is nobody else's.
    unsafe {
        let socket = OwnedFd::from_raw_fd(check(libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            libc::NETLINK_KOBJECT_UEVENT,
        ))?);
        let mut address: libc::sockaddr_nl = mem::zeroed();
        address.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        address.nl_groups = 1;
        check(libc::bind(
            socket.as_raw_fd(),
            (&raw const address).cast(),
            mem::size_of_val(&address) as u32,
        ))?;
        Ok(socket)
    }
}

/// Returns only when it cannot go on.
pub fn serve() -> io::Error {
    // Before the first look, so that nothing appears unseen between the two.
    let news = match news() {
        Ok(news) => news,
        Err(error) => return error,
    };
    let mut port = None;
    loop {
        for name in waiting() {
            if port.is_none() {
                port = find_port();
            }
            let file = port.as_mut().map_or(Ok(None), |port| ask(port, &name));
            let given = match &file {
                Ok(Some(file)) => give(&name, file),
                _ => refuse(&name),
            };
            match (file, given) {
                (Ok(Some(_)), Ok(())) => println!("driver-vm: firmware {name}"),
                (Ok(_), Ok(())) => {}
                (Err(error), _) => {
                    println!("driver-vm: firmware {name}: {error}");
                    // Whatever comes next is not the start of an answer.
                    port = None;
                }
                (_, Err(error)) => println!("driver-vm: firmware {name}: {error}"),
            }
        }
        let mut waiting = libc::pollfd {
            fd: news.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid entry; then nothing is written, because there is no room for anything.
        unsafe {
            libc::poll(&raw mut waiting, 1, 10_000);
            while libc::recv(
                news.as_raw_fd(),
                std::ptr::null_mut(),
                0,
                libc::MSG_DONTWAIT | libc::MSG_TRUNC,
            ) >= 0
            {}
        }
    }
}

/// The files that drivers wait for, as Linux names them.
fn waiting() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(WAITING)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        // There is also a file with the time that Linux waits.
        .filter(|name| fs::exists(format!("{WAITING}/{name}/loading")).unwrap_or(false))
        // A directory's name cannot have a slash.
        .map(|name| name.replace('!', "/"))
        .collect();
    names.sort();
    names
}

fn find_port() -> Option<fs::File> {
    let end = Instant::now() + PORT_TIME;
    loop {
        match crate::port("firmware") {
            None if Instant::now() < end => thread::sleep(Duration::from_millis(50)),
            found => return found,
        }
    }
}

fn ask(port: &mut (impl Read + Write), name: &str) -> io::Result<Option<Vec<u8>>> {
    let length = u8::try_from(name.len()).map_err(io::Error::other)?;
    port.write_all(&[&[length], name.as_bytes()].concat())?;
    let mut length = [0; 4];
    port.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length == 0 {
        return Ok(None);
    }
    if length > PACKED_MAX {
        return Err(io::Error::other("too long"));
    }
    let mut packed = vec![0; length];
    port.read_exact(&mut packed)?;
    unpack(&packed).map(Some)
}

fn unpack(packed: &[u8]) -> io::Result<Vec<u8>> {
    let mut file = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(packed)
        .map_err(io::Error::other)?
        .take(SIZE_MAX + 1)
        .read_to_end(&mut file)?;
    if file.len() as u64 > SIZE_MAX {
        return Err(io::Error::other("too large"));
    }
    Ok(file)
}

fn at(name: &str, attribute: &str) -> String {
    format!("{WAITING}/{}/{attribute}", name.replace('/', "!"))
}

fn give(name: &str, file: &[u8]) -> io::Result<()> {
    fs::write(at(name, "loading"), "1")?;
    fs::write(at(name, "data"), file).inspect_err(|_| drop(refuse(name)))?;
    fs::write(at(name, "loading"), "0")
}

fn refuse(name: &str) -> io::Result<()> {
    fs::write(at(name, "loading"), "-1")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives an answer and keeps the question.
    struct Toren(io::Cursor<Vec<u8>>, Vec<u8>);

    impl Read for Toren {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }

    impl Write for Toren {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.1.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// `printf 'firmware\n' | zstd`, without a checksum.
    const PACKED: [u8; 18] = [
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x09, 0x49, 0x00, 0x00, b'f', b'i', b'r', b'm', b'w', b'a',
        b'r', b'e', b'\n',
    ];

    fn answered(answer: &[u8]) -> (io::Result<Option<Vec<u8>>>, Vec<u8>) {
        let mut toren = Toren(io::Cursor::new(answer.to_vec()), Vec::new());
        let answer = ask(&mut toren, "maker/a.bin");
        (answer, toren.1)
    }

    #[test]
    fn asks_and_unpacks() {
        let (file, asked) = answered(&[&[0, 0, 0, 18], &PACKED[..]].concat());
        assert_eq!(asked, b"\x0bmaker/a.bin");
        assert_eq!(file.unwrap().as_deref(), Some(&b"firmware\n"[..]));
        assert_eq!(answered(&[0; 4]).0.unwrap(), None);
    }

    #[test]
    fn a_bad_answer_is_an_error() {
        assert!(answered(&[]).0.is_err());
        assert!(answered(&[0xff; 4]).0.is_err());
        assert!(answered(&[0, 0, 0, 18, 1, 2, 3]).0.is_err());
        assert!(
            answered(&[&[0, 0, 0, 18][..], &[7; 18]].concat())
                .0
                .is_err()
        );
    }

    #[test]
    fn names_with_a_directory() {
        assert_eq!(
            at("maker/a.bin", "data"),
            "/sys/class/firmware/maker!a.bin/data"
        );
    }
}
