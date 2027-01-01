// SPDX-License-Identifier: MIT OR Apache-2.0

//! A window on a Wayland desktop, without any library: four coloured fields, then a change in the middle of them.
//! It stays until a line is typed, or the user closes it. With a number it opens as many windows. A press of a mouse
//! button, a turn of the wheel and the key A, with Shift or without, leave a small square where the mouse is.
//! C copies a text to the clipboard, and V leaves a square if that text is there.
//! M opens a menu of one colour beside the mouse, which closes with the next key.
//! With `part` after the number the first window has a part with a picture of its own, half transparent, which follows
//! the clicks. With `bar` instead a press of the left button moves the window, as in a title bar. N
//! minimizes it, and F makes it as large as the screen. With `turns` the windows come one at a time, as the questions of
//! an installer do: Enter closes one and opens the next.

// The system reads and writes what the compiler does not see.
#![allow(unused_assignments)]

#[allow(unused_macros)]
mod call;

use call::call;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;

const MMAP: usize = 9;
const POLL: usize = 7;
const SENDMSG: usize = 46;
const RECVMSG: usize = 47;
const FCNTL: usize = 72;
const FTRUNCATE: usize = 77;
const PIPE2: usize = 293;
const MEMFD_CREATE: usize = 319;

const WIDTH: usize = 320;
const HEIGHT: usize = 200;
const LEN: usize = WIDTH * HEIGHT * 4;
/// Left and right of the upper half, and of the lower one. Then the field in the middle.
const FIELDS: [u32; 4] = [0xffd0_3010, 0xff10_c040, 0xff20_40e0, 0xffe0_c020];
const MIDDLE: u32 = 0xffe0_10d0;
/// Of the squares: for the left button, the others, the wheel turned up, and down, A without Shift, with it, and V.
const SQUARES: [u32; 7] = [
    0xff10_e0e0,
    0xff80_2080,
    0xffa0_ffa0,
    0xff60_3010,
    0xff30_6090,
    0xfff0_90b0,
    0xff70_b030,
];
/// Half as wide.
const SQUARE: usize = 8;
/// The colour and the size of the menu.
const MENU_COLOUR: u32 = 0xff20_60f0;
const MENU_SIZE: [usize; 2] = [64, 32];
const TEXT: &str = "A text from the clipboard";
/// Of the part: half of what is under it is seen.
const PART: u32 = 0x8000_0080;
const PART_SIDE: usize = 40;

// Our names for the objects. Servers want them to be used in order.
const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
const READY: u32 = 3;
const COMPOSITOR: u32 = 4;
const SHM: u32 = 5;
const SHELL: u32 = 6;
const SEAT: u32 = 7;
const POINTER: u32 = 8;
const KEYBOARD: u32 = 9;
const COPIES: u32 = 10;
const CLIPBOARD: u32 = 11;
const SOURCE: u32 = 12;
const POOL: u32 = 13;
const PLACE: u32 = 14;
const MENU: u32 = 15;
const MENU_SURFACE: u32 = 16;
const POPUP: u32 = 17;
const MENU_BUFFER: u32 = 18;
/// Of the first window. The next one has the numbers after them.
const SURFACE: u32 = 19;
const SHELL_SURFACE: u32 = 20;
const TOPLEVEL: u32 = 21;
const BUFFER: u32 = 22;
const NUMBERS: u32 = 4;

struct Connection {
    stream: UnixStream,
    received: Vec<u8>,
    files: Vec<File>,
}

fn text(text: &str) -> Vec<u32> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    let len = bytes.len() as u32;
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let words = bytes.chunks(4);
    let words = words.map(|word| u32::from_ne_bytes(word.try_into().unwrap()));
    [len].into_iter().chain(words).collect()
}

impl Connection {
    /// With an open file, if there is one.
    fn send(&self, object: u32, opcode: u32, args: &[u32], file: Option<usize>) {
        let size = 8 + 4 * args.len() as u32;
        let words: Vec<u32> = [&[object, size << 16 | opcode], args].concat();
        // One `SCM_RIGHTS` message with one number.
        let control = [20u64, 1 | 1 << 32, file.unwrap_or(0) as u64];
        let vector = [words.as_ptr() as usize, size as usize];
        let (at, len) = match file {
            Some(_) => (control.as_ptr() as usize, 24),
            None => (0, 0),
        };
        let message = [0, 0, vector.as_ptr() as usize, 1, at, len, 0];
        let socket = self.stream.as_raw_fd() as usize;
        let sent = call(SENDMSG, [socket, message.as_ptr() as usize, 0, 0, 0, 0]);
        assert_eq!(sent, size as isize, "the message was not sent");
    }

