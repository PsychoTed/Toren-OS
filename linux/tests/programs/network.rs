// SPDX-License-Identifier: MIT OR Apache-2.0

//! TCP, UDP and names as Rust's standard library uses them, against the servers of Toren's QEMU cases `usb-net` and
//! `network-time` (`tests/http_answer.py`, `tests/net_time.py`).
//!
//!     network get <address:port>         a page over TCP, in several ways
//!     network ask <name:port> <text>     the name's address, and a datagram to it
//!     network here                       two ends in this program, at 127.0.0.1
//!     network serve <port>               answers three that connect: here, in a thread and in a copy of itself

#[allow(unused_macros)]
mod call;

use call::call;
use std::fs::{self, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Command, ExitCode, exit};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{env, io, thread};

const CONNECT: usize = 42;
const NONBLOCK: usize = 0o4000;
const FORK: usize = 57;
const CLONE: usize = 56;
const NEWUSER: usize = 0x1000_0000;
const NEWNET: usize = 0x4000_0000;
const SIGCHLD: usize = 17;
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
    assert!(stream.nodelay()?);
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

/// A copy of this program asks on the connection that it was given, and this one reads the answer.
fn with_a_copy(server: SocketAddr) -> io::Result<()> {
    // It gets all that this program has, and this one too.
    let _other = UdpSocket::bind("0.0.0.0:0")?;
    let mut stream = TcpStream::connect(server)?;
    // Each copy that ends leaves nothing behind in the network service, which has room for four at a time.
    for _ in 0..6 {
        let pid = call(FORK, [0; 6]);
        if pid == 0 {
            stream.set_read_timeout(Some(Duration::from_millis(10)))?;
            let nothing = stream.read(&mut [0; 8]);
            exit(i32::from(nothing.is_ok()));
        }
        assert_eq!(wait(pid), 0);
    }
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        exit(i32::from(
            stream.write_all(b"GET /copy HTTP/1.0\r\n").is_err(),
        ));
    }
    assert_eq!(wait(pid), 0);
    stream.write_all(b"\r\n")?;
    let mut page = String::new();
    stream.read_to_string(&mut page)?;
    println!("the copy: {}", question(&page));
    Ok(())
}

