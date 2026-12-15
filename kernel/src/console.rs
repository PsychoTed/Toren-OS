//! Textkonsol ovanpå en grafisk bildbuffert (framebuffer).
//!
//! Vi håller ett rutnät av tecken i minnet och ritar varje tecken med ett
//! förrastrerat typsnitt (Noto Sans Mono). Rutnätet behövs för att kunna rulla
//! texten utan att läsa från bildbufferten (som är långsam att läsa från).
//!
//! Rutnätet allokeras på heapen i exakt skärmens storlek (`enable_grid`, när
//! minneshanteringen startat). Före det ritas tecknen direkt, och när skärmen
//! är full börjar den om uppifrån. (Fram till 0.3 var rutnätet en statisk
//! tabell för 240x100 tecken: 188 KiB i kärnans avbild oavsett skärm.) Allt som skrivs speglas också till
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
const MAX_COLS: usize = 400;
const MAX_ROWS: usize = 200;

/// Konsolens färgroller. Paletten är fastställd i ADR-0016 (docs/adr/0016-console-palette.md):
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

impl Color {
    const ALL: [Color; 7] = [Color::Normal, Color::Bright, Color::Dim, Color::Green, Color::Cyan, Color::Yellow, Color::Red];
}

/// Ett tecken och dess färg packat i 4 byte: tecknet (21 bitar) och färgen
/// (index i `Color::ALL`) i de översta bitarna.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell(u32);

impl Cell {
    const fn new(ch: char, color: Color) -> Cell {
        Cell(ch as u32 | (color as u32) << 24)
    }
    fn ch(self) -> char {
        char::from_u32(self.0 & 0x1F_FFFF).unwrap_or('?')
    }
    fn color(self) -> Color {
        Color::ALL.get((self.0 >> 24) as usize).copied().unwrap_or(Color::Normal)
    }
}

const BLANK: Cell = Cell::new(' ', Color::Normal);
/// Tecken som ritades innan rutnätet fanns. Räknas som tomt när det ritas om,
/// men skiljer sig från `BLANK` så att det skrivs över vid rullning.
const UNKNOWN: Cell = Cell::new('\0', Color::Normal);

struct Screen {
    addr: *mut u8,
    width: usize,
    height: usize,
    pitch: usize,
    bytes_pp: usize,
    shifts: (u8, u8, u8),
    sizes: (u8, u8, u8),
}

/// The screen as the console found it (for `display`, which hands it to a
/// program).
#[derive(Clone, Copy)]
pub struct ScreenInfo {
    /// Kernel (HHDM) address of the first pixel.
    pub addr: *mut u8,
    pub width: usize,
    pub height: usize,
    pub pitch: usize,
    pub bpp: usize,
    /// Red, green, blue: (shift, size) in bits.
    pub shifts: (u8, u8, u8),
    pub sizes: (u8, u8, u8),
}

/// While a program owns the screen (`display`) the console draws nothing:
/// its text still goes to the grid and the serial port, and is drawn again
/// on `resume`. A panic draws regardless (`panic`).
static PAUSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The screen, if there is one the console draws on.
pub fn screen() -> Option<ScreenInfo> {
    let c = CONSOLE.lock();
    c.screen.as_ref().map(|s| ScreenInfo { addr: s.addr, width: s.width, height: s.height, pitch: s.pitch, bpp: s.bytes_pp * 8, shifts: s.shifts, sizes: s.sizes })
}

/// Stop drawing on the screen (a program owns it now).
pub fn pause() {
    // Wait for any in-progress framebuffer writes before granting ownership.
    let _console = CONSOLE.lock();
    PAUSED.store(true, core::sync::atomic::Ordering::Release);
}

/// Draw on the screen again, starting with everything in the grid.
pub fn resume() {
    let mut c = CONSOLE.lock();
    PAUSED.store(false, core::sync::atomic::Ordering::Release);
    c.redraw();
}

/// Draw again without taking the lock or redrawing (the panic path: the
/// system stops, the message must be seen).
pub fn unpause_for_panic() {
    PAUSED.store(false, core::sync::atomic::Ordering::Release);
}

/// Is the console paused (self-tests)?
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn paused() -> bool {
    PAUSED.load(core::sync::atomic::Ordering::Acquire)
}

pub struct Console {
    screen: Option<Screen>,
    boot_band: bool,
    cols: usize,
    rows: usize,
    cx: usize,
    cy: usize,
    color: Color,
    /// `cols * rows` celler på heapen, eller null före `enable_grid`.
    grid: *mut Cell,
    cell_w: usize,
    cell_h: usize,
}

unsafe impl Send for Console {}

