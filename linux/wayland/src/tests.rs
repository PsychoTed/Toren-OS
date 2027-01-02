// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::surface::{Buffer, Fit, Pool};
use crate::wire::{Event, event};
use crate::*;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use proptest::prelude::*;

const SCREEN: Screen = Screen {
    width: 800,
    height: 600,
    millimetres: (0, 0),
    refresh: 60_000,
    scale: PIXEL,
    card: Some(0xe280),
};

/// Its memories are as long as the files say.
#[derive(Default)]
struct Log {
    open: Vec<Window>,
    lines: Vec<String>,
}

impl Log {
    fn known(&self, window: Window) {
        assert!(self.open.contains(&window), "window {window} is not open");
    }
}

impl Host for Log {
    type File = u32;
    type Memory = u32;

    fn map(&mut self, file: u32, len: u32) -> Option<u32> {
        (len <= file).then_some(len)
    }

    fn new_file(&mut self, data: &[u8]) -> Option<u32> {
        Some(data.len() as u32)
    }

    fn grow(&mut self, memory: &mut u32, len: u32) -> bool {
        assert!(len > *memory);
        *memory = len;
        len < 1 << 20
    }

    fn open(&mut self, window: Window) {
        assert!(!self.open.contains(&window));
        self.open.push(window);
        self.lines.push("open".into());
    }

    fn close(&mut self, window: Window) {
        self.known(window);
        self.open.retain(|open| *open != window);
        self.lines.push("close".into());
    }

    fn set_title(&mut self, window: Window, title: &str) {
        self.known(window);
        self.lines.push(format!("title {title}"));
    }

    fn set_program(&mut self, window: Window, name: &str) {
        self.known(window);
        self.lines.push(format!("program {name}"));
    }

    fn draws_own_bar(&mut self, window: Window, own: bool) {
        self.known(window);
        self.lines.push(format!("own bar {own}"));
    }

    fn set_limits(&mut self, window: Window, least: (u32, u32), most: (u32, u32)) {
        self.known(window);
        self.lines.push(format!("limits {least:?} {most:?}"));
    }

    fn wish(&mut self, window: Window, wish: Wish) {
        self.known(window);
        self.lines.push(format!("{wish:?}"));
    }

    fn set_pointer(&mut self, window: Window, shape: PointerShape) {
        self.known(window);
        self.lines.push(format!("mouse {shape:?}"));
    }

    fn copy(&mut self, types: Option<Types>) {
        self.lines.push(format!("copy {types:?}"));
    }

    fn paste(&mut self, form: &str, file: u32) {
        self.lines.push(format!("paste {form} {file}"));
    }

    fn show(&mut self, window: Window, content: &Content<'_, u32>, changed: &[Rect]) {
        self.known(window);
        // What the host is promised.
        for (i, layer) in content.layers.iter().enumerate() {
            let picture = &layer.picture;
            let Picture { width, height, .. } = *picture;
            assert!(width > 0 && height > 0);
            // Of a stretched picture the memory has another number of pixels, and the last ones are the farthest.
            let (width, height) = match &picture.stretch {
                None => (width, height),
                Some(stretch) => {
                    let first = (stretch.source(0, 0), stretch.source(1, 0));
                    let last = (stretch.source(0, width - 1), stretch.source(1, height - 1));
                    assert!(first <= last);
                    (last.0 + 1, last.1 + 1)
                }
            };
            assert!(picture.stride >= width * 4);
            let end = picture.offset + picture.stride * (height - 1) + width * 4;
            assert!(end <= *picture.memory, "outside the memory");
            if content.layers.len() == 1 && picture.scale == content.scale {
                let whole = (content.width, content.height, content.scale);
                assert_eq!(whole, (picture.width, picture.height, picture.scale));
                assert_eq!((layer.x, layer.y), (0, 0));
                continue;
            }
            self.lines.push(format!(
                "{i}: {}x{} at {},{}",
                picture.width, picture.height, layer.x, layer.y
            ));
            for part in changed {
                if let Some(covered) = layer.covers(*part, content.scale) {
                    assert!(part.x <= covered.x && part.y <= covered.y);
                    let (right, bottom) = (
                        covered.x + covered.width - 1,
                        covered.y + covered.height - 1,
                    );
                    assert!(right < part.x + part.width && bottom < part.y + part.height);
                    for (x, y) in [(covered.x, covered.y), (right, bottom)] {
                        let (x, y) = layer.source(x, y, content.scale);
                        assert!(x < width && y < height, "outside the picture");
                    }
                }
            }
        }
        let Content { width, height, .. } = *content;
        let mut line = match content.layers {
            [layer] => match &layer.picture.stretch {
                None => format!("{width}x{height} at {}:", layer.picture.offset),
                Some(_) => {
                    let source = |x, y| layer.source(x, y, content.scale);
                    let ends = (source(0, 0), source(width - 1, height - 1));
                    format!("{width}x{height} of {ends:?}:")
                }
            },
            _ => format!("{width}x{height}:"),
        };
        for part in changed {
            assert!(part.width > 0 && part.x + part.width <= width);
            assert!(part.height > 0 && part.y + part.height <= height);
            line += &format!(" {},{} {}x{}", part.x, part.y, part.width, part.height);
        }
        self.lines.push(line);
    }
}

struct Session {
    client: Client<Log>,
    log: Log,
}

/// The numbers that [`Session::with_window`] uses.
const REGISTRY: u32 = 2;
const COMPOSITOR: u32 = 3;
const SHM: u32 = 4;
const SHELL: u32 = 5;
const POOL: u32 = 6;
const BUFFER: u32 = 7;
const SURFACE: u32 = 8;
const XDG: u32 = 9;
const TOPLEVEL: u32 = 10;
const DECORATIONS: u32 = 11;
const SEAT: u32 = 12;
const POINTER: u32 = 13;
const KEYBOARD: u32 = 14;
const SUBCOMPOSITOR: u32 = 15;
const PART: u32 = 16;
const SUBSURFACE: u32 = 17;
/// 10 by 10 pixels of the pool, with alpha.
const SMALL: u32 = 18;
const REGION: u32 = 19;
const FREE: u32 = 20;

impl Session {
    fn new() -> Session {
        Session {
            client: Client::new(SCREEN, Layout::Swedish),
            log: Log::default(),
        }
    }

    fn try_send(
        &mut self,
        object: u32,
        opcode: u16,
        put: impl FnOnce(&mut Event<'_>),
    ) -> Result<(), Ended> {
        let mut data = Vec::new();
        event(&mut data, object, opcode, put);
        self.client.receive(&mut self.log, &data, [])
    }

    fn text(&mut self, object: u32, opcode: u16, text: &str) {
        self.try_send(object, opcode, |e| e.string(text)).unwrap();
    }

    fn send(&mut self, object: u32, opcode: u16, words: &[u32]) {
        let sent = self.try_send(object, opcode, |e| words.iter().for_each(|w| e.uint(*w)));
        sent.unwrap();
    }

    /// The object, and the code of the error.
    fn refused(&mut self, object: u32, opcode: u16, words: &[u32]) -> (u32, u32) {
        self.events();
        let sent = self.try_send(object, opcode, |e| words.iter().for_each(|w| e.uint(*w)));
        let ended = sent.unwrap_err();
        let events = self.events();
        let (display, 0, error) = events.last().unwrap() else {
            panic!("{events:?}");
        };
        assert_eq!(*display, 1);
        // It stays ended.
        let again = self.client.receive(&mut self.log, &[], []);
        assert_eq!(again, Err(ended));
        (error[0], error[1])
    }

    /// The objects, the numbers of the events and the words in them.
    fn events(&mut self) -> Vec<(u32, u32, Vec<u32>)> {
        let words: Vec<u32> = self
            .client
            .output()
            .as_chunks()
            .0
            .iter()
            .map(|w| u32::from_le_bytes(*w))
            .collect();
        self.client.sent(usize::MAX);
        let mut rest = &words[..];
        let mut events = Vec::new();
        while let [object, second, ..] = rest {
            let (now, later) = rest.split_at((second >> 16) as usize / 4);
            events.push((*object, second & 0xffff, now[2..].to_vec()));
            rest = later;
        }
        assert!(rest.is_empty());
        events
    }

    /// Everything bound, and a pool of 100 rows of 100 pixels with one picture of them.
    fn bound() -> Session {
        let mut s = Session::new();
        s.send(1, 1, &[REGISTRY]);
        for (name, interface, version, object) in [
            (1, "wl_compositor", 4, COMPOSITOR),
            (2, "wl_shm", 1, SHM),
            (4, "xdg_wm_base", 5, SHELL),
            (5, "zxdg_decoration_manager_v1", 1, DECORATIONS),
            (6, "wl_seat", 5, SEAT),
        ] {
            let bind = |e: &mut Event<'_>| {
                e.uint(name);
                e.string(interface);
                e.uint(version);
                e.uint(object);
            };
            s.try_send(REGISTRY, 0, bind).unwrap();
        }
        s.client.receive(&mut s.log, &[], [40_000]).unwrap();
        s.send(SHM, 0, &[POOL, 40_000]);
        s.send(POOL, 0, &[BUFFER, 0, 100, 100, 400, 1]);
        s.send(COMPOSITOR, 0, &[SURFACE]);
        s.send(SEAT, 0, &[POINTER]);
        s
    }

    /// And a window that knows its size.
    fn with_window() -> Session {
        let mut s = Session::bound();
        s.send(SHELL, 2, &[XDG, SURFACE]);
        s.send(XDG, 1, &[TOPLEVEL]);
        s.text(TOPLEVEL, 2, "A title");
        s.send(SURFACE, 6, &[]);
        assert_eq!(s.lines(), ["open", "title A title"]);
        s.client.configure(SURFACE, 0, 0, States::ACTIVE);
        let events = s.events();
        let [.., (TOPLEVEL, 0, size), (XDG, 0, serial)] = &events[..] else {
            panic!("{events:?}");
        };
        assert_eq!(size[..], [0, 0, 4, 4]);
        s.send(XDG, 4, serial);
        s
    }

    /// The window shows a picture, and a small part of its own is at 20,30 in it.
    fn with_part() -> Session {
        let mut s = Session::with_window();
        let bind = |e: &mut Event<'_>| {
            e.uint(7);
            e.string("wl_subcompositor");
            e.uint(1);
            e.uint(SUBCOMPOSITOR);
        };
        s.try_send(REGISTRY, 0, bind).unwrap();
        s.send(COMPOSITOR, 0, &[PART]);
        s.send(COMPOSITOR, 1, &[REGION]);
        s.send(POOL, 0, &[SMALL, 0, 10, 10, 400, 0]);
        s.send(SUBCOMPOSITOR, 1, &[SUBSURFACE, PART, SURFACE]);
        s.send(SUBSURFACE, 1, &[20, 30]);
        s.show(PART, SMALL);
        assert_eq!(s.lines(), [""; 0]);
        s.show(SURFACE, BUFFER);
        let first = [
            "0: 100x100 at 0,0",
            "1: 10x10 at 20,30",
            "100x100: 0,0 100x100",
        ];
        assert_eq!(s.lines(), first);
        assert_eq!(s.events(), []);
        s
    }

    fn show(&mut self, surface: u32, buffer: u32) {
        self.send(surface, 1, &[buffer, 0, 0]);
        self.send(surface, 6, &[]);
    }

    fn changed(&mut self) -> String {
        self.lines().pop().unwrap_or_default()
    }

    fn lines(&mut self) -> Vec<String> {
        core::mem::take(&mut self.log.lines)
    }
}

