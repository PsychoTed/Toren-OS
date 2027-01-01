// SPDX-License-Identifier: MIT OR Apache-2.0
//! The boot picture on the screen: the program's other way to run, with `display`, `boot-steps` and `boot-asks`
//! (`kernel/src/boot_picture.rs`).
//!
//! - `boot-steps`: the kernel raises a bit for each step as it begins ([`STEPS`]), [`SHOWN`] when the screen is the
//!   picture's again after the text, and [`END`] when the desktop is next.
//! - `boot-asks`: this program raises [`ANSWERED`] when the kernel need not wait for the disk any more, and [`SHOW_TEXT`] or
//!   [`HIDE_TEXT`] when Esc was pressed.
//!
//! When a step takes longer than [`PATIENCE_NS`] the text comes by itself: then something is wrong, and it says what.

use crate::entry::{Mode, keys};
use crate::scene::{Canvas, FULL, Login as Box, Note, Scale, Shown, View};
use crate::target::{Answer, Console, KEYS, Login, Refusal, format_into};
use crate::texts::{self, STEPS, Texts};
use libtoren::{
    Deadline, Endpoint, Handle, Notification, clock_get, console_bind, console_read,
    startup::Startup,
};
use zeroize::Zeroize;

/// In `boot-steps`, above [`KEYS`]: step 0 is this bit, and so on.
const FIRST_STEP: u32 = 8;
const SHOWN: u64 = 1 << 1;
const END: u64 = 1 << 2;
/// In `boot-asks`.
const ANSWERED: u64 = 1 << 0;
const SHOW_TEXT: u64 = 1 << 1;
const HIDE_TEXT: u64 = 1 << 2;

/// How much of the start is done when each step begins, of [`FULL`].
const DONE: [u32; STEPS] = [30, 100, 250, 600, 700, 850];
const PATIENCE_NS: u64 = 60_000_000_000;
/// Between two pictures of the bar.
const FRAME_NS: u64 = 40_000_000;

/// Places in the window for the program's own mappings (`libtoren::window`).
const PIXELS_AT: u64 = 0x4000_0000;
const SCREEN_AT: u64 = 0x1_0000_0000;

const ESCAPE: u32 = keys::BASE + 11;

/// The screen, and the block of pixels that is drawn first.
struct Screen {
    width: usize,
    height: usize,
    /// The address of the first pixel.
    at: u64,
    pitch: usize,
    bytes: usize,
    /// Red, green and blue: how far up in a pixel.
    shifts: [u8; 3],
    block: (usize, usize),
    scale: Scale,
    /// Something else may be around the block: another program's picture, or the text.
    around: bool,
}