pub static CONSOLE: Mutex<Console> = Mutex::new(Console {
    screen: None,
    boot_band: false,
    cols: 0,
    rows: 0,
    cx: 0,
    cy: 0,
    color: Color::Normal,
    grid: core::ptr::null_mut(),
    cell_w: 1,
    cell_h: 1,
});

pub fn init(fb: Option<&Framebuffer>) {
    let mut c = CONSOLE.lock();
    c.cell_w = get_raster_width(WEIGHT, HEIGHT);
    c.cell_h = HEIGHT.val() + LINE_GAP;
    c.screen = fb.and_then(|fb| console_screen(fb, c.cell_w, c.cell_h));
    c.boot_band = fb.zip(c.screen.as_ref()).is_some_and(|(fb, screen)| supports_boot_band(fb, screen));
    if let Some((width, height)) = c.resolution() {
        c.cols = ((width - 2 * MARGIN) / c.cell_w).min(MAX_COLS);
        c.rows = ((height - 2 * MARGIN) / c.cell_h).min(MAX_ROWS);
    } else {
        c.cols = 80;
        c.rows = 25;
    }
    c.clear();
}

fn console_screen(fb: &Framebuffer, cell_w: usize, cell_h: usize) -> Option<Screen> {
    if !matches!(fb.bpp, 24 | 32) || fb.address.is_null() {
        return None;
    }
    let bytes_pp = usize::from(fb.bpp / 8);
    let addr = fb.address as usize;
    let (width, height, pitch) = (fb.width as usize, fb.height as usize, fb.pitch as usize);
    if width < 2 * MARGIN + cell_w || height < 2 * MARGIN + cell_h
        || width.checked_mul(bytes_pp)? > pitch
        || (bytes_pp == 4 && (addr | pitch) & 3 != 0)
    {
        return None;
    }
    if [fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift].iter().any(|&shift| shift >= 32) {
        return None;
    }
    addr.checked_add(height.checked_mul(pitch)?)?;
    Some(Screen {
        addr: fb.address, width, height, pitch, bytes_pp,
        shifts: (fb.red_mask_shift, fb.green_mask_shift, fb.blue_mask_shift),
        sizes: (fb.red_mask_size, fb.green_mask_size, fb.blue_mask_size),
    })
}

fn supports_boot_band(fb: &Framebuffer, screen: &Screen) -> bool {
    use crate::limine::{HHDM, MEMMAP, MEMMAP_FRAMEBUFFER};
    if fb.memory_model != 1 {
        return false;
    }
    let mut used = 0u32;
    for (shift, bits) in [
        (fb.red_mask_shift, fb.red_mask_size),
        (fb.green_mask_shift, fb.green_mask_size),
        (fb.blue_mask_shift, fb.blue_mask_size),
    ] {
        if bits != 8 || u16::from(shift) + 8 > fb.bpp {
            return false;
        }
        let mask = 0xff << shift;
        if used & mask != 0 {
            return false;
        }
        used |= mask;
    }
    let Some(hhdm) = HHDM.response() else { return false };
    let Some(phys) = (screen.addr as u64).checked_sub(hhdm.offset) else { return false };
    let Some(end) = phys.checked_add((screen.pitch * MARGIN) as u64) else { return false };
    MEMMAP.response().is_some_and(|map| map.entries().any(|e| {
        e.kind == MEMMAP_FRAMEBUFFER && e.base <= phys
            && e.base.checked_add(e.length).is_some_and(|limit| end <= limit)
    }))
}

/// Keep the diagnostic band only if the new HHDM maps its full extent with
/// write combining. The console retains its own framebuffer eligibility.
#[cfg(target_arch = "x86_64")]
pub fn check_boot_band(mut mapped: impl FnMut(u64) -> bool) {
    use crate::mm::{PAGE_SIZE, align_down};
    let mut c = CONSOLE.lock();
    if c.boot_band && let Some(s) = &c.screen {
        let start = s.addr as u64;
        let last = start + (s.pitch * MARGIN - 1) as u64;
        let pages = align_down(start, PAGE_SIZE)..=align_down(last, PAGE_SIZE);
        c.boot_band = pages.step_by(PAGE_SIZE as usize).all(&mut mapped);
    }
}

#[derive(Clone, Copy)]
pub enum BootStage {
    Descriptors,
    PageTables,
    Console,
    Acpi,
    Timer,
    Scheduler,
    Ready,
}