#[test]
fn a_window_from_its_first_picture_to_its_end() {
    let mut s = Session::with_window();
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 2, &[0, 0, 5, 5]);
    s.send(SURFACE, 3, &[FREE]);
    assert_eq!(s.lines(), [""; 0]);
    s.send(SURFACE, 6, &[]);
    // All of it, whatever the program says that it changed.
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    assert_eq!(s.events(), [(BUFFER, 0, vec![])]);
    assert!(s.client.wants_drawn(SURFACE));
    s.client.drawn(SURFACE, 77);
    assert!(!s.client.wants_drawn(SURFACE));
    s.client.drawn(SURFACE, 78);
    assert_eq!(s.events(), [(FREE, 0, vec![77]), (1, 1, vec![FREE])]);

    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 2, &[90, 95, 20, 20]);
    s.send(SURFACE, 9, &[1, 2, 3, 4]);
    s.send(SURFACE, 9, &[200, 0, 3, 4]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 90,95 10x5 1,2 3x4"]);
    // The part without the program's own shadow.
    s.send(XDG, 3, &[10, 20, 50, 60]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["50x60 at 8040: 0,0 50x60"]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 2, &[0, 0, 12, 21]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["50x60 at 8040: 0,0 2x1"]);

    // Nothing to show: it has to begin again.
    s.events();
    s.send(SURFACE, 1, &[0, 0, 0]);
    s.send(SURFACE, 6, &[]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["close", "open"]);
    s.client.ask_to_close(SURFACE);
    assert_eq!(s.events(), [(TOPLEVEL, 1, vec![])]);
    s.send(TOPLEVEL, 0, &[]);
    assert_eq!(s.lines(), ["close"]);
    s.send(XDG, 0, &[]);
    s.send(SURFACE, 0, &[]);
    let gone = [TOPLEVEL, XDG, SURFACE].map(|object| (1, 1, vec![object]));
    assert_eq!(s.events(), gone);
    // The numbers are free.
    s.send(COMPOSITOR, 0, &[XDG]);
}

const VIEWPORTER: u32 = 23;
const VIEWPORT: u32 = 24;
const UNSET: u32 = -1i32 as u32;

/// Numbers of pixels as the program sends the ones for a part of a picture.
fn fixed<const N: usize>(numbers: [u32; N]) -> [u32; N] {
    numbers.map(|n| n * 256)
}

/// A window with a viewport, and its first picture shown.
fn with_viewport() -> Session {
    let mut s = Session::with_window();
    s.bind(12, "wp_viewporter", VIEWPORTER);
    s.send(VIEWPORTER, 1, &[VIEWPORT, SURFACE]);
    s.show(SURFACE, BUFFER);
    s.lines();
    s.events();
    s
}

#[test]
fn a_part_of_a_picture_in_its_own_size() {
    let mut s = with_viewport();
    s.send(VIEWPORT, 1, &fixed([10, 20, 30, 40]));
    assert_eq!(s.lines(), [""; 0]);
    // From the next commit on, and it needs no new picture.
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["30x40 at 8040: 0,0 30x40"]);
    // What changed is counted in the picture, or in what is shown.
    s.send(SURFACE, 9, &[12, 23, 4, 5]);
    s.send(SURFACE, 2, &[1, 1, 2, 2]);
    s.send(SURFACE, 9, &[0, 0, 5, 5]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["30x40 at 8040: 1,1 2x2 2,3 4x5"]);
    // The program's own shadow is cut off as well.
    s.send(XDG, 3, &[5, 6, 20, 20]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["20x20 at 10460: 0,0 20x20"]);
    s.send(XDG, 3, &[0, 0, 100, 100]);
    s.send(VIEWPORT, 1, &[-256i32 as u32; 4]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
}