    /// The next event: object, opcode and arguments. `None` at the end of the connection.
    fn event(&mut self) -> Option<(u32, u32, Vec<u32>)> {
        loop {
            let words = self.received.chunks_exact(4);
            let words = words.map(|word| u32::from_ne_bytes(word.try_into().unwrap()));
            let words: Vec<u32> = words.collect();
            if let [object, second, ref args @ ..] = words[..] {
                let size = (second >> 16) as usize;
                if self.received.len() >= size {
                    let args = args[..size / 4 - 2].to_vec();
                    self.received.drain(..size);
                    if object == DISPLAY && second & 0xffff == 0 {
                        panic!("the server reports an error: {args:?}");
                    }
                    return Some((object, second & 0xffff, args));
                }
            }
            if self.receive() == 0 {
                return None;
            }
        }
    }

    /// More events, and the open files that came with them. Returns how many bytes there were.
    fn receive(&mut self) -> usize {
        let (mut data, mut control) = ([0u8; 4096], [0u64; 32]);
        let vector = [data.as_mut_ptr() as usize, data.len()];
        let at = control.as_mut_ptr() as usize;
        let mut message = [0, 0, vector.as_ptr() as usize, 1, at, 256, 0];
        let socket = self.stream.as_raw_fd() as usize;
        let len = call(RECVMSG, [socket, message.as_mut_ptr() as usize, 0, 0, 0, 0]);
        // At most one message with numbers, each of 32 bits.
        let end = message[5].min(control[0] as usize);
        for i in 0..end.saturating_sub(16) / 4 {
            let number = (control[2 + i / 2] >> (i % 2 * 32)) as i32;
            // SAFETY: the system made it for this program just now.
            self.files.push(unsafe { File::from_raw_fd(number) });
        }
        let len = len.max(0) as usize;
        self.received.extend(&data[..len]);
        len
    }

    fn sync(&mut self) -> Vec<(u32, u32, Vec<u32>)> {
        self.send(DISPLAY, 0, &[READY], None);
        let mut events = Vec::new();
        loop {
            match self.event().expect("the server has gone") {
                (READY, ..) => return events,
                event => events.push(event),
            }
        }
    }
}

fn interface(args: &[u32]) -> String {
    let bytes: Vec<u8> = args[2..]
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect();
    let len = args[1] as usize - 1;
    String::from_utf8_lossy(&bytes[..len]).into()
}

/// As if the server had sent it: a key that no keyboard has.
fn no_key() -> impl Iterator<Item = u8> {
    let event = [KEYBOARD, 24 << 16 | 3, 0, 0, u32::MAX, 1];
    event.into_iter().flat_map(u32::to_ne_bytes)
}