static BOOT_DIAGNOSTICS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Draw inside the top margin without allocating, reading pixels or waiting
/// on a console lock that a fault may have interrupted.
pub fn boot_stage(stage: BootStage) {
    use core::sync::atomic::Ordering;
    if !BOOT_DIAGNOSTICS.load(Ordering::Relaxed) {
        return;
    }
    let Some(c) = CONSOLE.try_lock() else { return };
    let rgb = match stage {
        BootStage::Descriptors => 0x7e57c2,
        BootStage::PageTables => 0x2878ff,
        BootStage::Console => 0x15bdd4,
        BootStage::Acpi => 0xffb000,
        BootStage::Timer => 0xffffff,
        BootStage::Scheduler => 0x88cc00,
        BootStage::Ready => 0x00b45a,
    };
    c.draw_boot_band(rgb);
}

/// Called by the panic path after it has stopped the other CPUs and
/// recovered the console lock from any interrupted owner.
pub fn boot_panic() {
    if BOOT_DIAGNOSTICS.load(core::sync::atomic::Ordering::Relaxed) {
        CONSOLE.lock().draw_boot_band(0xff2020);
    }
}

pub fn finish_boot_diagnostics() {
    BOOT_DIAGNOSTICS.store(false, core::sync::atomic::Ordering::Relaxed);
}

/// Skapa rutnätet på heapen. Anropas en gång, när heapen finns.
pub fn enable_grid() {
    let mut c = CONSOLE.lock();
    let n = c.cols * c.rows;
    let mut cells = alloc::vec![BLANK; n];
    // Det som redan står på skärmen finns inte i rutnätet.
    let drawn = (c.cy * c.cols + c.cx).min(n);
    cells[..drawn].fill(UNKNOWN);
    c.grid = alloc::boxed::Box::leak(cells.into_boxed_slice()).as_mut_ptr();
}

impl Console {
    fn draw_boot_band(&self, rgb: u32) {
        if self.boot_band && let Some(s) = &self.screen {
            for y in 0..MARGIN {
                for x in 0..s.width {
                    self.put_pixel(x, y, rgb);
                }
            }
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    pub fn resolution(&self) -> Option<(usize, usize)> {
        self.screen.as_ref().map(|s| (s.width, s.height))
    }

    fn cell(&self, col: usize, row: usize) -> Cell {
        if self.grid.is_null() {
            return BLANK;
        }
        // SAFETY: grid pekar på cols * rows celler (enable_grid), och col < cols, row < rows.
        unsafe { *self.grid.add(row * self.cols + col) }
    }

    fn set_cell(&mut self, col: usize, row: usize, cell: Cell) {
        if !self.grid.is_null() {
            // SAFETY: som i `cell`.
            unsafe { *self.grid.add(row * self.cols + col) = cell };
        }
    }

    fn put_pixel(&self, x: usize, y: usize, rgb: u32) {
        let Some(s) = &self.screen else { return };
        if PAUSED.load(core::sync::atomic::Ordering::Relaxed) {
            return;
        }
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
        self.draw(col, row, self.cell(col, row));
    }

    fn draw(&self, col: usize, row: usize, cell: Cell) {
        if self.screen.is_none() {
            return;
        }
        let cell = if cell == UNKNOWN { BLANK } else { cell };
        let x0 = MARGIN + col * self.cell_w;
        let y0 = MARGIN + row * self.cell_h;
        let raster = get_raster(cell.ch(), WEIGHT, HEIGHT).or_else(|| get_raster('?', WEIGHT, HEIGHT));
        let fg = cell.color().rgb();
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

    /// Draw the whole screen from the grid (after a program owned it).
    fn redraw(&mut self) {
        self.fill_screen(BACKGROUND);
        for row in 0..self.rows {
            for col in 0..self.cols {
                if self.cell(col, row) != BLANK {
                    self.draw_cell(col, row);
                }
            }
        }
        self.draw_cursor(true);
    }

    pub fn clear(&mut self) {
        if !self.grid.is_null() {
            // SAFETY: som i `cell`.
            unsafe { core::slice::from_raw_parts_mut(self.grid, self.cols * self.rows).fill(BLANK) };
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
        if self.grid.is_null() {
            // Inget rutnät än: börja om uppifrån.
            self.fill_screen(BACKGROUND);
            return;
        }
        for row in 0..self.rows {
            for col in 0..self.cols {
                let new = if row + 1 < self.rows { self.cell(col, row + 1) } else { BLANK };
                if self.cell(col, row) != new {
                    self.set_cell(col, row, new);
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
            self.cy = if self.grid.is_null() { 0 } else { self.rows - 1 };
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
                self.set_cell(self.cx, self.cy, BLANK);
                self.draw(self.cx, self.cy, BLANK);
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
                let cell = Cell::new(c, self.color);
                self.set_cell(self.cx, self.cy, cell);
                self.draw(self.cx, self.cy, cell);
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
