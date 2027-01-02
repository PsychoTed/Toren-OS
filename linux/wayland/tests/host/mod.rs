// SPDX-License-Identifier: MIT OR Apache-2.0

//! A window server without a screen, for real programs: their windows are pictures in memory.

use std::fs::File;
use std::io::{self, Error, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use toren_wayland::{
    Client, Content, Host, Layout, PointerShape, Rect, Screen, States, Types, Window, Wish,
};

/// No program of these tests needs this long, also on a busy computer.
const LIMIT: Duration = Duration::from_secs(60);

pub const SCREEN: Screen = Screen {
    width: 1920,
    height: 1080,
    millimetres: (508, 286),
    refresh: 60_000,
    scale: toren_wayland::PIXEL,
    card: None,
};

/// Memory of a program, mapped here for reading.
pub struct Mapped {
    file: File,
    address: *mut libc::c_void,
    len: usize,
}

fn map(file: &File, len: u32) -> Option<*mut libc::c_void> {
    // SAFETY: takes plain numbers.
    let seals = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GET_SEALS) };
    if seals < 0 || seals & libc::F_SEAL_SHRINK == 0 || file.metadata().ok()?.len() < len.into() {
        return None;
    }
    // SAFETY: a new mapping, wherever there is room.
    let address = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len as usize,
            libc::PROT_READ,
            libc::MAP_SHARED,
            file.as_raw_fd(),
            0,
        )
    };
    (address != libc::MAP_FAILED).then_some(address)
}

impl Mapped {
    fn pixel(&self, at: usize) -> u32 {
        assert!(at + 4 <= self.len, "a pixel outside the memory");
        // SAFETY: inside the mapping, which stays as long as this. The program cannot make the file shorter.
        unsafe {
            self.address
                .cast::<u8>()
                .add(at)
                .cast::<u32>()
                .read_unaligned()
        }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: mapped with this length, and nothing borrows from it.
        unsafe { libc::munmap(self.address, self.len) };
    }
}

/// What a window shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// Each pixel that is shown is one that the program drew.
    pub is_exact: bool,
    pub title: String,
    pub program: String,
    pub own_bar: bool,
    pub pointer: Option<PointerShape>,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
    /// How many pictures there were.
    pub pictures: usize,
    pub opaque: bool,
}

impl Shown {
    /// As a file that picture viewers know.
    pub fn save(&self, path: &Path) {
        let mut data = format!("P6 {} {} 255\n", self.width, self.height).into_bytes();
        for pixel in &self.pixels {
            let [blue, green, red, _] = pixel.to_le_bytes();
            data.extend_from_slice(&[red, green, blue]);
        }
        std::fs::write(path, data).unwrap();
    }
}

#[derive(Default)]
pub struct Windows {
    /// By their names, and in the order in which they were opened.
    pub open: Vec<(Window, Shown)>,
    /// As they were when they closed.
    pub closed: Vec<Shown>,
    /// What there is to tell the program.
    opened: Vec<Window>,
    drawn: Vec<Window>,
    /// What the program did with the clipboard last.
    pub copied: Option<Option<Types>>,
    pub pasted: Vec<(String, OwnedFd)>,
}

impl Windows {
    fn get(&mut self, window: Window) -> &mut Shown {
        let found = self.open.iter_mut().find(|(name, _)| *name == window);
        &mut found.expect("a window that is open").1
    }
}

impl Host for Windows {
    type File = OwnedFd;
    type Memory = Mapped;

    fn map(&mut self, file: OwnedFd, len: u32) -> Option<Mapped> {
        let file = File::from(file);
        let address = map(&file, len)?;
        let len = len as usize;
        Some(Mapped { file, address, len })
    }

    fn new_file(&mut self, data: &[u8]) -> Option<OwnedFd> {
        // SAFETY: the name ends with a zero, and the descriptor is new.
        let mut file = unsafe {
            let fd = libc::memfd_create(c"text".as_ptr(), libc::MFD_CLOEXEC);
            assert!(fd >= 0);
            File::from_raw_fd(fd)
        };
        file.write_all(data).unwrap();
        Some(file.into())
    }

    fn grow(&mut self, memory: &mut Mapped, len: u32) -> bool {
        let Some(address) = map(&memory.file, len) else {
            return false;
        };
        let file = memory.file.try_clone().unwrap();
        let len = len as usize;
        *memory = Mapped { file, address, len };
        true
    }