/// A child in a namespace of its own for the network does not get out.
fn without_a_network(server: SocketAddr) {
    let pid = call(CLONE, [NEWUSER | NEWNET | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        let again = call(FORK, [0; 6]);
        let gets_out = TcpStream::connect(server).is_ok();
        if again == 0 {
            exit(gets_out.into());
        }
        exit(wait(again) + i32::from(gets_out));
    }
    println!("without a network: {}", wait(pid));
}

fn wait(pid: isize) -> i32 {
    assert!(pid > 0, "fork: {pid}");
    let mut status = 0i32;
    let at = &raw mut status as usize;
    call(WAIT4, [pid as usize, at, 0, 0, 0, 0]);
    status
}

// A program that writes its question to its standard input, and then waits for the first bytes of the answer.
std::arch::global_asm!(
    ".pushsection .rodata",
    "small_start:",
    "xor edi, edi",
    "lea rsi, [rip + 2f]",
    "mov edx, 23",
    "mov eax, 1",
    "syscall",
    "xor edi, edi",
    "sub rsp, 16",
    "mov rsi, rsp",
    "mov edx, 4",
    "xor eax, eax",
    "syscall",
    "lea edi, [rax - 4]",
    "mov eax, 60",
    "syscall",
    "2: .ascii \"GET /other HTTP/1.0\\r\\n\\r\\n\"",
    "small_end:",
    ".popsection",
);

unsafe extern "C" {
    static small_start: u8;
    static small_end: u8;
}

/// An executable file for it.
fn small_program() -> Vec<u8> {
    const AT: u64 = 0x40_0000;
    const HEADERS: u64 = 64 + 56;
    // SAFETY: the two labels are the ends of the same read-only bytes.
    let code = unsafe {
        let (start, end) = (&raw const small_start, &raw const small_end);
        std::slice::from_raw_parts(start, end.offset_from(start) as usize)
    };
    let mut file = b"\x7fELF\x02\x01\x01".to_vec();
    file.resize(16, 0);
    let mut put = |value: u64, size: usize| file.extend(&value.to_le_bytes()[..size]);
    // For x86-64, starting behind the headers, with one of the second kind and none of the third.
    let header = [
        (2, 2),
        (62, 2),
        (1, 4),
        (AT + HEADERS, 8),
        (64, 8),
        (0, 8),
        (0, 4),
    ];
    let sizes = [(64, 2), (56, 2), (1, 2), (64, 2), (0, 2), (0, 2)];
    let size = HEADERS + code.len() as u64;
    let segment = [
        (1, 4),
        (5, 4),
        (0, 8),
        (AT, 8),
        (AT, 8),
        (size, 8),
        (size, 8),
        (4096, 8),
    ];
    for (value, size) in header.into_iter().chain(sizes).chain(segment) {
        put(value, size);
    }
    file.extend(code);
    file
}

/// Another program gets the connection as its standard input, as from a server that starts one for each.
fn with_another_program(server: SocketAddr) -> io::Result<()> {
    let mut stream = TcpStream::connect(server)?;
    fs::write("./small", small_program())?;
    fs::set_permissions("./small", Permissions::from_mode(0o755))?;
    let input = OwnedFd::from(stream.try_clone()?);
    let status = Command::new("./small").stdin(input).status()?;
    let mut page = String::from("HTTP");
    stream.read_to_string(&mut page)?;
    println!("another program: {status}, {}", question(&page));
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
    with_another_program(server)?;
    without_a_network(server);
    let nobody = SocketAddr::new(server.ip(), 81);
    println!(
        "nobody there: {:?}",
        page(nobody, "/").map_err(|e| e.kind())
    );
    let own = TcpListener::bind("0.0.0.0:8080").map(|_| ());
    println!("listen: {:?}", own.map_err(|e| e.kind()));
    Ok(())
}

/// Sends back what the other side says, until it is done.
fn echo(mut stream: TcpStream) -> io::Result<()> {
    let mut said = Vec::new();
    stream.read_to_end(&mut said)?;
    stream.write_all(&said)
}

const SOCKET: usize = 41;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;

/// Send `fd` with one byte through the socket `through`, or receive one there.
fn hand_over(number: usize, through: usize, fd: u32) -> u32 {
    let byte = [0u8; 1];
    let vector = [byte.as_ptr() as usize, 1];
    let mut control = [20u64, 1 << 32 | 1, fd.into()];
    let at = control.as_mut_ptr() as usize;
    let message = [0, 0, vector.as_ptr() as usize, 1, at, 24, 0];
    let done = call(number, [through, message.as_ptr() as usize, 0, 0, 0, 0]);
    assert_eq!(done, 1);
    control[2] as u32
}

/// A new socket goes to another program, and this one connects it only then. So does Wine with every one.
fn passed_on(server: SocketAddr, listener: &TcpListener) -> io::Result<()> {
    let (here, there) = UnixStream::pair()?;
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        let fd = hand_over(RECVMSG, there.as_raw_fd() as usize, 0);
        // It waits for what the other one connects.
        let done = (&there).read_exact(&mut [0]).and_then(|()| {
            // SAFETY: the descriptor came just now, and nothing else knows it.
            let mut stream = unsafe { TcpStream::from_raw_fd(fd as i32) };
            assert_eq!(stream.peer_addr()?, server);
            stream.write_all(b"passed on")
        });
        exit(i32::from(done.is_err()));
    }
    let fd = call(SOCKET, [2, 1, 0, 0, 0, 0]);
    hand_over(SENDMSG, here.as_raw_fd() as usize, fd as u32);
    let mut address = [2, 0, 0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0u8];
    address[2..4].copy_from_slice(&server.port().to_be_bytes());
    let connected = call(
        CONNECT,
        [fd as usize, address.as_ptr() as usize, 16, 0, 0, 0],
    );
    assert_eq!(connected, 0);
    // SAFETY: as above.
    drop(unsafe { OwnedFd::from_raw_fd(fd as i32) });
    (&here).write_all(b"!")?;
    let (mut stream, _) = listener.accept()?;
    let mut heard = String::new();
    // It ends when the last of the two has closed it.
    stream.read_to_string(&mut heard)?;
    println!("{heard}: {}", wait(pid));

    // One that is received without a network does not come on Toren: a program could send it to itself, and lock itself in.
    let (here, there) = UnixStream::pair()?;
    let fd = call(SOCKET, [2, 1, 0, 0, 0, 0]);
    hand_over(SENDMSG, here.as_raw_fd() as usize, fd as u32);
    // SAFETY: as above.
    drop(unsafe { OwnedFd::from_raw_fd(fd as i32) });
    let pid = call(CLONE, [NEWUSER | NEWNET | SIGCHLD, 0, 0, 0, 0, 0]);
    if pid == 0 {
        let fd = hand_over(RECVMSG, there.as_raw_fd() as usize, u32::MAX);
        exit(i32::from(fd != u32::MAX));
    }
    println!("came without a network: {}", wait(pid));

    // One that nobody receives goes with the socket that it is in.
    let stream = TcpStream::connect(server)?;
    let (mut other, _) = listener.accept()?;
    let (here, there) = UnixStream::pair()?;
    hand_over(
        SENDMSG,
        here.as_raw_fd() as usize,
        stream.as_raw_fd() as u32,
    );
    drop(stream);
    other.set_read_timeout(Some(Duration::from_millis(50)))?;
    let still_there = other.read(&mut [0; 1]).map_err(|e| e.kind());
    drop((here, there));
    other.set_read_timeout(Some(LONG))?;
    println!(
        "on its way: {still_there:?}, {:?}",
        other.read(&mut [0; 1]).ok()
    );
    Ok(())
}