#[test]
fn a_picture_in_another_size() {
    let mut s = with_viewport();
    // Larger: each pixel is there twice.
    s.send(VIEWPORT, 2, &[200, 200]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["200x200 of ((0, 0), (99, 99)): 0,0 200x200"]);
    s.send(SURFACE, 9, &[10, 10, 1, 1]);
    s.show(SURFACE, BUFFER);
    // One more than it takes, for sizes that do not fit so well.
    assert_eq!(s.lines(), ["200x200 of ((0, 0), (99, 99)): 20,20 3x3"]);
    // Smaller, as programs do on a screen with two pixels for each unit: none of the pixels is lost.
    s.send(VIEWPORT, 2, &[50, 50]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    s.send(SURFACE, 2, &[1, 1, 1, 1]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["100x100 at 0: 2,2 2x2"]);
    // One and a half pixels for each unit are shown as two.
    s.send(VIEWPORT, 1, &fixed([0, 0, 90, 60]));
    s.send(VIEWPORT, 2, &[60, 40]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["120x80 of ((0, 0), (89, 59)): 0,0 120x80"]);
    // A part that begins and ends in the middle of pixels.
    s.send(VIEWPORT, 1, &[128, 128, 640, 640]);
    s.send(VIEWPORT, 2, &[5, 5]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["5x5 of ((0, 0), (2, 2)): 0,0 5x5"]);
    // The last pixel, very large.
    s.send(VIEWPORT, 1, &fixed([99, 99, 1, 1]));
    s.send(VIEWPORT, 2, &[1000, 1000]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(
        s.lines(),
        ["1000x1000 of ((99, 99), (99, 99)): 0,0 1000x1000"]
    );
    // Without the viewport it is as before.
    s.send(VIEWPORT, 0, &[]);
    assert_eq!(s.lines(), [""; 0]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    // And there can be a new one.
    s.send(VIEWPORTER, 1, &[VIEWPORT, SURFACE]);
    s.send(VIEWPORTER, 0, &[]);
    s.send(VIEWPORT, 2, &[100, 50]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines().len(), 1);
}

#[test]
fn a_part_of_the_window_in_another_size() {
    let mut s = Session::with_part();
    s.bind(12, "wp_viewporter", VIEWPORTER);
    s.send(VIEWPORTER, 1, &[VIEWPORT, PART]);
    s.send(VIEWPORT, 2, &[40, 20]);
    s.send(PART, 6, &[]);
    assert_eq!(s.lines(), [""; 0]);
    s.send(SURFACE, 6, &[]);
    let shown = [
        "0: 100x100 at 0,0",
        "1: 40x20 at 20,30",
        "100x100: 20,30 10x10 20,30 40x20",
    ];
    assert_eq!(s.lines(), shown);
}

#[test]
fn the_mouse_over_a_picture_in_another_size() {
    let mut s = with_viewport();
    s.send(VIEWPORT, 2, &[50, 50]);
    s.send(XDG, 3, &[5, 6, 40, 40]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["80x80 at 4840: 0,0 80x80"]);
    s.events();
    s.client
        .pointer(SURFACE, [256, 512], PointerEvent::Motion, 1);
    let entered = s.events().into_iter().find(|event| event.0 == POINTER);
    let (_, 0, words) = entered.unwrap() else {
        panic!("not in the window");
    };
    assert_eq!(words[2..], fixed([6, 8]));
}

#[test]
fn viewports_that_make_no_sense() {
    let bad = UNSET;
    for (object, opcode, words, error) in [
        (VIEWPORTER, 1, &[FREE, SURFACE][..], (VIEWPORTER, 0)),
        (VIEWPORTER, 1, &[FREE, BUFFER], (1, 0)),
        (VIEWPORTER, 2, &[], (VIEWPORTER, 1)),
        (VIEWPORT, 3, &[], (VIEWPORT, 1)),
        (VIEWPORT, 1, &[0, 0, 0, 256], (VIEWPORT, 0)),
        (VIEWPORT, 1, &[bad, 0, 256, 256], (VIEWPORT, 0)),
        (VIEWPORT, 1, &[0, 0, 256, bad], (VIEWPORT, 0)),
        (VIEWPORT, 2, &[0, 1], (VIEWPORT, 0)),
        (VIEWPORT, 2, &[bad, 1], (VIEWPORT, 0)),
        (VIEWPORT, 2, &[1, bad - 1], (VIEWPORT, 0)),
    ] {
        let refused = with_viewport().refused(object, opcode, words);
        assert_eq!(refused, error, "{object} {opcode} {words:?}");
    }
    // These are only known to be wrong when they are used.
    for (opcode, words, error) in [
        (1, &[0, 0, 128, 256][..], 1),
        (1, &fixed([1, 0, 100, 100]), 2),
        (1, &[0, 1, 25_600, 25_600], 2),
        (1, &[i32::MAX as u32; 4], 2),
        (2, &[1 << 20, 1], 0),
        (2, &[1, i32::MAX as u32], 0),
    ] {
        let mut s = with_viewport();
        s.send(VIEWPORT, opcode, words);
        let refused = s.refused(SURFACE, 6, &[]);
        assert_eq!(refused, (VIEWPORT, error), "{opcode} {words:?}");
    }
    // The surface is gone, and its number is another one's.
    let mut s = Session::bound();
    s.bind(12, "wp_viewporter", VIEWPORTER);
    s.send(VIEWPORTER, 1, &[VIEWPORT, SURFACE]);
    s.send(SURFACE, 0, &[]);
    s.send(COMPOSITOR, 0, &[SURFACE]);
    assert_eq!(s.refused(VIEWPORT, 2, &[5, 5]), (VIEWPORT, 3));
}

#[test]
fn two_pixels_for_each_unit() {
    let mut s = Session::with_window();
    s.send(SURFACE, 8, &[2]);
    s.send(XDG, 3, &[5, 5, 40, 40]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["80x80 at 4040: 0,0 80x80"]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 2, &[6, 7, 1, 1]);
    s.send(SURFACE, 9, &[12, 14, 1, 1]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["80x80 at 4040: 2,4 2x2 2,4 1x1"]);
}

#[test]
fn the_mouse() {
    let mut s = Session::with_window();
    let left = PointerEvent::Button(Button::Left, true);
    // Nothing to be over yet.
    s.client.pointer(SURFACE, [1, 1], left, 5);
    assert_eq!(s.events(), []);
    s.send(SURFACE, 8, &[2]);
    s.send(XDG, 3, &[5, 6, 40, 40]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 6, &[]);
    s.events();
    // It counts from the corner of the picture, which has a shadow around the window.
    let [x, y] = [5 * 256 + 128, 6 * 256];
    s.client
        .pointer(SURFACE, [128, 0], PointerEvent::Motion, 10);
    let events = s.events();
    let [(POINTER, 0, enter), (POINTER, 5, _)] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(enter[1..], [SURFACE, x, y]);
    // The same place again is no news.
    s.client
        .pointer(SURFACE, [128, 0], PointerEvent::Motion, 11);
    s.client
        .pointer(SURFACE, [-1280, 0], PointerEvent::Motion, 12);
    let events = s.events();
    assert_eq!(events[1], (POINTER, 2, vec![12, 0, y]));
    s.client.pointer(SURFACE, [-1280, 0], left, 13);
    let events = s.events();
    assert_eq!(events[0].2[1..], [13, 0x110, 1]);
    // Up is negative, and away from the user.
    s.client
        .pointer(SURFACE, [-1280, 0], PointerEvent::Wheel(2), 14);
    let steps = -2i32 as u32;
    let turned = [
        (POINTER, 6, vec![0]),
        (POINTER, 8, vec![0, steps]),
        (POINTER, 4, vec![14, 0, -5120i32 as u32]),
        (POINTER, 5, vec![]),
    ];
    assert_eq!(s.events(), turned);

    // Another one, of a program that does not know which events belong together.
    s.try_send(REGISTRY, 0, |e| {
        e.uint(6);
        e.string("wl_seat");
        e.uint(1);
        e.uint(FREE);
    })
    .unwrap();
    assert_eq!(s.events(), [(FREE, 0, vec![3])]);
    s.send(FREE, 0, &[FREE + 1]);
    let events = s.events();
    let [(entered, 0, _)] = events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(entered, FREE + 1);
    // A picture for the mouse is no window.
    s.send(COMPOSITOR, 0, &[FREE + 2]);
    s.send(POINTER, 0, &[1, FREE + 2, 0, 0]);
    s.send(POINTER, 0, &[1, 0, 0, 0]);

    // The window goes, and the mouse with it, once.
    s.lines();
    s.send(TOPLEVEL, 0, &[]);
    let events = s.events();
    let what: Vec<_> = events.iter().map(|(object, n, _)| (*object, *n)).collect();
    assert_eq!(what, [(POINTER, 1), (FREE + 1, 1), (POINTER, 5), (1, 1)]);
    s.client.pointer(SURFACE, [0, 0], PointerEvent::Leave, 20);
    s.client.pointer(SURFACE, [0, 0], PointerEvent::Motion, 20);
    assert_eq!(s.events(), []);
    s.send(POINTER, 1, &[]);
    assert_eq!(s.refused(SHELL, 2, &[FREE + 3, FREE + 2]), (SHELL, 0));
}

impl Session {
    fn bind(&mut self, name: u32, interface: &str, object: u32) {
        self.bind_version(name, interface, 1, object);
    }

    fn bind_version(&mut self, name: u32, interface: &str, version: u32, object: u32) {
        let bind = |e: &mut Event<'_>| {
            e.uint(name);
            e.string(interface);
            e.uint(version);
            e.uint(object);
        };
        self.try_send(REGISTRY, 0, bind).unwrap();
    }

    /// With what games ask of the mouse, on [`MOVES`] and [`HOLDS`].
    fn with_moves() -> Session {
        let mut s = Session::with_window();
        s.bind(10, "zwp_relative_pointer_manager_v1", MOVES);
        s.bind(11, "zwp_pointer_constraints_v1", HOLDS);
        s.show(SURFACE, BUFFER);
        s.lines();
        s.events();
        s
    }
}

const MOVES: u32 = 21;
const HOLDS: u32 = 22;

#[test]
fn how_far_the_mouse_moved() {
    let mut s = Session::with_moves();
    s.send(MOVES, 1, &[FREE, POINTER]);
    let motion = PointerEvent::Motion;
    s.client.pointer(SURFACE, [2560, 2560], motion, 1);
    // It came from outside, so it has not moved in the window yet.
    let what: Vec<_> = s.events().iter().map(|(o, n, _)| (*o, *n)).collect();
    assert_eq!(what, [(POINTER, 0), (POINTER, 5)]);
    // Later than 2^32 microseconds.
    let late = 5_000_000;
    s.client.pointer(SURFACE, [2580, 2550], motion, late);
    let (low, back) = ((5_000_000_000u64 - (1 << 32)) as u32, -10i32 as u32);
    let moved = [
        (POINTER, 2, vec![late, 2580, 2550]),
        (FREE, 0, vec![1, low, 20, back, 20, back]),
        (POINTER, 5, vec![]),
    ];
    assert_eq!(s.events(), moved);
    // Nothing moved.
    s.client.pointer(SURFACE, [2580, 2550], motion, late);
    assert!(s.events().iter().all(|(object, ..)| *object != FREE));
    // Without its mouse it is silent, and nobody else's.
    s.send(POINTER, 1, &[]);
    s.events();
    s.client.pointer(SURFACE, [0, 0], motion, late);
    assert_eq!(s.events(), []);
    s.send(MOVES, 0, &[]);
    s.send(FREE, 0, &[]);
    assert_eq!(s.events(), [(1, 1, vec![MOVES]), (1, 1, vec![FREE])]);
}

#[test]
fn what_the_mouse_looks_like() {
    const SHAPES: u32 = 42;
    const DEVICE: u32 = 43;
    let mut s = Session::with_window();
    s.bind(15, "wp_cursor_shape_manager_v1", SHAPES);
    s.send(SHAPES, 1, &[DEVICE, POINTER]);
    s.show(SURFACE, BUFFER);
    s.lines();
    // Not over the window yet.
    s.send(DEVICE, 1, &[0, 9]);
    assert!(s.lines().is_empty());
    s.client
        .pointer(SURFACE, [256, 256], PointerEvent::Motion, 1);
    for (number, name) in [
        (9, "Text"),
        (4, "Hand"),
        (30, "Horizontal"),
        (31, "Vertical"),
        (29, "Falling"),
        (28, "Rising"),
        (6, "Arrow"),
    ] {
        s.send(DEVICE, 1, &[0, number]);
        assert_eq!(s.lines(), [format!("mouse {name}")]);
    }
    // Hidden, or a picture of the program's own: neither is shown.
    s.send(POINTER, 0, &[0, 0, 0, 0]);
    assert_eq!(s.lines(), ["mouse Arrow"]);
    s.client.pointer(SURFACE, [0, 0], PointerEvent::Leave, 2);
    s.send(DEVICE, 1, &[0, 9]);
    assert!(s.lines().is_empty());
    s.send(DEVICE, 0, &[]);
    assert_eq!(s.refused(SHAPES, 1, &[FREE, SURFACE]), (1, 0));
    let new = || {
        let mut s = Session::with_window();
        s.bind(15, "wp_cursor_shape_manager_v1", SHAPES);
        s.send(SHAPES, 1, &[DEVICE, POINTER]);
        s
    };
    assert_eq!(new().refused(DEVICE, 1, &[0, 0]), (DEVICE, 1));
    assert_eq!(new().refused(DEVICE, 1, &[0, 35]), (DEVICE, 1));
    assert_eq!(new().refused(SHAPES, 2, &[FREE, POINTER]), (SHAPES, 1));
}

#[test]
fn the_mouse_is_never_held() {
    let mut s = Session::with_moves();
    s.send(COMPOSITOR, 1, &[REGION]);
    s.send(HOLDS, 1, &[FREE, SURFACE, POINTER, REGION, 2]);
    s.send(FREE, 1, &[256, 256]);
    s.send(FREE, 2, &[0]);
    s.client.pointer(SURFACE, [1, 1], PointerEvent::Motion, 1);
    s.client.pointer(SURFACE, [900, 1], PointerEvent::Motion, 2);
    // It goes on like any other, and the program never hears that it is held.
    let events = s.events();
    assert!(events.iter().all(|(object, ..)| *object == POINTER));
    assert!(events.contains(&(POINTER, 2, vec![2, 900, 1])));
    // One for each surface, and another after that.
    s.send(FREE, 0, &[]);
    s.send(HOLDS, 2, &[FREE, SURFACE, POINTER, 0, 1]);
    s.send(FREE, 1, &[REGION]);
    assert_eq!(
        s.refused(HOLDS, 1, &[FREE + 9, SURFACE, POINTER, 0, 1]),
        (HOLDS, 1)
    );
    // It outlives its surface.
    let mut s = Session::with_moves();
    s.send(COMPOSITOR, 0, &[PART]);
    s.send(HOLDS, 1, &[FREE, PART, POINTER, 0, 1]);
    s.send(PART, 0, &[]);
    s.send(HOLDS, 0, &[]);
    s.send(FREE, 0, &[]);

    for (object, opcode, words, error) in [
        (MOVES, 1, &[FREE, SEAT][..], (1, 0)),
        (MOVES, 1, &[SHM, POINTER], (1, 0)),
        (MOVES, 2, &[], (MOVES, 1)),
        (HOLDS, 1, &[FREE, SHM, POINTER, 0, 1], (1, 0)),
        (HOLDS, 1, &[FREE, SURFACE, SHM, 0, 1], (1, 0)),
        (HOLDS, 1, &[FREE, SURFACE, POINTER, SHM, 1], (1, 0)),
        (HOLDS, 1, &[FREE, SURFACE, POINTER, 0, 3], (1, 1)),
        (HOLDS, 1, &[SHM, SURFACE, POINTER, 0, 1], (1, 0)),
        (HOLDS, 3, &[], (HOLDS, 1)),
    ] {
        let refused = Session::with_moves().refused(object, opcode, words);
        assert_eq!(refused, error, "{object} {opcode} {words:?}");
    }
    let mut s = Session::with_moves();
    s.send(HOLDS, 2, &[FREE, SURFACE, POINTER, 0, 1]);
    // That is for the other kind only.
    assert_eq!(s.refused(FREE, 2, &[0]), (FREE, 1));
}

#[test]
fn the_keyboard() {
    let mut s = Session::with_window();
    s.send(COMPOSITOR, 0, &[FREE]);
    s.client.focus(&mut s.log, SURFACE, true);
    // Nobody hears it, but it is down.
    s.client.key(SURFACE, 0x2a, true, 1);
    assert_eq!(s.events(), []);
    s.send(SEAT, 1, &[KEYBOARD]);
    let size = s.client.output_files()[0];
    let events = s.events();
    assert!(s.client.output_files().is_empty());
    assert_eq!(events[0], (KEYBOARD, 0, vec![1, size]));
    assert_eq!(events[1], (KEYBOARD, 5, vec![11, 500]));
    let [(_, 1, enter), (_, 4, modifiers)] = &events[2..] else {
        panic!("{events:?}");
    };
    assert_eq!(enter[1..], [SURFACE, 4, 42]);
    // Shift, and Num Lock.
    assert_eq!(modifiers[1..], [1, 0, 16, 0]);

    let mut key = |window, code, pressed| {
        s.client.key(window, code, pressed, 7);
        let events = s.events();
        let what = events.into_iter().map(|(object, n, words)| {
            assert_eq!(object, KEYBOARD);
            (n, words[1..].to_vec())
        });
        what.collect::<Vec<_>>()
    };
    assert_eq!(key(SURFACE, 0x14b, true), [(3, vec![7, 105, 1])]);
    // The keyboard repeats, which the program does itself.
    assert_eq!(key(SURFACE, 0x14b, true), []);
    assert_eq!(key(SURFACE, 0x14b, false), [(3, vec![7, 105, 0])]);
    assert_eq!(key(SURFACE, 0x14b, false), []);
    // An unknown one, and another window.
    assert_eq!(key(SURFACE, 0x1ff, true), []);
    assert_eq!(key(FREE, 0x1e, true), []);
    let caps_lock = [(3, vec![7, 58, 1]), (4, vec![1, 0, 18, 0])];
    assert_eq!(key(SURFACE, 0x3a, true), caps_lock);
    // All that are down come up. The locks stay.
    let up = [
        (3, vec![7, 42, 0]),
        (3, vec![7, 58, 0]),
        (4, vec![0, 0, 18, 0]),
    ];
    assert_eq!(key(SURFACE, 0, false), up);

    s.client.key(SURFACE, 0x1e, true, 8);
    s.events();
    s.client.focus(&mut s.log, FREE, false);
    assert_eq!(s.events(), []);
    // This one is no window.
    s.client.focus(&mut s.log, FREE, true);
    let events = s.events();
    assert_eq!((events.len(), events[0].1, events[0].2[1]), (1, 2, SURFACE));
    // No key is down when it comes back.
    s.client.focus(&mut s.log, SURFACE, true);
    let events = s.events();
    assert_eq!((events[0].1, &events[0].2[1..]), (1, &[SURFACE, 0][..]));
    // The focus goes with the window.
    s.send(TOPLEVEL, 0, &[]);
    assert_eq!(s.events()[0].1, 2);
    s.client.key(SURFACE, 0x1e, true, 9);
    assert_eq!(s.events(), []);
    s.send(KEYBOARD, 0, &[]);
    assert_eq!(s.events(), [(1, 1, vec![KEYBOARD])]);
}

/// It cannot make the host open files without end.
#[test]
fn a_program_that_takes_no_files() {
    let mut s = Session::bound();
    let refused = (FREE..FREE + 100).find(|n| s.try_send(SEAT, 1, |e| e.uint(*n)).is_err());
    assert_eq!(refused, Some(FREE + 28));
}

/// It misses motions, but not the buttons.
#[test]
fn a_program_that_does_not_read() {
    let mut s = Session::with_window();
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 6, &[]);
    for n in 0..100_000 {
        s.client.pointer(SURFACE, [n, 0], PointerEvent::Motion, 1);
    }
    assert!(s.client.output().len() < 70_000);
    let up = PointerEvent::Button(Button::Right, false);
    s.client.pointer(SURFACE, [7, 8], up, 2);
    let events = s.events();
    let [.., (POINTER, 2, place), (POINTER, 3, button), _] = &events[..] else {
        panic!("the button is missing");
    };
    assert_eq!(
        (&place[..], &button[2..]),
        (&[2, 7, 8][..], &[0x111, 0][..])
    );
}

#[test]
fn wishes_and_limits() {
    let mut s = Session::with_window();
    s.send(TOPLEVEL, 8, &[10, 20]);
    s.send(TOPLEVEL, 7, &[30, 0]);
    s.send(TOPLEVEL, 9, &[]);
    s.send(TOPLEVEL, 12, &[]);
    s.send(TOPLEVEL, 13, &[]);
    s.send(SURFACE, 6, &[]);
    let wanted = [
        "Maximize(true)",
        "Fullscreen(false)",
        "Minimize",
        "limits (10, 20) (30, 0)",
    ];
    assert_eq!(s.lines(), wanted);
    s.events();
    s.send(DECORATIONS, 1, &[FREE, TOPLEVEL]);
    // The window has no picture yet, so the program can choose. Without a wish the bar is Toren's.
    s.send(FREE, 1, &[1]);
    s.send(FREE, 2, &[]);
    s.send(FREE, 1, &[1]);
    let modes = [2, 1, 2, 1].map(|mode| (FREE, 0, vec![mode]));
    assert_eq!(s.events(), modes);
    let lines = ["own bar true", "own bar false", "own bar true"];
    assert_eq!(s.lines(), lines);
    // One on the screen keeps what it has.
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(SURFACE, 6, &[]);
    s.lines();
    s.events();
    s.send(FREE, 1, &[2]);
    assert_eq!(s.events(), [(FREE, 0, vec![1])]);
    assert_eq!(s.lines(), [""; 0]);
}

/// As GTK does it: before the window is one.
#[test]
fn a_program_with_a_title_bar_of_its_own() {
    let mut s = Session::bound();
    let bind = |e: &mut Event<'_>| {
        e.uint(9);
        e.string("org_kde_kwin_server_decoration_manager");
        e.uint(1);
        e.uint(FREE);
    };
    s.try_send(REGISTRY, 0, bind).unwrap();
    s.send(FREE, 0, &[FREE + 1, SURFACE]);
    s.events();
    s.send(FREE + 1, 1, &[1]);
    assert_eq!(s.events(), [(FREE + 1, 0, vec![1])]);
    s.send(SHELL, 2, &[XDG, SURFACE]);
    s.send(XDG, 1, &[TOPLEVEL]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["open", "own bar true"]);
    s.events();
    // It chooses the size itself, so nothing is said about edges yet.
    s.client.configure(SURFACE, 0, 0, States::ACTIVE);
    assert_eq!(s.events()[0], (TOPLEVEL, 0, vec![0, 0, 4, 4]));
    // The corners are the desktop's, so it hears that all edges are taken.
    s.client.configure(SURFACE, 400, 300, States::ACTIVE);
    let size = vec![400, 300, 5 * 4, 4, 5, 6, 7, 8];
    assert_eq!(s.events()[0], (TOPLEVEL, 0, size));
}