    fn open(&mut self, window: Window) {
        assert!(self.open.iter().all(|(name, _)| *name != window));
        self.open.push((window, Shown::default()));
        self.opened.push(window);
    }

    fn close(&mut self, window: Window) {
        let place = self.open.iter().position(|(name, _)| *name == window);
        let (_, shown) = self.open.remove(place.expect("a window that is open"));
        self.closed.push(shown);
    }

    fn set_title(&mut self, window: Window, title: &str) {
        self.get(window).title = title.into();
    }

    fn set_program(&mut self, window: Window, name: &str) {
        self.get(window).program = name.into();
    }

    fn draws_own_bar(&mut self, window: Window, own: bool) {
        self.get(window).own_bar = own;
    }

    fn set_limits(&mut self, window: Window, _: (u32, u32), _: (u32, u32)) {
        self.get(window);
    }

    fn wish(&mut self, window: Window, _: Wish) {
        self.get(window);
    }

    fn set_pointer(&mut self, window: Window, shape: PointerShape) {
        self.get(window).pointer = Some(shape);
    }

    fn copy(&mut self, types: Option<Types>) {
        self.copied = Some(types);
    }

    fn paste(&mut self, form: &str, file: OwnedFd) {
        self.pasted.push((form.into(), file));
    }

    fn show(&mut self, window: Window, content: &Content<'_, Mapped>, changed: &[Rect]) {
        let shown = self.get(window);
        if (shown.width, shown.height) != (content.width, content.height) {
            (shown.width, shown.height) = (content.width, content.height);
            shown.pixels = vec![0; (shown.width * shown.height) as usize];
        }
        shown.pictures += 1;
        shown.opaque = content.layers[0].picture.opaque;
        let mut pictures = content.layers.iter().map(|layer| &layer.picture);
        shown.is_exact = pictures.all(|p| p.scale == content.scale && p.stretch.is_none());
        for part in changed {
            for y in part.y..part.y + part.height {
                for x in part.x..part.x + part.width {
                    let one = Rect {
                        x,
                        y,
                        width: 1,
                        height: 1,
                    };
                    let mut pixel = 0;
                    for (i, layer) in content.layers.iter().enumerate() {
                        if layer.covers(one, content.scale).is_none() {
                            continue;
                        }
                        let (column, row) = layer.source(x, y, content.scale);
                        let picture = &layer.picture;
                        let at = picture.offset + row * picture.stride + column * 4;
                        let top = picture.memory.pixel(at as usize);
                        // The lowest one as it is, so that the tests see what the program drew.
                        let is_all = i == 0 || picture.opaque;
                        pixel = if is_all { top } else { over(top, pixel) };
                    }
                    shown.pixels[(y * shown.width + x) as usize] = pixel;
                }
            }
        }
        self.drawn.push(window);
    }
}

fn over(top: u32, bottom: u32) -> u32 {
    let rest = 255 - (top >> 24);
    let mix = |(top, bottom): (u8, u8)| (u32::from(top) + u32::from(bottom) * rest / 255) as u8;
    let mut bytes = top.to_le_bytes().into_iter().zip(bottom.to_le_bytes());
    u32::from_le_bytes([(); 4].map(|()| mix(bytes.next().unwrap())))
}

/// Data, and the open files that came with it. No data at the end of the connection.
fn receive(stream: &UnixStream) -> io::Result<(Vec<u8>, Vec<OwnedFd>)> {
    let mut data = vec![0; 4096];
    let mut control = [0u64; 64];
    let mut part = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: plain numbers and pointers, for which zero is fine.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = size_of_val(&control);
    // SAFETY: `message` leads to `data` and `control`, with their lengths.
    let n = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(Error::last_os_error());
    }
    data.truncate(n as usize);
    let mut files = Vec::new();
    // SAFETY: the kernel filled `control`, and the macros stay inside it. The descriptors are new.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if (*header).cmsg_type == libc::SCM_RIGHTS {
                let len = (*header).cmsg_len - libc::CMSG_LEN(0) as usize;
                let first = libc::CMSG_DATA(header).cast::<RawFd>();
                for i in 0..len / size_of::<RawFd>() {
                    files.push(OwnedFd::from_raw_fd(first.add(i).read_unaligned()));
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }
    Ok((data, files))
}

