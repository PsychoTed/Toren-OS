//! Textkonsol ovanpå en grafisk bildbuffert (framebuffer).
//!
//! Vi håller ett rutnät av tecken i minnet och ritar varje tecken med ett
//! förrastrerat typsnitt (Noto Sans Mono). Allt som skrivs speglas också till
//! seriekonsolen, så att man kan köra systemet "huvudlöst" via `-serial stdio`.

use crate::arch;
use crate::limine::Framebuffer;
use crate::sync::Mutex;
use core::fmt;
use noto_sans_mono_bitmap::{FontWeight, RasterHeight, get_raster, get_raster_width};

const WEIGHT: FontWeight = FontWeight::Regular;
const HEIGHT: RasterHeight = RasterHeight::Size20;
const LINE_GAP: usize = 2;
const MARGIN: usize = 8;
const MAX_COLS: usize = 240;
const MAX_ROWS: usize = 100;

/// Konsolens färgroller. Paletten är fastställd i ADR-0016 (docs/adr/0016-konsolpalett.md):
/// ändra inte värdena i `rgb`, `ansi` eller `BACKGROUND` utan en ny ADR.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Normal,
    Bright,
    Dim,
    Green,
    Cyan,
    Yellow,
    Red,
}

impl Color {
    fn rgb(self) -> u32 {
        match self {
            Color::Normal => 0xC8CCD4,
            Color::Bright => 0xFFFFFF,
            Color::Dim => 0x6B7280,
            Color::Green => 0x5FD38D,
            Color::Cyan => 0x56C8E8,
            Color::Yellow => 0xF2C14E,
            Color::Red => 0xFF6B6B,
        }
    }
    fn ansi(self) -> &'static str {
        match self {
            Color::Normal => "\x1b[0m",
            Color::Bright => "\x1b[1;97m",
            Color::Dim => "\x1b[90m",
            Color::Green => "\x1b[92m",
            Color::Cyan => "\x1b[96m",
            Color::Yellow => "\x1b[93m",
            Color::Red => "\x1b[91m",
        }
    }
}

const BACKGROUND: u32 = 0x10141C;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    ch: char,
    color: Color,
}

const BLANK: Cell = Cell { ch: ' ', color: Color::Normal };

struct Screen {
    addr: *mut u8,
    width: usize,
    height: usize,
    pitch: usize,
    bytes_pp: usize,
    shifts: (u8, u8, u8),
}

pub struct Console {
    screen: Option<Screen>,
    cols: usize,
    rows: usize,
    cx: usize,
    cy: usize,
    color: Color,
    grid: [[Cell; MAX_COLS]; MAX_ROWS],
    cell_w: usize,
    cell_h: usize,
}

unsafe impl Send for Console {}

pub static CONSOLE: Mutex<Console> = Mutex::new(Console {
    screen: None,
    cols: 0,
    rows: 0,
    cx: 0,
    cy: 0,
    color: Color::Normal,
    grid: [[BLANK; MAX_COLS]; MAX_ROWS],
    cell_w: 1,
    cell_h: 1,
});

pub fn init(fb: Option<&Framebuffer>) {
    let mut c = CONSOLE.lock();
    if let Some(fb) = fb.filter(|f| f.bpp == 32 || f.bpp == 24) {
        c.cell_w = get_raster_width(WEIGHT, HEIGHT);
        c.cell_h = HEIGHT.val() + LINE_GAP;
        c.screen = Some(Screen {
            addr: fb.address,
            width: fb.width as usize,
            height: fb.height as usize,
            pitch: fb.pitch as usize,
            bytes_pp: fb.bpp as usize / 8,
            shifts: (fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift),
        });
        c.cols = ((fb.width as usize - 2 * MARGIN) / c.cell_w).min(MAX_COLS);
        c.rows = ((fb.height as usize - 2 * MARGIN) / c.cell_h).min(MAX_ROWS);
    } else {
        // Ingen skärm: bara seriell konsol.
        c.cols = 80;
        c.rows = 25;
    }
    c.clear();
}

impl Console {
    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn resolution(&self) -> Option<(usize, usize)> {
        self.screen.as_ref().map(|s| (s.width, s.height))
    }

    fn put_pixel(&self, x: usize, y: usize, rgb: u32) {
        let Some(s) = &self.screen else { return };
        if x >= s.width || y >= s.height {
            return;
        }
        let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
        let px = (r << s.shifts.0) | (g << s.shifts.1) | (b << s.shifts.2);
        let off = y * s.pitch + x * s.bytes_pp;
        unsafe {
            if s.bytes_pp == 4 {
                core::ptr::write_volatile(s.addr.add(off) as *mut u32, px);
            } else {
                for i in 0..3 {
                    core::ptr::write_volatile(s.addr.add(off + i), (px >> (8 * i)) as u8);
                }
            }
        }
    }