#[test]
fn who_draws_the_frame_in_the_older_protocol() {
    let mut s = Session::bound();
    s.events();
    let bind = |e: &mut Event<'_>| {
        e.uint(9);
        e.string("org_kde_kwin_server_decoration_manager");
        e.uint(1);
        e.uint(FREE);
    };
    s.try_send(REGISTRY, 0, bind).unwrap();
    // Before there is any window.
    assert_eq!(s.events(), [(FREE, 0, vec![2])]);
    s.send(FREE, 0, &[FREE + 1, SURFACE]);
    // Not none, but the program's own.
    s.send(FREE + 1, 1, &[0]);
    s.send(FREE + 1, 1, &[1]);
    s.send(FREE + 1, 1, &[2]);
    let modes = [2, 2, 1, 2].map(|mode| (FREE + 1, 0, vec![mode]));
    assert_eq!(s.events(), modes);
    s.send(FREE + 1, 0, &[]);
    assert_eq!(s.refused(FREE, 0, &[FREE + 1, SHM]), (1, 0));
}

/// The memory stays for the picture, also when the program has given up its names for both.
#[test]
fn a_pool_and_a_picture_that_go_early() {
    let mut s = Session::with_window();
    s.send(POOL, 2, &[50_000]);
    s.send(POOL, 1, &[]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    s.send(BUFFER, 0, &[]);
    s.events();
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    assert_eq!(s.events(), []);
}

#[test]
fn a_part_with_a_picture_of_its_own() {
    let mut s = Session::with_part();
    // It waits for the window, also with the place.
    s.send(PART, 9, &[1, 2, 3, 4]);
    s.send(PART, 3, &[FREE]);
    s.show(PART, SMALL);
    s.send(SUBSURFACE, 1, &[50, 60]);
    assert!(s.lines().is_empty() && !s.client.wants_drawn(SURFACE));
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.changed(), "100x100: 20,30 10x10 50,60 10x10");
    assert!(s.client.wants_drawn(SURFACE));
    s.client.drawn(SURFACE, 5);
    assert_eq!(s.events(), [(FREE, 0, vec![5]), (1, 1, vec![FREE])]);
    // Now it does not.
    s.send(SUBSURFACE, 5, &[]);
    s.send(PART, 9, &[1, 2, 3, 4]);
    s.show(PART, SMALL);
    assert_eq!(s.changed(), "100x100: 51,62 3x4");
    // The window has twice as many pixels for a unit, and the part has not.
    s.send(SURFACE, 8, &[2]);
    s.send(SURFACE, 9, &[0, 0, 1, 1]);
    s.show(SURFACE, BUFFER);
    s.send(SUBSURFACE, 1, &[-2i32 as u32, 45]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.changed(), "100x100: 0,90 16x10");
    s.send(PART, 9, &[1, 2, 3, 3]);
    s.show(PART, SMALL);
    assert_eq!(s.changed(), "100x100: 0,94 4x6");
    // Nothing was given back, because both pictures are still shown.
    assert_eq!(s.events(), []);
    s.send(POOL, 0, &[FREE, 0, 10, 10, 400, 1]);
    s.show(PART, FREE);
    assert_eq!(s.events(), [(SMALL, 0, vec![])]);
    // Without a picture it is not there, and the window is as before.
    s.lines();
    s.show(PART, 0);
    assert_eq!(s.lines(), ["100x100 at 0: 0,90 16x10"]);
    assert_eq!(s.events(), [(FREE, 0, vec![])]);
    s.show(PART, SMALL);
    assert_eq!(s.lines().len(), 3);
    // Also when it ends, and then the others that belong to it are left alone.
    s.send(PART, 0, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 0,90 16x10"]);
    s.send(SUBSURFACE, 1, &[1, 1]);
    s.send(SUBSURFACE, 2, &[SURFACE]);
    s.send(SUBSURFACE, 0, &[]);
    s.show(SURFACE, 0);
    assert_eq!(s.lines(), ["close"]);
}

#[test]
fn parts_in_their_order_and_in_each_other() {
    let mut s = Session::with_part();
    let (second, second_part) = (FREE, FREE + 1);
    s.send(COMPOSITOR, 0, &[second]);
    s.send(SUBCOMPOSITOR, 1, &[second_part, second, PART]);
    s.send(SUBSURFACE, 5, &[]);
    // It waits for the first part, which waits for nothing.
    s.send(POOL, 0, &[FREE + 2, 0, 5, 5, 400, 0]);
    s.show(second, FREE + 2);
    assert_eq!(s.lines(), [""; 0]);
    s.send(PART, 6, &[]);
    let everything = "0,0 100x100";
    let three = |first: &str, second: &str, third: &str, changed: &str| {
        [
            format!("0: {first}"),
            format!("1: {second}"),
            format!("2: {third}"),
            format!("100x100: {changed}"),
        ]
    };
    let (window, part, small) = ("100x100 at 0,0", "10x10 at 20,30", "5x5 at 20,30");
    assert_eq!(s.lines(), three(window, part, small, "20,30 5x5"));
    s.send(second_part, 3, &[PART]);
    s.send(PART, 6, &[]);
    assert_eq!(s.lines(), three(window, small, part, everything));
    // Under the window, with everything in it.
    s.send(SUBSURFACE, 3, &[SURFACE]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(s.lines(), three(small, part, window, everything));
    // Without the first part the second has no place.
    s.send(SUBSURFACE, 0, &[]);
    assert_eq!(s.lines(), ["100x100 at 0: 20,30 5x5 20,30 10x10"]);
    s.send(SUBCOMPOSITOR, 1, &[FREE + 3, PART, SURFACE]);
    // The surface itself is no part of what is in it.
    assert_eq!(
        s.refused(SUBCOMPOSITOR, 1, &[FREE + 4, SURFACE, second]),
        (SUBCOMPOSITOR, 0)
    );

    let mut s = Session::with_part();
    assert_eq!(
        s.refused(SUBCOMPOSITOR, 1, &[FREE, PART, SURFACE]),
        (SUBCOMPOSITOR, 0)
    );
    let mut s = Session::with_part();
    assert_eq!(s.refused(SUBSURFACE, 2, &[PART]), (SUBSURFACE, 0));
    let mut s = Session::with_part();
    s.send(COMPOSITOR, 0, &[FREE]);
    s.send(COMPOSITOR, 0, &[FREE + 1]);
    s.send(SUBCOMPOSITOR, 1, &[FREE + 2, FREE, FREE + 1]);
    assert_eq!(
        s.refused(SUBCOMPOSITOR, 1, &[FREE + 3, FREE + 1, FREE]),
        (SUBCOMPOSITOR, 1)
    );
    // One in the other, and so on.
    let mut s = Session::with_part();
    let mut above = PART;
    let refused = (0..20).find(|n| {
        let new = FREE + 2 * n;
        s.send(COMPOSITOR, 0, &[new]);
        let words = [new + 1, new, core::mem::replace(&mut above, new)];
        s.try_send(SUBCOMPOSITOR, 1, |e| words.iter().for_each(|w| e.uint(*w)))
            .is_err()
    });
    assert_eq!(refused, Some(6));
}

#[test]
fn the_mouse_over_a_part() {
    let mut s = Session::with_part();
    s.events();
    let at = |s: &mut Session, x: i32, y: i32, what| {
        s.client.pointer(SURFACE, [x * 256, y * 256], what, 1);
        let mut events = s.events();
        events.retain(|(object, event, _)| *object == POINTER && *event != 5);
        // Without the serials.
        let words = events.into_iter().map(|(_, event, words)| match event {
            0 | 1 => (event, words[1..].to_vec()),
            _ => (event, words),
        });
        words.collect::<Vec<_>>()
    };
    let motion = PointerEvent::Motion;
    assert_eq!(
        at(&mut s, 19, 30, motion),
        [(0, vec![SURFACE, 19 * 256, 30 * 256])]
    );
    let enters = [(1, vec![SURFACE]), (0, vec![PART, 0, 0])];
    assert_eq!(at(&mut s, 20, 30, motion), enters);
    assert_eq!(at(&mut s, 29, 39, motion), [(2, vec![1, 9 * 256, 9 * 256])]);
    // With a button down it stays there.
    at(&mut s, 29, 39, PointerEvent::Button(Button::Left, true));
    assert_eq!(
        at(&mut s, 31, 39, motion),
        [(2, vec![1, 11 * 256, 9 * 256])]
    );
    let up = at(&mut s, 31, 39, PointerEvent::Button(Button::Left, false));
    assert_eq!(up.len(), 1);
    assert_eq!(
        at(&mut s, 31, 39, motion)[1].1,
        [SURFACE, 31 * 256, 39 * 256]
    );
    // It takes the mouse only in its left half, without the corner.
    s.send(REGION, 1, &[0, 0, 5, 10]);
    s.send(REGION, 2, &[0, 0, 1, 1]);
    s.send(PART, 5, &[REGION]);
    s.send(REGION, 0, &[]);
    s.send(PART, 6, &[]);
    s.send(SURFACE, 6, &[]);
    assert_eq!(
        at(&mut s, 25, 30, motion),
        [(2, vec![1, 25 * 256, 30 * 256])]
    );
    assert_eq!(
        at(&mut s, 20, 30, motion),
        [(2, vec![1, 20 * 256, 30 * 256])]
    );
    assert_eq!(at(&mut s, 21, 30, motion)[1].1, [PART, 256, 0]);
    // It goes, and then the mouse is over the window.
    s.show(PART, 0);
    s.send(SURFACE, 6, &[]);
    let left = s.events();
    assert!(
        left.iter()
            .any(|(object, event, words)| (*object, *event, words.get(1))
                == (POINTER, 1, Some(&PART)))
    );
    assert_eq!(
        at(&mut s, 21, 30, motion),
        [(0, vec![SURFACE, 21 * 256, 30 * 256])]
    );
}

#[test]
fn the_clipboard() {
    const MANAGER: u32 = FREE;
    const DEVICE: u32 = FREE + 1;
    const SOURCE: u32 = FREE + 2;
    let start = || {
        let mut s = Session::with_window();
        let bind = |e: &mut Event<'_>| {
            e.uint(8);
            e.string("wl_data_device_manager");
            e.uint(3);
            e.uint(MANAGER);
        };
        s.try_send(REGISTRY, 0, bind).unwrap();
        s.send(MANAGER, 1, &[DEVICE, SEAT]);
        s.send(MANAGER, 0, &[SOURCE]);
        s.text(SOURCE, 0, "text/plain");
        s
    };
    let of_clipboard = |s: &mut Session| {
        let mut events = s.events();
        events.retain(|(object, ..)| *object >= FREE);
        let events = events
            .into_iter()
            .map(|(object, event, words)| (object, event, words.first().copied()));
        events.collect::<Vec<_>>()
    };
    let mut s = start();
    let types = |names: &[&str]| -> Option<Types> {
        Some(names.iter().map(|n| String::from(*n)).collect())
    };
    // Without the focus it hears nothing, and can put nothing there.
    s.client.set_clipboard(types(&["a", "b"]));
    s.send(DEVICE, 1, &[SOURCE, 0]);
    assert_eq!(of_clipboard(&mut s), [(SOURCE, 2, None)]);
    assert_eq!(s.lines(), [""; 0]);
    let offer = 0xff00_0000;
    s.client.focus(&mut s.log, SURFACE, true);
    let offered = [
        (DEVICE, 0, Some(offer)),
        (offer, 0, Some(2)),
        (offer, 0, Some(2)),
        (DEVICE, 5, Some(offer)),
    ];
    assert_eq!(of_clipboard(&mut s), offered);
    let receive = |s: &mut Session, form: &str, file| {
        let mut data = Vec::new();
        event(&mut data, offer, 1, |e| e.string(form));
        s.client.receive(&mut s.log, &data, [file]).unwrap();
        s.lines()
    };
    assert_eq!(receive(&mut s, "b", 77), ["paste b 77"]);
    assert_eq!(receive(&mut s, "c", 78), [""; 0]);
    // An old offer stands for nothing, and its number comes back when the program has given it up.
    s.client.set_clipboard(types(&["b"]));
    assert_eq!(of_clipboard(&mut s)[0], (DEVICE, 0, Some(offer + 1)));
    assert_eq!(receive(&mut s, "b", 79), [""; 0]);
    s.send(offer, 2, &[]);
    s.client.set_clipboard(types(&["b"]));
    assert_eq!(of_clipboard(&mut s)[0], (DEVICE, 0, Some(offer)));
    s.client.set_clipboard(None);
    assert_eq!(of_clipboard(&mut s), [(DEVICE, 5, Some(0))]);

    // Its own.
    s.client.write_clipboard("text/plain", 5);
    assert!(s.client.output_files().is_empty());
    s.send(DEVICE, 1, &[SOURCE, 0]);
    assert_eq!(s.lines(), ["copy Some([\"text/plain\"])"]);
    s.client.write_clipboard("text/plain", 5);
    assert_eq!(s.client.output_files(), [5]);
    assert_eq!(of_clipboard(&mut s), [(SOURCE, 1, Some(11))]);
    s.client.lose_clipboard();
    assert_eq!(of_clipboard(&mut s), [(SOURCE, 2, None)]);
    s.send(DEVICE, 1, &[SOURCE, 0]);
    s.send(SOURCE, 1, &[]);
    assert_eq!(s.lines()[1..], ["copy None"]);
    // It is gone with the program.
    let mut s = start();
    s.client.focus(&mut s.log, SURFACE, true);
    s.send(DEVICE, 1, &[SOURCE, 0]);
    s.lines();
    s.client.end(&mut s.log);
    assert_eq!(s.lines(), ["close", "copy None"]);
    // Dragging ends at once.
    let mut s = start();
    s.events();
    s.send(DEVICE, 0, &[SOURCE, SURFACE, 0, 0]);
    assert_eq!(of_clipboard(&mut s), [(SOURCE, 2, None)]);
    assert_eq!(s.refused(DEVICE, 1, &[SURFACE, 0]), (1, 0));
}

const PLACE: u32 = 30;
const MENU: u32 = 31;
const MENU_XDG: u32 = 32;
const POPUP: u32 = 33;

impl Session {
    /// A menu of 40 by 30 below the button of 20 by 10 at `x`, `y`. `changes` is what may be done to it.
    fn menu(&mut self, x: i32, y: i32, changes: u32) {
        self.send(SHELL, 1, &[PLACE]);
        self.send(PLACE, 1, &[40, 30]);
        self.send(PLACE, 2, &[x as u32, y as u32, 20, 10]);
        self.send(PLACE, 3, &[6]);
        self.send(PLACE, 4, &[8]);
        self.send(PLACE, 5, &[changes]);
        self.send(COMPOSITOR, 0, &[MENU]);
        self.send(SHELL, 2, &[MENU_XDG, MENU]);
        self.send(MENU_XDG, 2, &[POPUP, XDG, PLACE]);
        self.send(PLACE, 0, &[]);
        self.events();
    }

    /// What the program hears of its place, and it shows this picture there.
    fn open_menu(&mut self, buffer: u32) -> [i32; 4] {
        self.send(MENU, 6, &[]);
        let events = self.events();
        let [(POPUP, 0, area), (MENU_XDG, 0, serial)] = &events[..] else {
            panic!("{events:?}");
        };
        self.send(MENU_XDG, 4, serial);
        self.show(MENU, buffer);
        area.iter()
            .map(|n| *n as i32)
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    }
}

#[test]
fn a_menu() {
    let mut s = Session::with_part();
    s.menu(10, 20, 0);
    assert_eq!(s.open_menu(SMALL), [10, 30, 40, 30]);
    // Over the window and its part, and only there something is new.
    let shown = [
        "0: 100x100 at 0,0",
        "1: 10x10 at 20,30",
        "2: 10x10 at 10,30",
        "100x100: 10,30 10x10",
    ];
    assert_eq!(s.lines(), shown);
    // The mouse is over the menu, and then beside it.
    let at = [15 * 256, 35 * 256];
    s.client.pointer(SURFACE, at, PointerEvent::Motion, 1);
    assert_eq!(s.events()[0].2[1..], [MENU, 5 * 256, 5 * 256]);
    s.client.pointer(SURFACE, [0, 0], PointerEvent::Motion, 1);
    assert_eq!(s.events()[2].2[1..], [SURFACE, 0, 0]);
    // The corner without the shadow is where it was.
    s.send(MENU_XDG, 3, &[2, 3, 6, 6]);
    s.send(MENU, 6, &[]);
    assert_eq!(s.changed(), "100x100: 10,30 10x10 8,27 10x10");
    // It wants another place.
    s.send(SHELL, 1, &[PLACE]);
    s.send(PLACE, 1, &[5, 6]);
    s.send(PLACE, 2, &[50, 50, 0, 0]);
    s.send(POPUP, 2, &[PLACE, 77]);
    let events = s.events();
    assert_eq!(events[0], (POPUP, 2, vec![77]));
    assert_eq!(events[1], (POPUP, 0, vec![48, 47, 5, 6]));
    s.send(MENU_XDG, 4, &events[2].2);
    assert_eq!(s.lines(), [""; 0]);
    s.send(MENU, 6, &[]);
    assert_eq!(s.changed(), "100x100: 8,27 10x10 46,44 10x10");
    // Without a picture it is gone, and it can come again.
    s.show(MENU, 0);
    assert_eq!(s.changed(), "100x100: 46,44 10x10");
    assert_eq!(s.open_menu(SMALL), [48, 47, 5, 6]);
    assert_eq!(s.changed(), "100x100: 46,44 10x10");
    s.events();
    s.send(POPUP, 0, &[]);
    assert_eq!(s.changed(), "100x100: 46,44 10x10");
    s.send(MENU_XDG, 0, &[]);
    s.send(MENU, 0, &[]);
    s.show(SURFACE, 0);
    assert_eq!(s.lines(), ["close"]);
}

#[test]
fn a_menu_that_does_not_fit() {
    for (x, y, changes, place) in [
        // It slides, on one axis and on both.
        (70, 0, 1, [60, 10, 40, 30]),
        (70, 80, 3, [60, 70, 40, 30]),
        (-10, 80, 3, [0, 70, 40, 30]),
        // Above the button instead, and if there is no room there either, where it was.
        (0, 80, 8, [0, 50, 40, 30]),
        // The other side is only better if it fits there.
        (30, 0, 4, [30, 10, 40, 30]),
        // Smaller.
        (70, 80, 48, [70, 90, 30, 10]),
        (0, 100, 32, [0, 110, 40, 30]),
        // First the other side, then sliding, and only then smaller.
        (90, 80, 63, [60, 50, 40, 30]),
    ] {
        let mut s = Session::with_window();
        s.show(SURFACE, BUFFER);
        s.menu(x, y, changes);
        assert_eq!(s.open_menu(BUFFER), place, "{x} {y} {changes}");
    }
    // It is larger than the window.
    let mut s = Session::with_window();
    s.send(POOL, 0, &[SMALL, 0, 25, 25, 400, 0]);
    s.show(SURFACE, SMALL);
    s.menu(5, 5, 63);
    assert_eq!(s.open_menu(BUFFER), [0, 0, 25, 25]);
    assert_eq!(s.changed(), "25x25: 0,0 25x25");
}

#[test]
fn menus_of_menus_and_the_keys() {
    let mut s = Session::with_window();
    s.show(SURFACE, BUFFER);
    s.send(POOL, 0, &[SMALL, 0, 10, 10, 400, 0]);
    s.send(SEAT, 1, &[KEYBOARD]);
    s.client.focus(&mut s.log, SURFACE, true);
    s.menu(10, 20, 0);
    s.send(POPUP, 1, &[SEAT, 1]);
    s.open_menu(SMALL);
    // The window has the keys no more, and the menu has.
    let events = s.events();
    let of_keys = |events: &[(u32, u32, Vec<u32>)]| {
        let keys = events.iter().filter(|e| e.0 == KEYBOARD && e.1 < 3);
        keys.map(|e| (e.1, e.2[1])).collect::<Vec<_>>()
    };
    assert_eq!(of_keys(&events), [(2, SURFACE), (1, MENU)]);
    s.client.key(SURFACE, 0x1e, true, 1);
    assert_eq!(s.events()[0].1, 3);

    // A menu of the menu, for the button at 5,5 in it.
    let [place, menu, xdg, popup] = [40, 41, 42, 43];
    s.send(SHELL, 1, &[place]);
    s.send(place, 1, &[8, 8]);
    s.send(place, 2, &[5, 5, 0, 0]);
    s.send(place, 4, &[8]);
    s.send(COMPOSITOR, 0, &[menu]);
    s.send(SHELL, 2, &[xdg, menu]);
    s.send(xdg, 2, &[popup, MENU_XDG, place]);
    s.send(popup, 1, &[SEAT, 1]);
    s.send(menu, 6, &[]);
    let events = s.events();
    assert_eq!(events[0], (popup, 0, vec![5, 5, 8, 8]));
    s.send(xdg, 4, &events[1].2);
    s.lines();
    s.show(menu, SMALL);
    assert_eq!(
        s.lines()[2..],
        ["2: 10x10 at 15,35", "100x100: 15,35 10x10"]
    );
    assert_eq!(of_keys(&s.events()), [(2, MENU), (1, menu)]);

    // The user goes to another window: both close, the last one first.
    s.client.focus(&mut s.log, SURFACE, false);
    let events = s.events();
    assert_eq!(of_keys(&events), [(2, menu)]);
    let closed: Vec<_> = events
        .iter()
        .filter(|e| e.1 == 1 && e.2.is_empty())
        .collect();
    assert_eq!(closed, [&(popup, 1, vec![]), &(POPUP, 1, vec![])]);
    assert_eq!(s.changed(), "100x100 at 0: 10,30 10x10");
    // What the program does with them before it hears that has no effect.
    s.show(menu, SMALL);
    s.send(xdg, 4, &[12345]);
    s.send(popup, 2, &[place, 5]);
    assert_eq!(s.lines(), [""; 0]);
    assert_eq!(s.events(), [(SMALL, 0, vec![])]);
    for (object, opcode) in [(popup, 0), (xdg, 0), (menu, 0), (POPUP, 0)] {
        s.send(object, opcode, &[]);
    }
    // One that is open when its window goes.
    s.send(SHELL, 1, &[PLACE]);
    s.send(PLACE, 1, &[8, 8]);
    s.send(PLACE, 2, &[5, 5, 0, 0]);
    s.send(MENU_XDG, 2, &[POPUP, XDG, PLACE]);
    s.events();
    s.open_menu(SMALL);
    s.send(TOPLEVEL, 0, &[]);
    assert_eq!(s.lines().last().unwrap(), "close");
    assert!(s.events().contains(&(POPUP, 1, vec![])));
}

#[test]
fn a_menu_over_a_picture_that_was_given_back() {
    // The program has nothing of `wl_subcompositor`, so it gets its pictures back at once.
    let mut s = Session::with_window();
    s.show(SURFACE, BUFFER);
    assert!(s.events().contains(&(BUFFER, 0, vec![])));
    s.send(POOL, 0, &[SMALL, 0, 10, 10, 400, 0]);
    s.lines();
    s.menu(0, 0, 0);
    s.open_menu(SMALL);
    let shown = [
        "0: 100x100 at 0,0",
        "1: 10x10 at 0,10",
        "100x100: 0,10 10x10",
    ];
    assert_eq!(s.lines(), shown);
    s.show(SURFACE, SMALL);
    s.show(SURFACE, BUFFER);
    // Not a second time.
    assert_eq!(s.events(), []);
}

#[test]
fn mistakes_with_menus() {
    for (object, opcode, words, error) in [
        (PLACE, 1, &[0, 5][..], (PLACE, 0)),
        (PLACE, 2, &[0, 0, 1, u32::MAX], (PLACE, 0)),
        (PLACE, 3, &[9], (PLACE, 0)),
        (PLACE, 4, &[9], (PLACE, 0)),
        // Nobody has said how large.
        (MENU_XDG, 2, &[FREE, XDG, PLACE], (MENU_XDG, 5)),
        (MENU_XDG, 2, &[FREE, MENU_XDG, PLACE], (MENU_XDG, 1)),
        (MENU_XDG, 2, &[FREE, 0, PLACE], (1, 0)),
        (MENU_XDG, 2, &[FREE, XDG, XDG], (1, 0)),
        (XDG, 2, &[FREE, XDG, PLACE], (XDG, 2)),
    ] {
        let mut s = Session::with_window();
        s.send(SHELL, 1, &[PLACE]);
        s.send(COMPOSITOR, 0, &[MENU]);
        s.send(SHELL, 2, &[MENU_XDG, MENU]);
        assert_eq!(
            s.refused(object, opcode, words),
            error,
            "{object} {opcode} {words:?}"
        );
    }
    let mut s = Session::with_part();
    s.menu(0, 0, 0);
    s.send(MENU, 1, &[SMALL, 0, 0]);
    assert_eq!(s.refused(MENU, 6, &[]), (MENU_XDG, 3));
    let mut s = Session::with_part();
    s.menu(0, 0, 0);
    s.open_menu(SMALL);
    assert_eq!(s.refused(POPUP, 1, &[SEAT, 1]), (POPUP, 0));
    let mut s = Session::with_part();
    s.menu(0, 0, 0);
    assert_eq!(s.refused(MENU_XDG, 0, &[]), (MENU_XDG, 6));
}

#[test]
fn what_breaks_the_protocol() {
    let bad = u32::MAX;
    // Without a window, on the objects of `bound`.
    for (object, opcode, words, error) in [
        (99, 0, &[][..], (1, 0)),
        (1, 7, &[], (1, 1)),
        // Numbers that are used, or not the program's.
        (1, 0, &[SHM], (1, 0)),
        (1, 0, &[0], (1, 0)),
        (1, 0, &[0xff00_0000], (1, 0)),
        // Too little, and too much.
        (COMPOSITOR, 0, &[], (1, 1)),
        (COMPOSITOR, 0, &[FREE, 1], (1, 1)),
        // No file came.
        (SHM, 0, &[FREE, 1], (SHM, 2)),
        (POOL, 2, &[39_999], (POOL, 1)),
        (POOL, 2, &[1 << 20], (1, 2)),
        // Pictures.
        (POOL, 0, &[FREE, 0, 100, 100, 400, 7], (POOL, 0)),
        (POOL, 0, &[FREE, 4, 100, 100, 400, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 100, 101, 400, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 100, 1, 399, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 0, 1, 400, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 1, bad, 400, 1], (POOL, 1)),
        (POOL, 0, &[FREE, bad, 1, 1, 400, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 1 << 30, 1, 0, 1], (POOL, 1)),
        (POOL, 0, &[FREE, 0, 1, 1, bad, 1], (POOL, 1)),
        (SURFACE, 1, &[SHM, 0, 0], (1, 0)),
        (SURFACE, 8, &[0], (SURFACE, 0)),
        (SURFACE, 7, &[1], (1, 3)),
        (SHELL, 2, &[FREE, SHM], (1, 0)),
        (DECORATIONS, 1, &[FREE, SURFACE], (1, 0)),
        (SEAT, 2, &[FREE], (SEAT, 0)),
        (SEAT, 1, &[SHM], (1, 0)),
        (POINTER, 0, &[0, SHM, 0, 0], (1, 0)),
    ] {
        let mut s = Session::bound();
        assert_eq!(
            s.refused(object, opcode, words),
            error,
            "{object} {opcode} {words:?}"
        );
    }
    // With one.
    for (object, opcode, words, error) in [
        (SHELL, 0, &[][..], (SHELL, 1)),
        (SHELL, 2, &[FREE, SURFACE], (SHELL, 0)),
        (SURFACE, 0, &[], (SURFACE, 4)),
        (XDG, 0, &[], (XDG, 6)),
        (XDG, 1, &[FREE], (XDG, 2)),
        (XDG, 3, &[0, 0, 0, 5], (XDG, 5)),
        (XDG, 4, &[99], (XDG, 4)),
        (TOPLEVEL, 7, &[bad, 1], (TOPLEVEL, 2)),
        (TOPLEVEL, 14, &[], (TOPLEVEL, 1)),
        (POINTER, 0, &[0, SURFACE, 0, 0], (POINTER, 0)),
    ] {
        let mut s = Session::with_window();
        assert_eq!(
            s.refused(object, opcode, words),
            error,
            "{object} {opcode} {words:?}"
        );
        assert_eq!(s.lines(), ["close"]);
    }
    // A picture before the size.
    let mut s = Session::bound();
    s.send(SHELL, 2, &[XDG, SURFACE]);
    s.send(XDG, 1, &[TOPLEVEL]);
    s.send(SURFACE, 1, &[BUFFER, 0, 0]);
    assert_eq!(s.refused(SURFACE, 6, &[]), (XDG, 3));
}

#[test]
fn too_much() {
    let mut s = Session::bound();
    let made = (FREE..).find(|object| s.try_send(COMPOSITOR, 1, |e| e.uint(*object)).is_err());
    assert!(made.unwrap() < 5000);
    let mut s = Session::bound();
    // It never reads.
    let asked = (0..1 << 20).find(|_| s.try_send(1, 0, |e| e.uint(FREE)).is_err());
    assert!(asked.is_some());
    let mut s = Session::bound();
    assert!(s.client.receive(&mut s.log, &[], 0..65).is_err());
}

proptest! {
    /// Each pixel of a picture in another size comes from one that the program meant, and what changed in the
    /// picture is told where it is shown.
    #[test]
    fn any_viewport(
        crop in prop::option::of([0..25_600u32, 0..25_600, 1..25_600, 1..25_600]),
        size in prop::option::of([1..300u32, 1..300]),
        scale in 1..4u32,
        screen in prop::option::of(60..600u32),
        at in [0..100u32, 0..100],
    ) {
        let pool = Rc::new(RefCell::new(Pool { memory: 40_000u32, len: 40_000 }));
        let buffer = Buffer { pool, offset: 0, stride: 400, width: 100, height: 100, opaque: true };
        let Ok(fit) = Fit::new(&buffer, scale, crop, size, screen) else {
            return Ok(());
        };
        let memory = 40_000;
        let picture = fit.picture(&buffer, &memory, fit.whole()).unwrap();
        let start = [picture.offset % 400 / 4, picture.offset / 400];
        let layer = Layer { picture, x: 0, y: 0 };
        let [x, y] = at.map(|n| n as i32);
        let [left, top, width, height] = fit.shows([x, y, 1, 1]);
        for step in 0..fit.width.max(fit.height) {
            let place = [step.min(fit.width - 1), step.min(fit.height - 1)];
            let source = layer.source(place[0], place[1], fit.scale);
            let source = [source.0 + start[0], source.1 + start[1]];
            prop_assert!(source[0] < 100 && source[1] < 100);
            if let Some([x, y, width, height]) = crop {
                let [x, y, width, height] = [x, y, width, height].map(|n| n * scale);
                prop_assert!(source[0] >= x / 256 && source[0] * 256 < x + width);
                prop_assert!(source[1] >= y / 256 && source[1] * 256 < y + height);
            }
            for (axis, (from, len)) in [(left, width), (top, height)].into_iter().enumerate() {
                let is_told = (from..from + len).contains(&(place[axis] as i32));
                prop_assert!(source[axis] != at[axis] || is_told);
            }
        }
    }

    /// Whatever a program sends, in whatever pieces, nothing panics, the host gets only what it was promised,
    /// and in the end no window is left.
    #[test]
    fn any_requests(
        requests in prop::collection::vec((1..44u32, 0..14u16, prop::collection::vec(prop_oneof![4 => 0..40u32, 1 => 0..500u32, 1 => any::<u32>()], 0..7)), 0..60),
        cut in 1..40usize,
        kind in 0..3,
    ) {
        let start = match kind {
            0 => Session::with_window,
            1 => Session::with_part,
            _ => || {
                let mut s = Session::with_part();
                s.menu(5, 5, 63);
                s.send(POPUP, 1, &[SEAT, 1]);
                s.open_menu(SMALL);
                s
            },
        };
        let mut s = start();
        s.client.set_clipboard(Some([String::from("x")].into()));
        let bind = |e: &mut Event<'_>| {
            e.uint(8);
            e.string("wl_data_device_manager");
            e.uint(3);
            e.uint(FREE);
        };
        s.try_send(REGISTRY, 0, bind).unwrap();
        s.send(FREE, 0, &[FREE + 1]);
        s.send(FREE, 1, &[FREE + 2, SEAT]);
        s.bind(10, "zwp_relative_pointer_manager_v1", 36);
        s.bind(11, "zwp_pointer_constraints_v1", 37);
        s.send(36, 1, &[38, POINTER]);
        s.bind(12, "wp_viewporter", 39);
        s.send(39, 1, &[35, SURFACE]);
        s.bind_version(13, "zwp_linux_dmabuf_v1", 4, 40);
        s.send(40, 1, &[41]);
        s.client.receive(&mut s.log, &[], [40_000]).unwrap();
        s.send(41, 1, &[0, 0, 400, 0, 0]);
        s.bind(14, "wp_fractional_scale_manager_v1", 42);
        s.send(42, 1, &[43, SURFACE]);
        s.client.set_scale(60 + cut as u32 * 9);
        for (object, opcode, words) in requests {
            let mut data = Vec::new();
            event(&mut data, object, opcode, |e| words.iter().for_each(|w| e.uint(*w)));
            // One mistake ends the connection, so what follows is tried with a new one.
            if data.chunks(cut).any(|data| s.client.receive(&mut s.log, data, [1000]).is_err()) {
                prop_assert!(s.log.open.is_empty());
                s = start();
            }
            for window in s.log.open.clone() {
                s.client.configure(window, 5, 5, States::default());
                s.client.drawn(window, 1);
                for what in [PointerEvent::Motion, PointerEvent::Wheel(i32::MIN), PointerEvent::Leave] {
                    s.client.pointer(window, [i32::MAX, i32::MIN], what, 1);
                }
                s.client.pointer(window, [cut as i32, 1], PointerEvent::Button(Button::Left, true), 1);
                s.client.focus(&mut s.log, window, cut % 3 > 0);
                s.client.write_clipboard("x", 1);
                if cut % 5 == 0 {
                    s.client.lose_clipboard();
                }
                s.client.key(window, cut as u16, true, 1);
            }
            s.events();
        }
        s.client.end(&mut s.log);
        prop_assert!(s.log.open.is_empty());
    }
}