fn main() {
    let count: u32 = std::env::args().nth(1).map_or(1, |n| n.parse().unwrap());
    let more = std::env::args().nth(2);
    let with_part = more.as_deref() == Some("part");
    let has_bar = more.as_deref() == Some("bar");
    let in_turns = more.as_deref() == Some("turns");
    let Ok(path) = std::env::var("WAYLAND_DISPLAY") else {
        println!("there is no desktop");
        return;
    };
    let path = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(folder) if !path.starts_with('/') => format!("{folder}/{path}"),
        _ => path,
    };
    let mut server = Connection {
        stream: UnixStream::connect(path).expect("cannot connect"),
        received: Vec::new(),
        files: Vec::new(),
    };

    server.send(DISPLAY, 1, &[REGISTRY], None);
    let globals: HashMap<String, u32> = server
        .sync()
        .iter()
        .filter(|(object, ..)| *object == REGISTRY)
        .map(|(_, _, args)| (interface(args), args[0]))
        .collect();
    for (name, version, object) in [
        ("wl_compositor", 4, COMPOSITOR),
        ("wl_shm", 1, SHM),
        ("xdg_wm_base", 1, SHELL),
        ("wl_seat", 1, SEAT),
    ] {
        let args = [&[globals[name]][..], &text(name), &[version, object]].concat();
        server.send(REGISTRY, 0, &args, None);
    }

    server.send(SEAT, 0, &[POINTER], None);
    server.send(SEAT, 1, &[KEYBOARD], None);
    let name = "wl_data_device_manager";
    let args = [&[globals[name]][..], &text(name), &[1, COPIES]].concat();
    server.send(REGISTRY, 0, &args, None);
    server.send(COPIES, 1, &[CLIPBOARD, SEAT], None);
    server.send(COPIES, 0, &[SOURCE], None);
    server.send(SOURCE, 0, &text("text/plain"), None);

    let name = c"picture";
    let file = call(MEMFD_CREATE, [name.as_ptr() as usize, 3, 0, 0, 0, 0]) as usize;
    let menu_at = LEN * count as usize + PART_SIDE * PART_SIDE * 4;
    let len = menu_at + MENU_SIZE[0] * MENU_SIZE[1] * 4;
    assert_eq!(call(FTRUNCATE, [file, len, 0, 0, 0, 0]), 0);
    // `F_ADD_SEALS`: it stays as long as it is, as the server may want.
    assert_eq!(call(FCNTL, [file, 1033, 2, 0, 0, 0]), 0);
    // To read and to write, shared.
    let pixels = call(MMAP, [0, len, 3, 1, file, 0]);
    assert!(pixels > 0, "mmap: {pixels}");
    // SAFETY: just mapped, and never unmapped. The server only reads it.
    let pixels = unsafe { std::slice::from_raw_parts_mut(pixels as *mut u32, len / 4) };
    let (pixels, of_part) = pixels.split_at_mut(WIDTH * HEIGHT * count as usize);
    let (of_part, of_menu) = of_part.split_at_mut(PART_SIDE * PART_SIDE);
    of_part.fill(PART);
    of_menu.fill(MENU_COLOUR);
    server.send(SHM, 0, &[POOL, len as u32], Some(file));
    let menu_size = MENU_SIZE.map(|n| n as u32);
    let [width, height] = menu_size;
    let shape = [MENU_BUFFER, menu_at as u32, width, height, width * 4, 1];
    server.send(POOL, 0, &shape, None);

    let open_window = |server: &Connection, window: u32| {
        let my = |object: u32| object + window * NUMBERS;
        server.send(COMPOSITOR, 0, &[my(SURFACE)], None);
        server.send(SHELL, 2, &[my(SHELL_SURFACE), my(SURFACE)], None);
        server.send(my(SHELL_SURFACE), 1, &[my(TOPLEVEL)], None);
        server.send(my(TOPLEVEL), 2, &text("four fields"), None);
        server.send(my(SURFACE), 6, &[], None);
        let shape = [
            LEN as u32 * window,
            WIDTH as u32,
            HEIGHT as u32,
            WIDTH as u32 * 4,
            0,
        ];
        let args = [&[my(BUFFER)], &shape[..]].concat();
        server.send(POOL, 0, &args, None);
    };
    let close_window = |server: &Connection, window: u32| {
        for object in [TOPLEVEL, SHELL_SURFACE, SURFACE] {
            server.send(object + window * NUMBERS, 0, &[], None);
        }
    };
    for window in 0..if in_turns { 1 } else { count } {
        open_window(&server, window);
    }
    // The numbers after the windows' own.
    let [parts, part, sub, picture, region] =
        std::array::from_fn(|i| SURFACE + count * NUMBERS + i as u32);
    let set_part = |server: &Connection, x: u32, y: u32| {
        server.send(sub, 1, &[x, y], None);
    };
    if with_part {
        let name = "wl_subcompositor";
        let args = [&[globals[name]][..], &text(name), &[1, parts]].concat();
        server.send(REGISTRY, 0, &args, None);
        server.send(COMPOSITOR, 0, &[part], None);
        server.send(parts, 1, &[sub, part, SURFACE], None);
        let side = PART_SIDE as u32;
        let shape = [picture, LEN as u32 * count, side, side, side * 4, 0];
        server.send(POOL, 0, &shape, None);
        // The mouse goes through it.
        server.send(COMPOSITOR, 1, &[region], None);
        server.send(part, 5, &[region], None);
        server.send(part, 1, &[picture, 0, 0], None);
        server.send(part, 6, &[], None);
        set_part(&server, 270, 150);
    }
    let everything = [0, 0, WIDTH as u32, HEIGHT as u32];
    let middle = [WIDTH / 4, HEIGHT / 4, WIDTH / 2, HEIGHT / 2].map(|n| n as u32);
    let first_frame = if with_part { region + 1 } else { parts };
    // For each request to hear when a picture was seen, its window.
    let mut frames: Vec<u32> = Vec::new();
    let mut open = vec![true; count as usize];
    // The window that the mouse is over, and where, in whole pixels.
    let mut mouse = (0, [0, 0]);
    // The window that gets the keys, and whether Shift is held.
    let (mut focus, mut shift) = (0, false);
    let (mut input, mut typed) = (0u32, false);
    let mut has_menu = false;
    // It asked for the whole screen, and has no answer yet.
    let mut asked = false;
    // What stands for the clipboard, and where its text comes from after V.
    let (mut offer, mut pasting) = (0, None::<File>);
    while open.contains(&true) && !typed {
        if server.received.is_empty() {
            // What is typed, or an event.
            let socket = server.stream.as_raw_fd() as u32;
            let paste = pasting
                .as_ref()
                .map_or(u32::MAX, |pipe| pipe.as_raw_fd() as u32);
            let mut files = [input, socket, paste].map(|file| 1u64 << 32 | u64::from(file));
            assert!(call(POLL, [files.as_mut_ptr() as usize, 3, usize::MAX, 0, 0, 0]) > 0);
            if files[0] >> 48 != 0 {
                typed = std::io::stdin().read(&mut [0]).unwrap() > 0;
                // Nothing is typed any more.
                input = u32::MAX;
            }
            if files[2] >> 48 != 0
                && let Some(mut pipe) = pasting.take()
            {
                let mut pasted = String::new();
                pipe.read_to_string(&mut pasted).unwrap();
                println!("pasted: {pasted}");
                if pasted == TEXT {
                    server.received.extend(no_key());
                }
                continue;
            }
            if files[1] >> 48 == 0 {
                continue;
            }
        }
        let Some((object, opcode, args)) = server.event() else {
            println!("the server ended the connection");
            return;
        };
        let mut square = None;
        let closes = object == KEYBOARD && opcode == 3 && args[3] == 1 || object == POPUP;
        if has_menu && closes && (object, opcode) != (POPUP, 0) {
            for object in [POPUP, MENU_SURFACE, MENU] {
                server.send(object, 0, &[], None);
            }
            has_menu = false;
            println!("the menu closed");
            continue;
        }
        if object == POINTER {
            let place = |x: u32, y: u32| [x, y].map(|n| (n as i32 >> 8).max(0) as usize);
            match (opcode, &args[..]) {
                (0, &[_, surface, x, y]) => mouse = (surface, place(x, y)),
                (2, &[_, x, y]) => mouse.1 = place(x, y),
                (3, &[serial, _, 0x110, 1]) if has_bar => {
                    let toplevel = mouse.0 - SURFACE + TOPLEVEL;
                    server.send(toplevel, 5, &[SEAT, serial], None);
                }
                (3, &[_, _, button, 1]) => square = Some(usize::from(button != 0x110)),
                (4, &[_, 0, value]) => square = Some(2 + usize::from(value as i32 > 0)),
                _ => {}
            }
            if square.is_none() {
                continue;
            }
        } else if object == KEYBOARD {
            match (opcode, &args[..]) {
                // The keymap, which it does not need.
                (0, _) => drop(server.files.remove(0)),
                (1, &[_, surface, ..]) if surface != MENU => focus = surface,
                (3, &[_, _, key @ (49 | 33), 1]) if has_bar => {
                    let opcode = if key == 49 { 13 } else { 9 };
                    server.send(focus - SURFACE + TOPLEVEL, opcode, &[], None);
                }
                // Long after the key it asks for the whole screen, as a busy program does, and waits for the answer.
                (3, &[_, _, 38, 1]) if has_bar => {
                    std::thread::sleep(std::time::Duration::from_secs(6));
                    server.send(focus - SURFACE + TOPLEVEL, 11, &[0], None);
                    asked = true;
                }
                (3, &[_, _, 28, 1]) if in_turns => {
                    let window = (focus - SURFACE) / NUMBERS;
                    close_window(&server, window);
                    open[window as usize] = false;
                    println!("window {window} is done");
                    // Long enough for the desktop to give the keys to somebody else.
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if window + 1 < count {
                        open_window(&server, window + 1);
                    }
                }
                (3, &[_, _, 30, 1]) => square = Some(4 + usize::from(shift)),
                (3, &[_, _, u32::MAX, 1]) => square = Some(6),
                (3, &[serial, _, 50, 1]) => {
                    server.send(SHELL, 1, &[PLACE], None);
                    server.send(PLACE, 1, &menu_size, None);
                    let [x, y] = mouse.1.map(|n| n as u32);
                    // A little to the right of the mouse and below it, and moved if there is no room.
                    server.send(PLACE, 2, &[x, y, SQUARE as u32, SQUARE as u32], None);
                    server.send(PLACE, 3, &[8], None);
                    server.send(PLACE, 4, &[8], None);
                    server.send(PLACE, 5, &[3], None);
                    server.send(COMPOSITOR, 0, &[MENU], None);
                    server.send(SHELL, 2, &[MENU_SURFACE, MENU], None);
                    let parent = focus - SURFACE + SHELL_SURFACE;
                    server.send(MENU_SURFACE, 2, &[POPUP, parent, PLACE], None);
                    server.send(PLACE, 0, &[], None);
                    server.send(POPUP, 1, &[SEAT, serial], None);
                    server.send(MENU, 6, &[], None);
                    has_menu = true;
                }
                (3, &[serial, _, 46, 1]) => server.send(CLIPBOARD, 1, &[SOURCE, serial], None),
                (3, &[_, _, 47, 1]) if offer != 0 => {
                    let mut ends = [0i32; 2];
                    let made = call(PIPE2, [ends.as_mut_ptr() as usize, 0, 0, 0, 0, 0]);
                    assert_eq!(made, 0);
                    // SAFETY: they are new.
                    let [from, to] = ends.map(|end| unsafe { File::from_raw_fd(end) });
                    let number = to.as_raw_fd() as usize;
                    server.send(offer, 1, &text("text/plain"), Some(number));
                    pasting = Some(from);
                }
                (4, &[_, held, ..]) => shift = held & 1 != 0,
                _ => {}
            }
            if square.is_none() {
                continue;
            }
        } else if object == SOURCE && opcode == 1 {
            let mut file = server.files.remove(0);
            file.write_all(TEXT.as_bytes()).unwrap();
            continue;
        } else if object == MENU_SURFACE && has_menu {
            server.send(MENU_SURFACE, 4, &args, None);
            server.send(MENU, 1, &[MENU_BUFFER, 0, 0], None);
            server.send(MENU, 6, &[], None);
            continue;
        } else if object == CLIPBOARD {
            if opcode == 5 {
                offer = args[0];
            }
            continue;
        } else if object < SURFACE || object >= 0xff00_0000 {
            continue;
        }
        let frame = object.checked_sub(first_frame);
        let window = match frame {
            _ if square.is_some() => {
                let surface = if object == KEYBOARD { focus } else { mouse.0 };
                (surface - SURFACE) / NUMBERS
            }
            Some(frame) => frames[frame as usize],
            None => (object - SURFACE) / NUMBERS,
        };
        if !open[window as usize] {
            // It came before the server heard of the end.
            continue;
        }
        let my = |object: u32| object + window * NUMBERS;
        let own = &mut pixels[window as usize * WIDTH * HEIGHT..][..WIDTH * HEIGHT];
        let show = |server: &Connection, area: [u32; 4]| {
            server.send(my(SURFACE), 1, &[my(BUFFER), 0, 0], None);
            server.send(my(SURFACE), 9, &area, None);
        };
        if let Some(square) = square {
            let [x, y] = mouse.1.map(|n| n.saturating_sub(SQUARE));
            for row in own.chunks_mut(WIDTH).skip(y).take(2 * SQUARE) {
                let row = row.iter_mut().skip(x).take(2 * SQUARE);
                row.for_each(|pixel| *pixel = SQUARES[square]);
            }
            if with_part && window == 0 {
                set_part(&server, x as u32, y as u32);
            }
            let side = 2 * SQUARE as u32;
            show(&server, [x as u32, y as u32, side, side]);
            server.send(my(SURFACE), 6, &[], None);
            println!("a square in window {window}");
            continue;
        }
        match (object.wrapping_sub(my(0)), opcode) {
            // The four fields were on the screen.
            _ if frame.is_some() => {
                let [left, top, width, height] = middle.map(|n| n as usize);
                for row in own.chunks_mut(WIDTH).skip(top).take(height) {
                    row[left..left + width].fill(MIDDLE);
                }
                show(&server, middle);
                server.send(my(SURFACE), 6, &[], None);
                println!("window {window} is shown");
            }
            // The size is known. Later also that the window got the focus, or lost it, which changes nothing.
            (SHELL_SURFACE, 0) => {
                server.send(my(SHELL_SURFACE), 4, &args, None);
                if frames.contains(&window) {
                    server.send(my(SURFACE), 6, &[], None);
                    if core::mem::take(&mut asked) {
                        println!("window {window} has an answer");
                        server.received.extend(no_key());
                    }
                    continue;
                }
                for (at, pixel) in own.iter_mut().enumerate() {
                    let (x, y) = (at % WIDTH, at / WIDTH);
                    *pixel = FIELDS[y / (HEIGHT / 2) * 2 + x / (WIDTH / 2)];
                }
                show(&server, everything);
                server.send(my(SURFACE), 3, &[first_frame + frames.len() as u32], None);
                frames.push(window);
                server.send(my(SURFACE), 6, &[], None);
            }
            (TOPLEVEL, 1) => {
                println!("window {window} was closed");
                close_window(&server, window);
                open[window as usize] = false;
            }
            _ => {}
        }
    }
    println!("the end");
}