    fn fill_screen(&self, rgb: u32) {
        let Some(s) = &self.screen else { return };
        for y in 0..s.height {
            for x in 0..s.width {
                self.put_pixel(x, y, rgb);
            }
        }
    }

    fn draw_cell(&self, col: usize, row: usize) {
        if self.screen.is_none() {
            return;
        }
        let cell = self.grid[row][col];
        let x0 = MARGIN + col * self.cell_w;
        let y0 = MARGIN + row * self.cell_h;
        let raster = get_raster(cell.ch, WEIGHT, HEIGHT).or_else(|| get_raster('?', WEIGHT, HEIGHT));
        let fg = cell.color.rgb();
        for y in 0..self.cell_h {
            for x in 0..self.cell_w {
                let i = raster.as_ref().and_then(|r| r.pixel(x, y)).unwrap_or(0);
                self.put_pixel(x0 + x, y0 + y, blend(BACKGROUND, fg, i));
            }
        }
    }

    fn draw_cursor(&self, visible: bool) {
        if self.screen.is_none() || self.cy >= self.rows || self.cx >= self.cols {
            return;
        }
        if visible {
            let x0 = MARGIN + self.cx * self.cell_w;
            let y0 = MARGIN + self.cy * self.cell_h + self.cell_h - 3;
            for y in 0..2 {
                for x in 0..self.cell_w {
                    self.put_pixel(x0 + x, y0 + y, Color::Bright.rgb());
                }
            }
        } else {
            self.draw_cell(self.cx, self.cy);
        }
    }

    pub fn clear(&mut self) {
        for row in self.grid.iter_mut() {
            row.fill(BLANK);
        }
        self.cx = 0;
        self.cy = 0;
        self.fill_screen(BACKGROUND);
        self.draw_cursor(true);
        serial_str("\x1b[2J\x1b[H");
    }

    pub fn set_color(&mut self, color: Color) {
        self.color = color;
        serial_str(color.ansi());
    }

    fn scroll(&mut self) {
        for row in 0..self.rows {
            for col in 0..self.cols {
                let new = if row + 1 < self.rows { self.grid[row + 1][col] } else { BLANK };
                if self.grid[row][col] != new {
                    self.grid[row][col] = new;
                    self.draw_cell(col, row);
                }
            }
        }
    }

    fn newline(&mut self) {
        self.cx = 0;
        self.cy += 1;
        if self.cy >= self.rows {
            self.scroll();
            self.cy = self.rows - 1;
        }
    }

    pub fn put_char(&mut self, ch: char) {
        self.draw_cursor(false);
        match ch {
            '\n' => {
                self.newline();
                serial_str("\r\n");
            }
            '\r' => self.cx = 0,
            '\x08' => {
                if self.cx > 0 {
                    self.cx -= 1;
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.cols - 1;
                }
                self.grid[self.cy][self.cx] = BLANK;
                self.draw_cell(self.cx, self.cy);
                serial_str("\x08 \x08");
            }
            '\t' => {
                for _ in 0..(4 - self.cx % 4) {
                    self.put_char(' ');
                }
            }
            c => {
                if self.cx >= self.cols {
                    self.newline();
                }
                self.grid[self.cy][self.cx] = Cell { ch: c, color: self.color };
                self.draw_cell(self.cx, self.cy);
                self.cx += 1;
                let mut buf = [0u8; 4];
                serial_str(c.encode_utf8(&mut buf));
            }
        }
        self.draw_cursor(true);
    }
}

fn blend(bg: u32, fg: u32, i: u8) -> u32 {
    let i = i as u32;
    let mix = |shift: u32| {
        let b = (bg >> shift) & 0xFF;
        let f = (fg >> shift) & 0xFF;
        ((b * (255 - i) + f * i) / 255) << shift
    };
    mix(16) | mix(8) | mix(0)
}

fn serial_str(s: &str) {
    for b in s.bytes() {
        arch::serial_write(b);
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            self.put_char(c);
        }
        Ok(())
    }
}

pub fn _print(args: fmt::Arguments) {
    use fmt::Write;
    let _ = CONSOLE.lock().write_fmt(args);
}

pub fn set_color(color: Color) {
    CONSOLE.lock().set_color(color);
}

#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => ($crate::console::_print(format_args!($($arg)*)));
}

#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}

/// Skriv i en viss färg och återgå sedan till normal färg.
#[macro_export]
macro_rules! cprint {
    ($color:expr, $($arg:tt)*) => {{
        $crate::console::set_color($color);
        $crate::print!($($arg)*);
        $crate::console::set_color($crate::console::Color::Normal);
    }};
}