const FRACTIONS: u32 = 50;
const FRACTION: u32 = 51;
/// 125 %.
const QUARTER: u32 = PIXEL + PIXEL / 4;

/// As [`with_viewport`], on a screen with one and a quarter pixels for each unit.
fn on_a_quarter() -> Session {
    let mut s = with_viewport();
    s.client.set_scale(QUARTER);
    s.bind(14, "wp_fractional_scale_manager_v1", FRACTIONS);
    s.events();
    s.send(FRACTIONS, 1, &[FRACTION, SURFACE]);
    assert_eq!(s.events(), [(FRACTION, 0, vec![QUARTER])]);
    s
}

#[test]
fn pictures_for_a_screen_without_a_whole_scale_are_shown_as_they_are() {
    let mut s = on_a_quarter();
    s.send(VIEWPORT, 2, &[80, 80]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    // What changed, in units and in pixels.
    s.send(SURFACE, 2, &[1, 2, 3, 4]);
    s.send(SURFACE, 9, &[7, 8, 9, 10]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["100x100 at 0: 1,2 4x6 7,8 9x10"]);
    // A part of it: 41 units are 51.25 pixels, which the program rounds in one way or the other.
    for side in [51, 52] {
        s.send(VIEWPORT, 1, &fixed([0, 0, side, side]));
        s.send(VIEWPORT, 2, &[41, 41]);
        s.show(SURFACE, BUFFER);
        assert_eq!(
            s.lines(),
            [format!("{side}x{side} at 0: 0,0 {side}x{side}")]
        );
    }
    // The mouse counts in units.
    s.events();
    s.client
        .pointer(SURFACE, [2560, 256], PointerEvent::Motion, 1);
    let entered = s.events().into_iter().find(|event| event.0 == POINTER);
    assert_eq!(entered.unwrap().2[2..], fixed([10, 1]));
    // Without its own shadow: 8 units are 10 pixels.
    s.send(VIEWPORT, 1, &[-256i32 as u32; 4]);
    s.send(VIEWPORT, 2, &[80, 80]);
    s.send(XDG, 3, &[8, 8, 64, 64]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines(), ["80x80 at 4040: 0,0 80x80"]);
    // The screen changes, and the program hears it.
    s.events();
    s.client.set_scale(2 * PIXEL);
    assert_eq!(s.events(), [(FRACTION, 0, vec![2 * PIXEL])]);
    // And no more when it does not want to.
    s.send(FRACTION, 0, &[]);
    s.events();
    s.client.set_scale(QUARTER);
    assert_eq!(s.events(), []);
}

#[test]
fn a_part_for_the_screen_in_a_window_for_a_whole_scale() {
    // As Firefox does: the window itself is GTK's, which draws two pixels for each unit, and all that is to be seen is
    // in a part with the screen's pixels.
    let mut s = Session::with_part();
    s.client.set_scale(QUARTER);
    s.bind(12, "wp_viewporter", VIEWPORTER);
    s.send(VIEWPORTER, 1, &[VIEWPORT, PART]);
    s.bind(14, "wp_fractional_scale_manager_v1", FRACTIONS);
    s.send(VIEWPORT, 2, &[8, 8]);
    s.send(SUBSURFACE, 1, &[4, 8]);
    s.send(PART, 6, &[]);
    s.send(SURFACE, 8, &[2]);
    s.show(SURFACE, BUFFER);
    // Without a word about the scale for the part: as Firefox does with its menus. 50 units are 62.5 pixels.
    let shown = ["0: 100x100 at 0,0", "1: 10x10 at 5,10", "63x63: 0,0 63x63"];
    assert_eq!(s.lines(), shown);
    // Only what changed in the part.
    s.send(SUBSURFACE, 5, &[]);
    s.send(PART, 9, &[1, 2, 3, 4]);
    s.show(PART, SMALL);
    assert_eq!(s.lines()[2], "63x63: 6,12 3x4");
    // And in the window.
    s.send(SURFACE, 9, &[10, 20, 2, 2]);
    s.show(SURFACE, BUFFER);
    assert_eq!(s.lines()[2], "63x63: 6,12 2x2");
}

#[test]
fn scales_that_make_no_sense() {
    for (object, opcode, words, error) in [
        (FRACTIONS, 1, &[FREE, SURFACE][..], (FRACTIONS, 0)),
        (FRACTIONS, 1, &[FREE, BUFFER], (1, 0)),
        (FRACTIONS, 2, &[], (FRACTIONS, 1)),
        (FRACTION, 1, &[], (FRACTION, 1)),
    ] {
        let refused = on_a_quarter().refused(object, opcode, words);
        assert_eq!(refused, error, "{object} {opcode} {words:?}");
    }
}

#[test]
fn another_scale_is_told_and_the_last_picture_drawn_again() {
    const OLD: u32 = 60;
    const NEW: u32 = 61;
    let mut s = Session::with_part();
    for (version, object) in [(1, OLD), (3, NEW)] {
        let bind = |e: &mut Event<'_>| {
            e.uint(3);
            e.string("wl_output");
            e.uint(version);
            e.uint(object);
        };
        s.try_send(REGISTRY, 0, bind).unwrap();
    }
    s.events();
    s.client.set_scale(PIXEL);
    assert_eq!(s.events(), []);
    // What does not know of parts of a pixel draws for the next whole number.
    s.client.set_scale(PIXEL + PIXEL / 4);
    // The first version has no event for it.
    assert_eq!(s.events(), [(NEW, 3, vec![2]), (NEW, 2, vec![])]);

    s.client.show_again(&mut s.log, SURFACE);
    let all = [
        "0: 100x100 at 0,0",
        "1: 10x10 at 20,30",
        "100x100: 0,0 100x100",
    ];
    assert_eq!(s.lines(), all);
    assert_eq!(s.events(), []);
    // A window that shows nothing, and one that is not there.
    s.show(SURFACE, 0);
    s.lines();
    s.client.show_again(&mut s.log, SURFACE);
    s.client.show_again(&mut s.log, 999);
    assert_eq!(s.lines(), [""; 0]);
}