/// Who does not wait is told that the connection is on its way, also when nothing is between the two ends.
fn not_there_at_once(to: SocketAddr) {
    let SocketAddr::V4(to) = to else {
        unreachable!("the listener has an address of the old kind")
    };
    // SAFETY: a new socket, which nobody else has.
    let socket = unsafe { OwnedFd::from_raw_fd(call(SOCKET, [2, 1 | NONBLOCK, 0, 0, 0, 0]) as i32) };
    let mut name = [0u8; 16];
    name[0] = 2;
    name[2..4].copy_from_slice(&to.port().to_be_bytes());
    name[4..8].copy_from_slice(&to.ip().octets());
    let args = [socket.as_raw_fd() as usize, name.as_ptr() as usize, name.len(), 0, 0, 0];
    let results = [(); 3].map(|()| call(CONNECT, args));
    println!("without waiting: {results:?}");
}

/// At 127.0.0.1, where nobody else gets in. Needs no network.
fn here() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let own = listener.local_addr()?;
    assert_ne!(own.port(), 0);
    let twice = TcpListener::bind(own).map(|_| ());
    println!("twice: {:?}", twice.map_err(|e| e.kind()));

    // Both ends in one thread: the connection is there before anybody accepts it.
    let mut one = TcpStream::connect(own)?;
    let (mut other, from) = listener.accept()?;
    assert_eq!((from, other.local_addr()?), (one.local_addr()?, own));
    assert_eq!((one.peer_addr()?, other.peer_addr()?), (own, from));
    one.write_all(b"hello")?;
    let mut read = [0; 5];
    other.read_exact(&mut read)?;
    println!("to itself: {}", String::from_utf8_lossy(&read));

    // More than there is room for, so both sides wait for each other.
    let sent: Vec<u8> = (0..1_000_000u32).map(|n| (n / 7) as u8).collect();
    let copy = sent.clone();
    let writer = thread::spawn(move || {
        one.write_all(&copy)?;
        one.shutdown(Shutdown::Write)?;
        let mut answer = String::new();
        one.read_to_string(&mut answer).map(|_| answer)
    });
    let mut came = Vec::new();
    other.read_to_end(&mut came)?;
    assert!(came == sent);
    other.write_all(b"all of it")?;
    drop(other);
    println!("much: {}", writer.join().expect("the thread is well")?);

    // From a copy of this program, which waits in `accept` before anybody comes.
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        let done = listener.accept().and_then(|(stream, _)| echo(stream));
        exit(i32::from(done.is_err()));
    }
    let mut stream = TcpStream::connect(own)?;
    stream.write_all(b"copy")?;
    stream.shutdown(Shutdown::Write)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    println!("the {answer}: {}", wait(pid));

    not_there_at_once(own);
    let _ = listener.accept()?;
    passed_on(own, &listener)?;
    drop(listener);
    let nobody = TcpStream::connect(own).map(|_| ()).map_err(|e| e.kind());
    println!("nobody there: {nobody:?}");
    Ok(())
}

fn serve(port: u16) -> io::Result<()> {
    let only_here = TcpListener::bind(("127.0.0.1", port)).map(|_| ());
    println!("for this machine: {:?}", only_here.map_err(|e| e.kind()));
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    assert_eq!(listener.local_addr()?.port(), port);
    let twice = TcpListener::bind(("0.0.0.0", port)).map(|_| ());
    println!("twice: {:?}", twice.map_err(|e| e.kind()));
    listener.set_nonblocking(true)?;
    let nobody = listener.accept().map(|_| ()).map_err(|e| e.kind());
    println!("nobody yet: {nobody:?}");
    listener.set_nonblocking(false)?;

    println!("ready");
    let (stream, from) = listener.accept()?;
    assert_eq!(stream.peer_addr()?, from);
    println!("from {}", from.ip());
    echo(stream)?;
    let (stream, _) = listener.accept()?;
    thread::spawn(move || echo(stream))
        .join()
        .expect("the thread is well")?;
    // The copy accepts on the socket that it was given.
    let pid = call(FORK, [0; 6]);
    if pid == 0 {
        let done = listener.accept().and_then(|(stream, _)| echo(stream));
        exit(i32::from(done.is_err()));
    }
    println!("the copy: {}", wait(pid));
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
        ["here"] => here(),
        ["serve", port] => serve(port.parse().expect("a port")),
        _ => panic!("usage: get <address:port> | ask <name:port> <text> | here | serve <port>"),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("failed: {:?}", e.kind());
            ExitCode::FAILURE
        }
    }
}