impl Screen {
    fn open(display: Handle) -> Option<Self> {
        let info = libtoren::display_info(display).ok()?;
        let number = |at: usize| {
            u32::from_le_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]]) as usize
        };
        let (width, height, pitch, bytes) =
            (number(0), number(4), number(8), usize::from(info[12] / 8));
        let shifts = [info[13], info[15], info[17]];
        let plain = [info[14], info[16], info[18]] == [8; 3]
            && shifts.iter().all(|&s| usize::from(s) + 8 <= bytes * 8);
        if !plain
            || !matches!(bytes, 3 | 4)
            || pitch < width.checked_mul(bytes)?
            || width < 64
            || height < 64
        {
            return None;
        }
        let scale = Scale::of(width, height);
        let block = scale.block(width, height);
        // The places in the picture are for a block of the full size.
        if block != scale.block(usize::MAX / 9, usize::MAX) {
            return None;
        }
        let size = (block.0 * block.1 * 4).next_multiple_of(4096) as u64;
        // SAFETY: nothing else is at these addresses; the image, the stacks and the startup page lie elsewhere.
        unsafe {
            libtoren::mem_map(libtoren::window(PIXELS_AT), size, 1).ok()?;
            libtoren::mem_map_object(display, libtoren::window(SCREEN_AT), true).ok()?;
        }
        Some(Self {
            width,
            height,
            at: libtoren::window(SCREEN_AT),
            pitch,
            bytes,
            shifts,
            block,
            scale,
            around: true,
        })
    }

    fn canvas(&mut self) -> Canvas<'_> {
        let (width, height) = self.block;
        // SAFETY: `open` mapped this many pixels, zeroed, and `&mut self` keeps the slice alone.
        let pixels = unsafe {
            core::slice::from_raw_parts_mut(libtoren::window(PIXELS_AT) as *mut u32, width * height)
        };
        Canvas {
            pixels,
            width,
            scale: self.scale,
        }
    }

    fn put(&self, x: usize, y: usize, color: u32) {
        let pixel = (0..3).fold(0, |p, i| {
            p | (color >> (16 - 8 * i) & 0xFF) << self.shifts[i as usize]
        });
        let at = self.at + (y * self.pitch + x * self.bytes) as u64;
        // SAFETY: the callers stay inside the screen, which `open` mapped whole; the kernel made sure that pixels of four
        // bytes are aligned.
        unsafe {
            if self.bytes == 4 {
                (at as *mut u32).write_volatile(pixel);
            } else {
                for i in 0..3 {
                    (at as *mut u8)
                        .add(i)
                        .write_volatile((pixel >> (8 * i)) as u8);
                }
            }
        }
    }

    /// The block's rows, and what lies around the block if that is not clean.
    fn show(&mut self, rows: core::ops::Range<usize>) {
        let (w, h) = self.block;
        let (left, top) = ((self.width - w) / 2, (self.height - h) / 2);
        if core::mem::take(&mut self.around) {
            for y in 0..self.height {
                let beside = y >= top && y < top + h;
                for x in (0..self.width).filter(|x| !beside || !(left..left + w).contains(x)) {
                    self.put(x, y, crate::scene::BACKGROUND);
                }
            }
        }
        for y in rows {
            for x in 0..w {
                let color = self.canvas().pixels[y * w + x];
                self.put(left + x, top + y, color);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sees {
    Picture,
    Text,
    /// The kernel has been asked to stop drawing the text.
    Returning,
}

struct Show<'a> {
    screen: Screen,
    sees: Sees,
    texts: &'static Texts,
    keymap: &'a str,
    step: usize,
    bar: u32,
    light: u32,
}

impl Show<'_> {
    fn draw(&mut self, login: Option<&Login>) {
        if self.sees != Sees::Picture {
            return;
        }
        let mut line = [0u8; 160];
        let t = self.texts;
        let login = login.map(|l| Box {
            shown: shown(&l.entry),
            note: match l.refusal {
                None => Note::None,
                Some(why) => Note::Error(match why {
                    Refusal::Wrong => t.wrong,
                    Refusal::LittleMemory => t.little_memory,
                    Refusal::NotAKey => t.not_a_key,
                    Refusal::Failed(_) => t.failed,
                    Refusal::Count(n) => with_number(t.count, n, &mut line),
                    Refusal::Unknown(n) => with_number(t.unknown, n, &mut line),
                }),
            },
        });
        let view = View {
            texts: t,
            bar: self.bar,
            light: self.light,
            step: self.step,
            keymap: self.keymap,
            login,
        };
        self.screen.canvas().draw(&view);
        let all = 0..self.screen.block.1;
        self.screen.show(all);
    }

    /// The bar moves towards what is done, and the light in it goes on.
    fn tick(&mut self) {
        let goal = DONE[self.step];
        self.bar += (goal.saturating_sub(self.bar)).div_ceil(6);
        self.light = (self.light + 25) % FULL;
        if self.sees == Sees::Picture {
            let (bar, light, rows) = (self.bar, self.light, self.screen.scale.bar_rows());
            self.screen.canvas().bar(bar, light);
            self.screen.show(rows);
        }
    }
}

fn shown(entry: &crate::entry::Entry) -> Shown<'_> {
    let text = core::str::from_utf8(entry.text()).unwrap_or("");
    match entry.mode() {
        Mode::Password => Shown::Dots(text.chars().count()),
        Mode::Recovery => Shown::Words(text),
    }
}

fn with_number<'a>(text: &str, n: usize, line: &'a mut [u8; 160]) -> &'a str {
    let (before, after) = text.split_once("{}").unwrap_or((text, ""));
    format_into(line, format_args!("{before}{n}{after}"))
}

const BACK: &str = "\x1b[2mEsc: back to the picture   Page Up/Page Down: earlier lines\x1b[0m";