#[test]
fn the_screen_has_a_name_from_version_4_on() {
    const FIRST: u32 = 60;
    let mut s = Session::with_window();
    let expected: [&[u32]; 4] = [&[0, 1], &[0, 1, 3, 2], &[0, 1, 3, 2], &[0, 1, 4, 5, 3, 2]];
    for (object, (version, expected)) in (FIRST..).zip((1..).zip(expected)) {
        let bind = |e: &mut Event<'_>| {
            e.uint(3);
            e.string("wl_output");
            e.uint(version);
            e.uint(object);
        };
        s.try_send(REGISTRY, 0, bind).unwrap();
        let events = s.events();
        assert!(events.iter().all(|(told, ..)| *told == object));
        let events: Vec<_> = events.iter().map(|(_, event, _)| *event).collect();
        assert_eq!(events, expected, "version {version}");
    }
}

const DRAWN: u32 = 25;
const PARTS: u32 = 26;
const ARGB: u32 = 0x3432_5241;
const XRGB: u32 = 0x3432_5258;

/// A window, and memory of the graphics card with 40 000 bytes.
fn with_memory() -> Session {
    let mut s = Session::with_window();
    s.bind_version(13, "zwp_linux_dmabuf_v1", 4, DRAWN);
    s.send(DRAWN, 1, &[PARTS]);
    s.client.receive(&mut s.log, &[], [40_000]).unwrap();
    s.send(PARTS, 1, &[0, 0, 400, 0, 0]);
    s.events();
    s
}