/// Send one byte with these files. Returns how many bytes were sent.
fn send_files(stream: &UnixStream, mut byte: u8, files: &[RawFd]) -> usize {
    let mut control = [0u64; 32];
    let mut part = libc::iovec {
        iov_base: (&raw mut byte).cast(),
        iov_len: 1,
    };
    let len = size_of_val(files) as u32;
    // SAFETY: zero is fine for the message, `control` has room for 28 files, and `message` leads to nothing else.
    unsafe {
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(len) as usize;
        assert!(message.msg_controllen <= size_of_val(&control));
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(len) as usize;
        let data = libc::CMSG_DATA(header);
        data.copy_from_nonoverlapping(files.as_ptr().cast(), len as usize);
        libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_NOSIGNAL).max(0) as usize
    }
}

/// A program and its connection.
pub struct Running {
    pub client: Client<Windows>,
    pub windows: Windows,
    stream: UnixStream,
    child: Child,
    started: Instant,
    folder: PathBuf,
}

impl Running {
    /// `None` if there is no such program on this computer.
    pub fn start(program: &str, args: &[&str]) -> Option<Running> {
        Running::start_on(SCREEN, program, args)
    }

    /// With another screen.
    pub fn start_on(screen: Screen, program: &str, args: &[&str]) -> Option<Running> {
        static STARTED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("toren-wayland-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).unwrap();
        let listener = UnixListener::bind(folder.join("wayland-0")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let child = Command::new(program)
            .args(args)
            .env("XDG_RUNTIME_DIR", &folder)
            .env("WAYLAND_DISPLAY", "wayland-0")
            .env_remove("WAYLAND_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                std::fs::remove_dir_all(&folder).unwrap();
                return None;
            }
            child => child.unwrap(),
        };
        let started = Instant::now();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
            }
            if let Some(status) = child.try_wait().unwrap() {
                panic!("{program} ended without connecting: {status}");
            }
            assert!(started.elapsed() < LIMIT, "{program} does not connect");
            std::thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        Some(Running {
            client: Client::new(screen, Layout::Swedish),
            windows: Windows::default(),
            stream,
            child,
            started,
            folder,
        })
    }

    /// Serve the program until `done`, or until it ends the connection. Returns whether it is still there.
    pub fn run(&mut self, mut done: impl FnMut(&Windows) -> bool) -> bool {
        while !done(&self.windows) {
            assert!(self.started.elapsed() < LIMIT, "the program takes too long");
            for window in std::mem::take(&mut self.windows.opened) {
                self.client.configure(window, 0, 0, States::ACTIVE);
            }
            let time = self.started.elapsed().as_millis() as u32;
            for window in std::mem::take(&mut self.windows.drawn) {
                self.client.drawn(window, time);
            }
            self.send();
            match receive(&self.stream) {
                Ok((data, _)) if data.is_empty() => {
                    self.client.end(&mut self.windows);
                    return false;
                }
                Ok((data, files)) => {
                    if let Err(ended) = self.client.receive(&mut self.windows, &data, files) {
                        self.send();
                        panic!("the program broke the protocol: {}", ended.reason);
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                // It ended with events that it had not read.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {
                    self.client.end(&mut self.windows);
                    return false;
                }
                Err(e) => panic!("{e}"),
            }
        }
        true
    }

    pub fn send(&mut self) {
        let files = self.client.output_files();
        let files: Vec<RawFd> = files.iter().map(AsRawFd::as_raw_fd).collect();
        let output = self.client.output();
        let len = output.len();
        // The program may be gone: then reading says so.
        let sent = if files.is_empty() {
            0
        } else {
            send_files(&self.stream, output[0], &files)
        };
        let _ = self.stream.write_all(&output[sent..]);
        self.client.sent(len);
    }

    /// What the program wrote, when its connection has ended.
    pub fn written(&mut self) -> String {
        let mut text = String::new();
        let output = self.child.stdout.take().expect("the first time");
        io::BufReader::new(output)
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    /// Wait for the end of the program, whose connection has ended.
    pub fn status(&mut self) -> ExitStatus {
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(self.started.elapsed() < LIMIT, "the program does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