pub fn run(start: &Startup<'_>) -> u32 {
    let given = |name| start.capability(name);
    let (Some(display), Some(console), Some(steps), Some(asks)) = (
        given("display"),
        given("console"),
        given("boot-steps"),
        given("boot-asks"),
    ) else {
        let _ = libtoren::debug_write("unlock: FAIL missing a capability for the boot picture\n");
        return 1;
    };
    let (steps, asks, out) = (Notification(steps), Notification(asks), Console(console));
    let arg = |name: &str| start.args().split(' ').find_map(|a| a.strip_prefix(name));
    let Some(screen) = Screen::open(display) else {
        let _ = libtoren::debug_write("unlock: no boot picture on a screen of this kind\n");
        return 1;
    };
    let step = arg("step=")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
        .min(STEPS - 1);
    let mut show = Show {
        screen,
        sees: Sees::Picture,
        texts: texts::of(arg("lang=").unwrap_or("")),
        keymap: arg("keymap=").unwrap_or(""),
        step,
        bar: DONE[step],
        light: 0,
    };
    if console_bind(console, Some((steps, KEYS))).is_err() {
        return 1;
    }
    if arg("text=") == Some("1") {
        show.sees = Sees::Text;
        let _ = asks.signal(SHOW_TEXT);
    }
    show.draw(None);
    let mut login = match given("tfs-unlock").map(|tfs| Login::new(Endpoint(tfs))) {
        Some(Ok(login)) => login,
        Some(Err(())) => return 1,
        None => None,
    };
    match &login {
        Some(asked) => {
            asked.begin(&out);
            show.draw(login.as_ref());
            let _ = libtoren::debug_write("unlock: the boot picture asks for the password\n");
        }
        None => {
            let _ = asks.signal(ANSWERED);
            if show.sees == Sees::Text {
                out.say(BACK);
            }
        }
    }
    let now = || clock_get().unwrap_or(0);
    let mut since = now();
    loop {
        // A question waits for a person, the rest of the start for nobody.
        let moving = login.is_none() && show.sees != Sees::Returning;
        let until = if moving {
            Deadline::At(now().saturating_add(FRAME_NS).max(1))
        } else {
            Deadline::Never
        };
        let bits = match steps.wait(until) {
            Ok(bits) => bits,
            Err(libtoren::Error::TimedOut) => 0,
            Err(_) => return 1,
        };
        if bits & SHOWN != 0 && show.sees == Sees::Returning {
            show.sees = Sees::Picture;
            show.screen.around = true;
            show.draw(login.as_ref());
        }
        if bits >> FIRST_STEP != 0 {
            show.step = ((bits >> FIRST_STEP).ilog2() as usize).min(STEPS - 1);
            since = now();
            show.draw(login.as_ref());
        }
        if bits & END != 0 {
            if show.sees == Sees::Picture {
                show.bar = FULL;
                show.draw(None);
                return 0;
            }
            if login.is_none() {
                out.say("\r\x1b[K");
            }
            return if show.sees == Sees::Text { 3 } else { 0 };
        }
        let mut typed = [0u32; 32];
        loop {
            let n = match console_read(console, &mut typed) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => return 1,
            };
            for &k in &typed[..n] {
                if k == ESCAPE {
                    turn(&mut show, &out, asks, login.is_none());
                    since = now();
                    continue;
                }
                let Some(asked) = &mut login else {
                    continue;
                };
                let answer = asked.key(k, &out, &mut |entry| show.checking(entry));
                if answer != Answer::Asking {
                    login = None;
                    since = now();
                    let _ = asks.signal(ANSWERED);
                    if show.sees == Sees::Text {
                        out.say(BACK);
                    }
                }
            }
            typed.zeroize();
            show.draw(login.as_ref());
        }
        if login.is_none() {
            show.tick();
            if show.sees == Sees::Picture && now().saturating_sub(since) > PATIENCE_NS {
                out.say("\x1b[33mThis step of the start takes unusually long.\x1b[0m\n");
                turn(&mut show, &out, asks, true);
            }
        }
    }
}

/// Esc: the text instead of the picture, or back. `loading`: nothing is asked, so there is a line to say how to return.
fn turn(show: &mut Show, out: &Console, asks: Notification, loading: bool) {
    match show.sees {
        Sees::Picture => {
            show.sees = Sees::Text;
            // Typed recovery words may be in it, and nothing is drawn until the picture is back.
            show.screen.canvas().pixels.fill(0);
            if loading {
                out.say(BACK);
            }
            let _ = asks.signal(SHOW_TEXT);
        }
        Sees::Text => {
            show.sees = Sees::Returning;
            if loading {
                out.say("\r\x1b[K");
            }
            let _ = asks.signal(HIDE_TEXT);
        }
        Sees::Returning => {}
    }
}

impl Show<'_> {
    fn checking(&mut self, entry: &crate::entry::Entry) {
        if self.sees != Sees::Picture {
            return;
        }
        let login = Some(Box {
            shown: shown(entry),
            note: Note::Checking,
        });
        let view = View {
            texts: self.texts,
            bar: self.bar,
            light: 0,
            step: self.step,
            keymap: self.keymap,
            login,
        };
        self.screen.canvas().draw(&view);
        let all = 0..self.screen.block.1;
        self.screen.show(all);
    }
}
