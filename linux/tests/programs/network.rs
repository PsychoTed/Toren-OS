// SPDX-License-Identifier: MIT OR Apache-2.0

//! TCP, UDP and names as Rust's standard library uses them, against the servers of Toren's QEMU cases `usb-net` and
//! `network-time` (`tests/http_answer.py`, `tests/net_time.py`).
//!
//!     network get <address:port>         a page over TCP, in several ways
//!     network ask <name:port> <text>     the name's address, and a datagram to it

#[allow(unused_macros)]
mod call;

use call::call;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::process::{ExitCode, exit};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, io, thread};

const FORK: usize = 57;
const WAIT4: usize = 61;

/// Longer than a server needs, also on a busy test machine.
const LONG: Duration = Duration::from_secs(30);

fn page(server: SocketAddr, path: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(server)?;
    assert_eq!(stream.peer_addr()?, server);
    assert_ne!(stream.local_addr()?.port(), 0);
    write!(stream, "GET {path} HTTP/1.0\r\n\r\n")?;
    let mut page = String::new();
    stream.read_to_string(&mut page)?;
    Ok(page)
}

/// Nothing comes before the question, so the reader waits first.
fn two_threads(server: SocketAddr) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&server, LONG)?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    let began = Instant::now();
    let error = stream.read(&mut [0; 8]).expect_err("nothing was asked");
    assert_eq!(error.kind(), ErrorKind::WouldBlock);
    assert!(began.elapsed() >= Duration::from_millis(50));
    stream.set_read_timeout(None)?;

    let mut reader = stream.try_clone()?;
    let (ready, started) = mpsc::channel();
    let reading = thread::spawn(move || {
        ready.send(()).expect("the main thread waits");
        let mut page = Vec::new();
        reader.read_to_end(&mut page).map(|_| page)
    });
    started.recv().expect("the thread runs");
    thread::sleep(Duration::from_millis(100));
    stream.write_all(b"GET /long HTTP/1.0\r\n\r\n")?;
    let page = reading.join().expect("the thread is well")?;
    println!("two threads: {} bytes", page.len());
    Ok(())
}

fn without_waiting(server: SocketAddr) -> io::Result<()> {
    let mut stream = TcpStream::connect(server)?;
    stream.set_nodelay(true)?;
    stream.set_nonblocking(true)?;
    let error = stream.read(&mut [0; 8]).expect_err("nothing was asked");
    assert_eq!(error.kind(), ErrorKind::WouldBlock);
    stream.write_all(b"GET /b HTTP/1.0\r\n\r\n")?;
    stream.set_nonblocking(false)?;
    let (mut seen, mut read) = ([0; 4], [0; 4]);
    assert_eq!(stream.peek(&mut seen)?, 4);
    stream.read_exact(&mut read)?;
    assert_eq!((&seen, &read), (b"HTTP", b"HTTP"));
    stream.shutdown(Shutdown::Both)?;
    println!("without waiting: ok");
    Ok(())
}

/// A copy of this program, while it has a connection.
fn with_a_copy(server: SocketAddr) -> io::Result<()> {
    let mut stream = TcpStream::connect(server)?;
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        // What the copy does with the connection differs from Linux (docs/COMPATIBILITY.md), closing it does not.
        drop(stream);
        let page = page(server, "/copy").unwrap_or_else(|e| format!("{:?}\n", e.kind()));
        println!("the copy: {}", question(&page));
        exit(0);
    }
    assert!(pid > 0, "fork: {pid}");
    call(WAIT4, [pid as usize, 0, 0, 0, 0, 0]);
    stream.write_all(b"GET /b HTTP/1.0\r\n\r\n")?;
    let mut page = String::new();
    stream.read_to_string(&mut page)?;
    println!("after it: {}", question(&page));
    Ok(())
}

/// The server says what it was asked.
fn question(page: &str) -> &str {
    page.lines().nth(4).unwrap_or(page)
}

fn get(server: SocketAddr) -> io::Result<()> {
    println!("{}", question(&page(server, "/a")?));
    two_threads(server)?;
    without_waiting(server)?;
    with_a_copy(server)?;
    let nobody = SocketAddr::new(server.ip(), 81);
    println!(
        "nobody there: {:?}",
        page(nobody, "/").map_err(|e| e.kind())
    );
    let own = TcpListener::bind("0.0.0.0:8080").map(|_| ());
    println!("listen: {:?}", own.map_err(|e| e.kind()));
    Ok(())
}

fn ask(name: &str, text: &str) -> io::Result<()> {
    let server = name
        .to_socket_addrs()?
        .next()
        .ok_or(ErrorKind::AddrNotAvailable)?;
    println!("{name} is {server}");
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(LONG))?;
    let mut buffer = [0; 100];
    socket.send_to(text.as_bytes(), server)?;
    let (length, from) = socket.recv_from(&mut buffer)?;
    println!("{from}: {}", String::from_utf8_lossy(&buffer[..length]));

    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(LONG))?;
    socket.connect(server)?;
    socket.send(b"again")?;
    // Only as much as fits. The rest of the datagram is gone.
    let length = socket.recv(&mut buffer[..8])?;
    println!("connected: {}", String::from_utf8_lossy(&buffer[..length]));
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let address = |text: &str| text.parse().expect("an address and a port");
    let done = match arguments[..] {
        ["get", server] => get(address(server)),
        ["ask", name, text] => ask(name, text),
        _ => panic!("usage: get <address:port> | ask <name:port> <text>"),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("failed: {:?}", e.kind());
            ExitCode::FAILURE
        }
    }
}