#[test]
fn a_picture_from_the_graphics_card() {
    let mut s = with_memory();
    s.send(PARTS, 3, &[FREE, 100, 100, XRGB, 0]);
    s.send(PARTS, 0, &[]);
    assert_eq!(s.events(), [(1, 1, vec![PARTS])]);
    s.show(SURFACE, FREE);
    assert_eq!(s.lines(), ["100x100 at 0: 0,0 100x100"]);
    assert_eq!(s.events(), [(FREE, 0, vec![])]);

    // The older way, where the server says the picture's number, or that there is none.
    let ask = |s: &mut Session, offset, words: &[u32]| {
        s.send(DRAWN, 1, &[PARTS]);
        s.client.receive(&mut s.log, &[], [40_000]).unwrap();
        s.send(PARTS, 1, &[0, offset, 400, 0x00ff_ffff, u32::MAX]);
        s.send(PARTS, 2, words);
        let events = s.events();
        s.send(PARTS, 0, &[]);
        s.events();
        events
    };
    let made = ask(&mut s, 400, &[100, 99, ARGB, 0]);
    let [(PARTS, 0, number)] = &made[..] else {
        panic!("{made:?}");
    };
    s.show(SURFACE, number[0]);
    assert_eq!(s.lines(), ["100x99 at 400: 0,0 100x99"]);
    assert_eq!(s.events(), [(number[0], 0, vec![])]);
    s.send(number[0], 0, &[]);
    assert_eq!(s.events(), []);
    // Upside down, and longer than its file.
    for (offset, words) in [(0, [100, 100, XRGB, 1]), (4, [100, 100, XRGB, 0])] {
        assert_eq!(ask(&mut s, offset, &words), [(PARTS, 1, vec![])]);
    }
}

#[test]
fn what_programs_hear_of_the_graphics_card() {
    let mut s = Session::with_window();
    s.events();
    s.bind_version(13, "zwp_linux_dmabuf_v1", 4, DRAWN);
    assert_eq!(s.events(), []);
    for (opcode, words) in [(2, &[FREE][..]), (3, &[FREE + 1, SURFACE])] {
        s.send(DRAWN, opcode, words);
        assert_eq!(s.client.output_files(), [32]);
        let device = vec![8, 0xe280, 0];
        let told = [
            (1, vec![32]),
            (2, device.clone()),
            (4, device),
            (6, vec![0]),
            (5, vec![4, 0x1_0000]),
            (3, vec![]),
            (0, vec![]),
        ];
        assert_eq!(s.events(), told.map(|(n, w)| (words[0], n, w)));
        s.send(words[0], 0, &[]);
        s.events();
    }
    // Before version 4.
    for (version, events) in [
        (1, [(0, vec![ARGB]), (0, vec![XRGB])]),
        (3, [(1, vec![ARGB, 0, 0]), (1, vec![XRGB, 0, 0])]),
    ] {
        let object = DRAWN + version;
        s.bind_version(13, "zwp_linux_dmabuf_v1", version, object);
        assert_eq!(s.events(), events.map(|(n, w)| (object, n, w)));
    }
    assert_eq!(s.refused(DRAWN + 3, 2, &[FREE]), (DRAWN + 3, 1));
}

#[test]
fn without_a_graphics_card() {
    let screen = Screen {
        card: None,
        ..SCREEN
    };
    let mut s = Session {
        client: Client::new(screen, Layout::Swedish),
        log: Log::default(),
    };
    s.send(1, 1, &[REGISTRY]);
    let names: Vec<u32> = s.events().iter().map(|(_, _, words)| words[0]).collect();
    assert_eq!(names, Vec::from_iter((1..=12).chain([14, 15])));
    let bind = |e: &mut Event<'_>| {
        e.uint(13);
        e.string("zwp_linux_dmabuf_v1");
        e.uint(1);
        e.uint(DRAWN);
    };
    assert!(s.try_send(REGISTRY, 0, bind).is_err());
}

#[test]
fn mistakes_with_pictures_from_the_graphics_card() {
    let bad = u32::MAX;
    for (opcode, words, error) in [
        (1, &[0, 0, 400, 0, 0][..], (PARTS, 2)),
        (1, &[1, 0, 400, 0, 0], (PARTS, 1)),
        (1, &[0, 0, 400, 0, 1], (PARTS, 4)),
        (2, &[100, 100, 0, 0], (PARTS, 4)),
        (2, &[0, 100, XRGB, 0], (PARTS, 5)),
        (2, &[100, bad, XRGB, 0], (PARTS, 5)),
        (2, &[101, 1, XRGB, 0], (PARTS, 6)),
        (2, &[100, 20_000, XRGB, 0], (PARTS, 6)),
        (3, &[FREE, 100, 101, XRGB, 0], (PARTS, 7)),
        (3, &[SURFACE, 100, 100, XRGB, 0], (1, 0)),
        (4, &[], (PARTS, 1)),
    ] {
        let mut s = with_memory();
        s.client.receive(&mut s.log, &[], [40_000]).unwrap();
        assert_eq!(s.refused(PARTS, opcode, words), error, "{opcode} {words:?}");
        assert!(s.log.open.is_empty());
    }
    // Each makes one picture.
    let mut s = with_memory();
    s.send(PARTS, 2, &[100, 100, XRGB, 0]);
    assert_eq!(s.refused(PARTS, 2, &[100, 100, XRGB, 0]), (PARTS, 0));
    // One without memory, and one whose file did not come.
    for (opcode, words, error) in [
        (2, &[1, 1, XRGB, 0][..], (FREE, 3)),
        (1, &[0, 0, 4, 0, 0], (1, 1)),
    ] {
        let mut s = with_memory();
        s.send(DRAWN, 1, &[FREE]);
        assert_eq!(s.refused(FREE, opcode, words), error);
    }
    // They keep files open, so there is an end to them.
    let mut s = with_memory();
    let ended = (100..1000).find(|n| {
        s.client.receive(&mut s.log, &[], [4]).unwrap();
        s.send(DRAWN, 1, &[*n]);
        let sent = s.try_send(*n, 1, |e| [0, 0, 4, 0, 0].iter().for_each(|w| e.uint(*w)));
        sent.is_err()
    });
    assert_eq!(ended, Some(100 + 63));
}
