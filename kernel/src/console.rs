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
use crate::font;
use crate::limine::Framebuffer;
use crate::sync::Mutex;
use core::fmt;

const LINE_GAP: usize = 2;
const MARGIN: usize = 8;
const MAX_COLS: usize = 400;
const MAX_ROWS: usize = 200;
/// Scrollback: lines that leave the top of the screen, at most this many
/// and at most `HISTORY_BYTES` of cells (about 1,300 lines at 1920 px wide).
/// The ring grows `HISTORY_STEP` lines at a time as lines scroll off, so an
/// idle system only holds what it has printed.
const HISTORY_LINES: usize = 2000;
const HISTORY_BYTES: usize = 1024 * 1024;
const HISTORY_STEP: usize = 64;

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
    /// Physical width and height in centimetres from EDID, 0 if unknown.
    size_cm: (u8, u8),
}

impl Screen {
    /// `rgb` as the screen stores it.
    fn pixel(&self, rgb: u32) -> u32 {
        let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
        (r << self.shifts.0) | (g << self.shifts.1) | (b << self.shifts.2)
    }

    /// Write `len` pixels from (`x`, `y`) to the right, if they are on the screen and it is the console's.
    fn put_row(&self, x: usize, y: usize, len: usize, pixel: impl Fn(usize) -> u32) {
        if PAUSED.load(core::sync::atomic::Ordering::Relaxed) || y >= self.height {
            return;
        }
        let len = len.min(self.width.saturating_sub(x));
        let start = self.addr.wrapping_add(y * self.pitch + x * self.bytes_pp);
        for i in 0..len {
            let px = pixel(i);
            // SAFETY: x + i < width and y < height, and `console_screen` checked the size, the pitch and that
            // pixels of four bytes are aligned.
            unsafe {
                if self.bytes_pp == 4 {
                    core::ptr::write_volatile(start.cast::<u32>().add(i), px);
                } else {
                    for byte in 0..3 {
                        core::ptr::write_volatile(start.add(3 * i + byte), (px >> (8 * byte)) as u8);
                    }
                }
            }
        }
    }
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
    /// Physical width and height in centimetres from EDID, 0 if unknown.
    pub size_cm: (u8, u8),
}

/// In `Console::shown`: the screen has something else there. Never in the grid.
const STALE: Cell = Cell(u32::MAX);

/// While a program owns the screen (`display`) the console draws nothing:
/// its text still goes to the grid and the serial port, and is drawn again
/// on `resume`. A panic draws regardless (`panic`).
static PAUSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The screen, if there is one the console draws on.
pub fn screen() -> Option<ScreenInfo> {
    let c = CONSOLE.lock();
    c.screen.as_ref().map(|s| ScreenInfo { addr: s.addr, width: s.width, height: s.height, pitch: s.pitch, bpp: s.bytes_pp * 8, shifts: s.shifts, sizes: s.sizes, size_cm: s.size_cm })
}

/// Stop drawing on the screen (a program owns it now).
pub fn pause() {
    // Wait for any in-progress framebuffer writes before granting ownership.
    let mut c = CONSOLE.lock();
    PAUSED.store(true, core::sync::atomic::Ordering::Release);
    // What the program draws takes the place of all of it: a panic draws over that.
    c.shown.fill(STALE);
}

/// Draw on the screen again, starting with everything in the grid.
pub fn resume() {
    let mut c = CONSOLE.lock();
    PAUSED.store(false, core::sync::atomic::Ordering::Release);
    c.view = 0;
    c.frozen = false;
    c.redraw();
}

/// Handle a console key that moves the view: Page Up/Down scroll the
/// history by a page, Scroll Lock/Pause freezes the view (output goes on
/// in the background) or lets it follow again. Returns `true` if the key
/// was used. Any other key brings the view back to the live screen, so
/// typing never happens out of sight.
pub fn scroll_key(key: crate::arch::Key) -> bool {
    use crate::arch::Key;
    let mut c = CONSOLE.lock();
    let page = c.rows.saturating_sub(1).max(1);
    match key {
        Key::PageUp => c.scroll_view(page as isize),
        Key::PageDown => c.scroll_view(-(page as isize)),
        Key::Freeze => {
            c.frozen = !c.frozen;
            if !c.frozen {
                c.view = 0;
            }
            c.redraw();
        }
        _ => {
            c.follow();
            return false;
        }
    }
    true
}

/// Lines the view is scrolled back, and whether it is frozen (self-tests).
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn view_state() -> (usize, bool) {
    let c = CONSOLE.lock();
    (c.view, c.frozen)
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
    /// What the screen shows, cell for cell (empty before `enable_grid`), and where it shows the cursor.
    /// Writing changes only the grid. [`Console::present`] then draws the cells that differ, once for all that
    /// was written together: many lines scroll the screen once.
    shown: alloc::vec::Vec<Cell>,
    cursor_at: Option<usize>,
    /// Between `log_begin` or `shell_begin` and its end, which draws what was written.
    writing: bool,
    cell_w: usize,
    cell_h: usize,
    /// Lines scrolled off the top: a ring of `history_cap` lines of `cols`
    /// cells, `history_len` of them used from `history_start` (the oldest).
    /// Grows towards `history_max` lines until it first wraps.
    history: alloc::vec::Vec<Cell>,
    history_cap: usize,
    history_max: usize,
    history_start: usize,
    history_len: usize,
    /// Lines the view is scrolled back from the live screen (0 = live).
    /// While it is above 0 nothing is drawn: output lands in the grid and
    /// history, and the view keeps showing the same lines.
    view: usize,
    /// Scroll Lock/Pause: the view does not follow new lines.
    frozen: bool,
    /// Mirror output to the serial port (off only for self-test consoles).
    serial: bool,
    /// The console shell's unfinished line, kept apart from log output.
    line: ShellLine,
}

/// The line the console's program (the shell, the installer) is writing:
/// what it wrote since its last line break, so a log line (a driver's
/// `debug_write`, a kernel message) that arrives in the middle of it, say
/// after the prompt, goes on a line of its own above it and the unfinished
/// line is written again under it (a prompt is never left hidden in the
/// log). At most [`SHELL_LINE`] bytes; a longer line only gets the line
/// break. Wiped at each line break: an echoed recovery word must not stay.
struct ShellLine {
    text: [u8; SHELL_LINE],
    len: usize,
    /// The text fits: it can be written again.
    whole: bool,
    /// The current row holds this line alone, from column 0, on one row:
    /// a log line may blank it and write it again.
    alone: bool,
    /// The shell wrote last (else a log writer did).
    last: bool,
    /// Write the line again once the log has ended its line.
    again: bool,
    /// The text being written moves the cursor to another row or erases there.
    moved: bool,
}

const SHELL_LINE: usize = 256;

impl ShellLine {
    const fn new() -> Self {
        Self { text: [0; SHELL_LINE], len: 0, whole: true, alone: true, last: false, again: false, moved: false }
    }

    fn reset(&mut self) {
        self.text.fill(0);
        self.len = 0;
        self.whole = true;
        self.alone = true;
    }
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
    shown: alloc::vec::Vec::new(),
    cursor_at: None,
    writing: false,
    cell_w: 1,
    cell_h: 1,
    history: alloc::vec::Vec::new(),
    history_cap: 0,
    history_max: 0,
    history_start: 0,
    history_len: 0,
    view: 0,
    frozen: false,
    serial: true,
    line: ShellLine::new(),
});

pub fn init(fb: Option<&Framebuffer>) {
    let mut c = CONSOLE.lock();
    c.cell_w = font::WIDTH;
    c.cell_h = font::HEIGHT + LINE_GAP;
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
        size_cm: fb.edid_size_cm(),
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
    c.shown = cells.clone();
    if PAUSED.load(core::sync::atomic::Ordering::Relaxed) {
        c.shown.fill(STALE);
    }
    let cursor = c.cy * c.cols + c.cx;
    c.cursor_at = (cursor < n).then_some(cursor);
    c.grid = alloc::boxed::Box::leak(cells.into_boxed_slice()).as_mut_ptr();
    c.history_max = (HISTORY_BYTES / (c.cols.max(1) * core::mem::size_of::<Cell>())).min(HISTORY_LINES);
}

impl Console {
    /// Make room for `HISTORY_STEP` more lines while the ring has not
    /// wrapped yet. Never during a panic (the heap lock may be held by the
    /// code that panicked); without memory the ring just stops growing and
    /// starts reusing its oldest lines.
    fn grow_history(&mut self) {
        let lines = (self.history_cap + HISTORY_STEP).min(self.history_max);
        if lines <= self.history_cap || crate::panic::in_progress() {
            return;
        }
        let Some(n) = lines.checked_mul(self.cols) else { return };
        let more = n - self.history.len();
        if self.history.try_reserve_exact(more).is_ok() {
            self.history.resize(n, BLANK);
            self.history_cap = lines;
        }
    }

    /// Keep grid row 0 (about to scroll off) as the newest history line.
    fn push_history(&mut self) {
        if self.grid.is_null() {
            return;
        }
        if self.history_len == self.history_cap && self.history_start == 0 {
            self.grow_history();
        }
        let (cols, cap) = (self.cols, self.history_cap);
        if cap == 0 {
            return;
        }
        let at = (self.history_start + self.history_len) % cap;
        // SAFETY: grid points to cols * rows cells (enable_grid), rows >= 1.
        let row0 = unsafe { core::slice::from_raw_parts(self.grid, cols) };
        self.history[at * cols..(at + 1) * cols].copy_from_slice(row0);
        if self.history_len < cap {
            self.history_len += 1;
        } else {
            self.history_start = (self.history_start + 1) % cap;
        }
    }

    /// The cell shown at (col, row) of the current view: history above
    /// the live grid when scrolled back.
    fn view_cell(&self, col: usize, row: usize) -> Cell {
        if row >= self.view {
            return self.cell(col, row - self.view);
        }
        let line = self.history_len - self.view + row;
        let at = (self.history_start + line) % self.history_cap;
        self.history[at * self.cols + col]
    }

    /// Move the view `lines` back (negative: forward), within the history.
    fn scroll_view(&mut self, lines: isize) {
        let want = if lines >= 0 {
            self.view.saturating_add(lines as usize)
        } else {
            self.view.saturating_sub(lines.unsigned_abs())
        };
        let view = want.min(self.history_len);
        if view != self.view {
            self.view = view;
            self.redraw();
        }
    }

    /// Back to the live screen, following new output.
    fn follow(&mut self) {
        if self.view != 0 || self.frozen {
            self.view = 0;
            self.frozen = false;
            self.redraw();
        }
    }

    fn serial_out(&self, s: &str) {
        crate::test::capture(s.as_bytes());
        if self.serial {
            serial_str(s);
        }
    }

    fn draw_boot_band(&self, rgb: u32) {
        if self.boot_band && let Some(s) = &self.screen {
            for y in 0..MARGIN {
                s.put_row(0, y, s.width, |_| s.pixel(rgb));
            }
            self.show(0, MARGIN);
        }
    }

    /// Make rows that were just drawn reach the screen, where the picture may still be in the
    /// CPU's cache (`arch::show_pixels`).
    fn show(&self, y: usize, rows: usize) {
        if let Some(s) = &self.screen {
            let rows = rows.min(s.height.saturating_sub(y));
            arch::show_pixels(s.addr.wrapping_add(y * s.pitch), rows * s.pitch);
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

    fn fill_screen(&self, rgb: u32) {
        let Some(s) = &self.screen else { return };
        for y in 0..s.height {
            s.put_row(0, y, s.width, |_| s.pixel(rgb));
        }
        self.show(0, s.height);
    }

    /// The cell of the live screen was written. Before there is a grid it is drawn at once.
    fn draw(&self, col: usize, row: usize, cell: Cell) {
        if self.grid.is_null() {
            self.draw_at(col, row, cell);
            self.show(MARGIN + row * self.cell_h, self.cell_h);
        }
    }

    fn draw_at(&self, col: usize, row: usize, cell: Cell) {
        let Some(s) = &self.screen else { return };
        // While a program owns the screen nothing would be seen, and `resume` draws it all again:
        // do not work out every pixel of each line that is logged meanwhile.
        if PAUSED.load(core::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let cell = if cell == UNKNOWN { BLANK } else { cell };
        let x0 = MARGIN + col * self.cell_w;
        let y0 = MARGIN + row * self.cell_h;
        let glyph = font::glyph(cell.ch());
        let fg = cell.color().rgb();
        let (paper, ink) = (s.pixel(BACKGROUND), s.pixel(fg));
        for y in 0..self.cell_h {
            let (left, ink_of) = glyph.row(y);
            // Left of `left` the difference wraps to an index far outside the row.
            s.put_row(x0, y0 + y, self.cell_w, |x| match ink_of.get(x.wrapping_sub(left)) {
                None | Some(&0) => paper,
                Some(&u8::MAX) => ink,
                Some(&i) => s.pixel(blend(BACKGROUND, fg, i)),
            });
        }
    }

    /// Before there is a grid; afterwards [`Console::present`] moves the cursor.
    fn draw_cursor(&self, visible: bool) {
        if !self.grid.is_null() || self.cy >= self.rows || self.cx >= self.cols {
            return;
        }
        if visible {
            self.paint_cursor(self.cx, self.cy);
        } else {
            self.draw(self.cx, self.cy, BLANK);
        }
    }

    fn paint_cursor(&self, col: usize, row: usize) {
        let Some(s) = &self.screen else { return };
        let x0 = MARGIN + col * self.cell_w;
        let y0 = MARGIN + row * self.cell_h + self.cell_h - 3;
        for y in y0..y0 + 2 {
            s.put_row(x0, y, self.cell_w, |_| s.pixel(Color::Bright.rgb()));
        }
        self.show(y0, 2);
    }

    /// Draw the cells of the live screen that the screen does not show yet, and the cursor.
    fn present(&mut self) {
        let cells = self.cols * self.rows;
        if self.screen.is_none() || self.view != 0 || self.shown.len() != cells || self.grid.is_null()
            || PAUSED.load(core::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let cursor = (self.cx < self.cols && self.cy < self.rows).then_some(self.cy * self.cols + self.cx);
        let mut cursor_shown = cursor == self.cursor_at;
        if !cursor_shown && let Some(old) = self.cursor_at.and_then(|at| self.shown.get_mut(at)) {
            *old = STALE;
        }
        for row in 0..self.rows {
            let at = row * self.cols;
            // SAFETY: grid points to cols * rows cells (enable_grid) that only `self` reaches.
            let new = unsafe { core::slice::from_raw_parts(self.grid.add(at), self.cols) };
            if self.shown[at..at + self.cols] == *new {
                continue;
            }
            for (col, &cell) in new.iter().enumerate() {
                if self.shown[at + col] != cell {
                    self.draw_at(col, row, cell);
                    // After it is drawn: a panic in the middle draws it again.
                    self.shown[at + col] = cell;
                    cursor_shown &= cursor != Some(at + col);
                }
            }
            self.show(MARGIN + row * self.cell_h, self.cell_h);
        }
        if !cursor_shown && cursor.is_some() {
            self.paint_cursor(self.cx, self.cy);
        }
        self.cursor_at = cursor;
    }

    /// Draw the whole view: the grid, or history and grid when scrolled
    /// back (after a program owned the screen, or the view moved).
    fn redraw(&mut self) {
        if PAUSED.load(core::sync::atomic::Ordering::Relaxed) {
            return;
        }
        self.fill_screen(BACKGROUND);
        for row in 0..self.rows {
            for col in 0..self.cols {
                let cell = self.view_cell(col, row);
                if cell != BLANK {
                    self.draw_at(col, row, cell);
                }
            }
        }
        if self.view != 0 || self.frozen {
            self.draw_view_banner();
        }
        if let Some(s) = &self.screen {
            self.show(0, s.height);
        }
        self.shown.fill(BLANK);
        self.cursor_at = None;
        if self.view == 0 && !self.grid.is_null() && self.shown.len() == self.cols * self.rows {
            // SAFETY: as in `present`.
            self.shown.copy_from_slice(unsafe { core::slice::from_raw_parts(self.grid, self.cols * self.rows) });
            self.present();
        }
    }

    /// Say on the top row, right-aligned, that this is not the live screen
    /// and how to get back.
    fn draw_view_banner(&self) {
        let text = if self.frozen { " Paused: Pause/Scroll Lock or any key resumes " } else { " History: PgUp/PgDn, any key returns " };
        let len = text.chars().count().min(self.cols);
        for (i, ch) in text.chars().take(len).enumerate() {
            self.draw_at(self.cols - len + i, 0, Cell::new(ch, Color::Yellow));
        }
    }

    pub fn clear(&mut self) {
        self.view = 0;
        self.frozen = false;
        if !self.grid.is_null() {
            // SAFETY: som i `cell`.
            unsafe { core::slice::from_raw_parts_mut(self.grid, self.cols * self.rows).fill(BLANK) };
        }
        self.cx = 0;
        self.cy = 0;
        self.fill_screen(BACKGROUND);
        if !PAUSED.load(core::sync::atomic::Ordering::Relaxed) {
            self.shown.fill(BLANK);
            self.cursor_at = None;
        }
        self.draw_cursor(true);
        self.present();
        self.serial_out("\x1b[2J\x1b[H");
    }

    pub fn set_color(&mut self, color: Color) {
        self.color = color;
        self.serial_out(color.ansi());
    }

    fn scroll(&mut self) {
        if self.grid.is_null() {
            // Inget rutnät än: börja om uppifrån.
            self.fill_screen(BACKGROUND);
            return;
        }
        if self.frozen {
            // The view stops here, so what was just written must be on it.
            self.present();
        }
        self.push_history();
        if self.view != 0 || self.frozen {
            // Keep showing the same lines: one more line back (at most the
            // whole history; past that the oldest lines are gone and the
            // picture is stale until the view moves).
            self.view = (self.view + 1).min(self.history_len);
        }
        // SAFETY: as in `cell`.
        let cells = unsafe { core::slice::from_raw_parts_mut(self.grid, self.cols * self.rows) };
        cells.copy_within(self.cols.., 0);
        cells[self.cols * (self.rows - 1)..].fill(BLANK);
    }

    /// Before the console's program writes `text`: if a log line has taken
    /// the screen since its last write, its unfinished line comes back
    /// first, on a line of its own.
    pub fn shell_begin(&mut self) {
        self.writing = true;
        if self.line.again {
            if self.cx != 0 {
                self.put_char('\n');
            }
            self.write_line_again();
        } else if !self.line.last && self.cx != 0 {
            // It continues a line someone else began.
            self.line.alone = false;
        }
        self.line.last = true;
    }

    /// After the console's program wrote `text`: keep what follows its last
    /// line break (or clear).
    pub fn shell_end(&mut self, text: &str) {
        let tail = match (text.rfind('\n'), text.rfind("\x1b[2J")) {
            (None, None) => 0,
            (a, b) => {
                self.line.reset();
                a.map_or(0, |i| i + 1).max(b.map_or(0, |i| i + 4))
            }
        };
        let tail = &text.as_bytes()[tail..];
        let l = &mut self.line;
        match l.text.get_mut(l.len..l.len + tail.len()) {
            Some(room) if l.whole => {
                room.copy_from_slice(tail);
                l.len += tail.len();
            }
            _ => l.whole = false,
        }
        // On one row only while the cursor has not wrapped past it.
        if self.cx > self.cols || (self.cx == 0 && self.line.len > 0 && self.visible_width() > 0) {
            self.line.alone = false;
        }
        if core::mem::take(&mut self.line.moved) {
            self.line.whole = false;
            self.line.alone = false;
        }
        self.writing = false;
        self.present();
    }

    /// Before a log writer's text: its own row. Blank the shell's line when
    /// it stands alone on this row (it is written again after the log),
    /// else break the line.
    pub fn log_begin(&mut self) {
        self.writing = true;
        // The cursor can stand before text on its row.
        if self.line.last && (self.cx != 0 || (0..self.cols).any(|col| self.cell(col, self.cy) != BLANK)) {
            if self.line.alone && self.line.whole && self.visible_width() == self.cx {
                self.draw_cursor(false);
                self.blank(self.cy * self.cols..(self.cy + 1) * self.cols);
                self.cx = 0;
                // The serial line is a log, not a screen: the line stays there and
                // is not written again (see `write_line_again`).
                self.serial_out("\r\n");
            } else {
                self.put_char('\n');
            }
            self.line.again = self.line.whole && self.line.len > 0;
        }
        self.line.last = false;
    }

    /// After a log writer's text: once its line has ended, the shell's
    /// unfinished line comes back under it.
    pub fn log_end(&mut self) {
        if self.line.again && self.cx == 0 {
            self.write_line_again();
            self.line.last = true;
        }
        self.writing = false;
        self.present();
    }

    fn write_line_again(&mut self) {
        self.line.again = false;
        let mut text = [0u8; SHELL_LINE];
        let len = self.line.len;
        text[..len].copy_from_slice(&self.line.text[..len]);
        self.color = Color::Normal;
        let serial = core::mem::replace(&mut self.serial, false);
        if let Ok(s) = core::str::from_utf8(&text[..len]) {
            crate::terminal::emit(self, s, true);
        }
        self.serial = serial;
        text.fill(0);
        self.line.alone = true;
    }

    /// The column after the kept line, or `usize::MAX` if it takes more than one row.
    fn visible_width(&self) -> usize {
        let Ok(s) = core::str::from_utf8(&self.line.text[..self.line.len]) else { return usize::MAX };
        let mut w = 0usize;
        let mut chars = s.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\x1b' => {
                    if let Some(e) = crate::terminal::Escape::read(&mut chars) {
                        w = self.target(e.last, e.numbers(), (w, 0)).map_or(w, |to| to.0);
                    }
                }
                '\x08' => w = w.saturating_sub(1),
                '\r' => w = 0,
                '\t' => w += 4 - w % 4,
                c if c.is_control() => {}
                _ => w += 1,
            }
            if w > self.cols {
                return usize::MAX;
            }
        }
        w
    }

    /// Where `ESC [ n1 ; n2 what` puts the cursor, which is at `at`; `None` if it is not honoured. After the
    /// last column it counts as being on it, as on other terminals.
    fn target(&self, what: char, [n1, n2]: [usize; 2], at: (usize, usize)) -> Option<(usize, usize)> {
        let (right, bottom) = (self.cols.checked_sub(1)?, self.rows.checked_sub(1)?);
        let (x, y) = (at.0.min(right), at.1.min(bottom));
        // Counts and places start at 1, and 0 means 1.
        let n = n1.max(1);
        Some(match what {
            'A' => (x, y.saturating_sub(n)),
            'B' => (x, y.saturating_add(n).min(bottom)),
            'C' => (x.saturating_add(n).min(right), y),
            'D' => (x.saturating_sub(n), y),
            'G' => ((n - 1).min(right), y),
            'd' => (x, (n - 1).min(bottom)),
            'H' | 'f' => ((n2.max(1) - 1).min(right), (n - 1).min(bottom)),
            'J' if n1 < 2 => (x, y),
            'K' if n1 <= 2 => (x, y),
            _ => return None,
        })
    }

    /// Move the cursor (`A` up, `B` down, `C` right, `D` left, `G` to a column, `d` to a row, `H` and `f`
    /// to a row and column) or erase (`J` the screen, `K` the row: 0 from the cursor, 1 up to it, 2 all of
    /// it). `ESC [ 2 J` is [`Console::clear`].
    pub fn control(&mut self, what: char, numbers: [usize; 2]) {
        let Some((x, y)) = self.target(what, numbers, (self.cx, self.cy)) else { return };
        self.draw_cursor(false);
        // The kept line can hold what stays on its row.
        self.line.moved |= !matches!(what, 'C' | 'D' | 'G' | 'K');
        (self.cx, self.cy) = (x, y);
        let (row, at) = (y * self.cols, y * self.cols + x);
        match (what, numbers[0]) {
            ('J', 0) => self.blank(at..self.rows * self.cols),
            ('J', _) => self.blank(0..at + 1),
            ('K', 0) => self.blank(at..row + self.cols),
            ('K', 1) => self.blank(row..at + 1),
            ('K', _) => self.blank(row..row + self.cols),
            _ => {}
        }
        self.draw_cursor(true);
        use fmt::Write;
        let [n1, n2] = numbers;
        let _ = match what {
            'H' | 'f' => write!(Serial(self), "\x1b[{n1};{n2}{what}"),
            _ => write!(Serial(self), "\x1b[{n1}{what}"),
        };
    }

    /// Blank cells, counted from the top left one.
    fn blank(&mut self, cells: core::ops::Range<usize>) {
        for i in cells {
            let (col, row) = (i % self.cols, i / self.cols);
            if self.cell(col, row) != BLANK {
                self.set_cell(col, row, BLANK);
                self.draw(col, row, BLANK);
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
                self.serial_out("\r\n");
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
                self.serial_out("\x08 \x08");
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
                self.serial_out(c.encode_utf8(&mut buf));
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

/// Keeps other text off the serial line until it is dropped. `None` if the console does not become free: its owner can be what
/// failed, and then text that is mixed is better than none.
pub fn hold() -> Option<impl Sized> {
    const TRIES: u32 = 1 << 24;
    for _ in 0..TRIES {
        if let Some(console) = CONSOLE.try_lock() {
            return Some(console);
        }
        arch::smp_poll();
        core::hint::spin_loop();
    }
    None
}

/// The serial side of the console alone.
struct Serial<'a>(&'a Console);

impl fmt::Write for Serial<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.serial_out(s);
        Ok(())
    }
}

impl fmt::Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            self.put_char(c);
        }
        // A panic can have come in the middle of another writer's text.
        if !self.writing || crate::panic::in_progress() {
            self.present();
        }
        Ok(())
    }
}

// Not inlined: that would put both calls at every `print!` in the kernel.
#[inline(never)]
pub fn _print(args: fmt::Arguments) {
    // Before the console's lock, so neither is taken inside the other.
    crate::syslog::kernel(args);
    print_unlogged(args);
}

/// `print!` for what must not reach the system log (keys, ADR-0046).
pub fn print_unlogged(args: fmt::Arguments) {
    use fmt::Write;
    let mut c = CONSOLE.lock();
    c.log_begin();
    let _ = c.write_fmt(args);
    c.log_end();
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

/// Self-test: what is drawn cell by cell is the picture that drawing everything gives, on a screen in memory.
#[cfg(feature = "selftest")]
fn picture_is_whole(bytes_pp: usize) -> bool {
    use fmt::Write;
    let (cell_w, cell_h) = (font::WIDTH, font::HEIGHT + LINE_GAP);
    let (cols, rows) = (9, 4);
    let (width, height) = (cols * cell_w + 2 * MARGIN + 3, rows * cell_h + 2 * MARGIN + 5);
    let pitch = (width * bytes_pp).next_multiple_of(4) + 8;
    let mut pixels = alloc::vec![0u32; pitch / 4 * height];
    let mut grid = alloc::vec![BLANK; cols * rows];
    let screen = Screen {
        addr: pixels.as_mut_ptr().cast(), width, height, pitch, bytes_pp, shifts: (16, 8, 0), sizes: (8, 8, 8), size_cm: (0, 0),
    };
    let mut c = Console {
        screen: Some(screen), boot_band: false, cols, rows, cx: 0, cy: 0, color: Color::Normal,
        grid: grid.as_mut_ptr(), shown: alloc::vec![BLANK; cols * rows], cursor_at: None, writing: false, cell_w, cell_h,
        history: alloc::vec::Vec::new(), history_cap: 0, history_max: 5, history_start: 0, history_len: 0,
        view: 0, frozen: false, serial: false, line: ShellLine::new(),
    };
    // SAFETY (both reads): `pixels` lives until the end, and `c` writes to it only in between.
    let addr = pixels.as_ptr();
    let picture = || (0..pitch / 4 * height).map(|i| unsafe { addr.add(i).read_volatile() }).collect::<alloc::vec::Vec<u32>>();
    c.clear();
    let mut same = true;
    let mut distinct = picture();
    for text in [
        "\x1b[92m> \x1b[0mab", "c\x08d", "\n1\n22\n\x1b[91m333\n", "4444\n4444\n4444\n", "a line over two rows",
        "\x1b[A\x1b[2Dx", "\x1b[1;1H\x1b[K", "\x1b[2J", "\n\n\n\n\n\u{e5}\u{263a}",
    ] {
        c.shell_begin();
        crate::terminal::emit(&mut c, text, true);
        c.shell_end(text);
        let drawn = picture();
        c.redraw();
        if drawn == distinct || drawn != picture() {
            crate::test::line(format_args!("console_scrollback picture after {:?}", text));
            same = false;
        }
        distinct = drawn;
    }
    // A frozen view keeps what was written until then, and shows the rest when it lets go.
    c.frozen = true;
    let _ = write!(c, "seen\nunseen");
    let frozen = picture();
    same &= frozen != distinct && c.view == 1;
    c.follow();
    let live = picture();
    c.redraw();
    same &= live != frozen && live == picture();
    // The scroll was one of many in the same text, and the last lines are there.
    let at = c.cell(0, c.cy).ch();
    same && at == 'u'
}

/// Self-test: the scrollback keeps at most its capacity, Page Up/Down move
/// the view within it, output does not move a scrolled-back or frozen view,
/// and following returns to the live screen (on an off-screen console). Then
/// the keys: Page Up/Down, Scroll Lock and Pause (PS/2 sequence and USB
/// entries) are consumed by `input::poll_console`, any other key comes
/// through and returns the view.
#[cfg(feature = "selftest")]
pub fn test_scrollback() -> bool {
    use alloc::string::String;
    use fmt::Write;
    let mut ok = true;
    let mut check = |name: &str, c: bool| {
        if !c {
            crate::test::line(format_args!("console_scrollback {}", name));
            ok = false;
        }
    };
    let (cols, rows) = (4, 3);
    let mut grid = alloc::vec![BLANK; cols * rows];
    let mut c = Console {
        screen: None, boot_band: false, cols, rows, cx: 0, cy: 0, color: Color::Normal,
        grid: grid.as_mut_ptr(), shown: alloc::vec::Vec::new(), cursor_at: None, writing: false, cell_w: 1, cell_h: 1,
        history: alloc::vec::Vec::new(), history_cap: 0, history_max: 5, history_start: 0, history_len: 0,
        view: 0, frozen: false, serial: false, line: ShellLine::new(),
    };
    let line = |c: &Console, row: usize| -> String {
        (0..c.cols).map(|col| c.view_cell(col, row).ch()).collect::<String>().trim_end().into()
    };
    let view = |c: &Console| [line(c, 0), line(c, 1), line(c, 2)];
    for i in 0..10 {
        let _ = writeln!(c, "L{}", i);
    }
    check("bounded", c.history_len == 5 && c.history_cap == 5 && c.history.len() == 5 * cols);
    check("live", view(&c) == ["L8", "L9", ""]);
    c.scroll_view(2);
    check("back_2", c.view == 2 && view(&c) == ["L6", "L7", "L8"]);
    c.scroll_view(100);
    check("oldest", c.view == 5 && line(&c, 0) == "L3");
    c.scroll_view(-4);
    check("forward", c.view == 1 && view(&c) == ["L7", "L8", "L9"]);
    let _ = writeln!(c, "L10");
    check("output_keeps_view", c.view == 2 && view(&c) == ["L7", "L8", "L9"]);
    c.follow();
    check("follow", c.view == 0 && !c.frozen && view(&c) == ["L9", "L10", ""]);
    c.frozen = true;
    let _ = write!(c, "L11\nL12\n");
    check("frozen", c.view == 2 && view(&c) == ["L9", "L10", "L11"]);
    c.scroll_view(-10);
    check("paged_to_live", c.view == 0 && view(&c) == ["L11", "L12", ""]);
    c.clear();
    check("clear", c.view == 0 && !c.frozen && c.history_len == 5);
    drop(c);
    drop(grid);

    // A log line in the middle of the shell's line goes above it, and the
    // shell's line comes back under it (the prompt is never left hidden).
    let (cols, rows) = (12, 4);
    let mut grid = alloc::vec![BLANK; cols * rows];
    let mut c = Console {
        screen: None, boot_band: false, cols, rows, cx: 0, cy: 0, color: Color::Normal,
        grid: grid.as_mut_ptr(), shown: alloc::vec::Vec::new(), cursor_at: None, writing: false, cell_w: 1, cell_h: 1,
        history: alloc::vec::Vec::new(), history_cap: 0, history_max: 5, history_start: 0, history_len: 0,
        view: 0, frozen: false, serial: false, line: ShellLine::new(),
    };
    let rows4 = |c: &Console| [line(c, 0), line(c, 1), line(c, 2), line(c, 3)];
    let shell = |c: &mut Console, text: &str| {
        c.shell_begin();
        crate::terminal::emit(c, text, true);
        c.shell_end(text);
    };
    let log = |c: &mut Console, text: &str| {
        c.log_begin();
        let _ = c.write_str(text);
        c.log_end();
    };
    shell(&mut c, "\x1b[92m> \x1b[0m");
    log(&mut c, "usb\n");
    check("log_above_prompt", rows4(&c) == ["usb", ">", "", ""] && c.cx == 2);
    shell(&mut c, "ab");
    log(&mut c, "disk ");
    log(&mut c, "ok\n");
    check("prompt_follows_log", rows4(&c) == ["usb", "disk ok", "> ab", ""] && c.cx == 4);
    shell(&mut c, "\x08 \x08\n");
    log(&mut c, "late\n");
    check("finished_line_stays", rows4(&c) == ["disk ok", "> a", "late", ""] && c.line.len == 0);

    // The cursor moves for the shell, not for a log writer, and stays on the screen.
    shell(&mut c, "\x1b[2J1\n2\n3\x1b[A\x1b[2Cx\x1b[9B\x1b[99Dy\x1b[1;99Hz\x1b[2;2f-\x1b[3d\x1b[5G+");
    check("moves", rows4(&c) == ["1          z", "2- x", "3   +", "y"] && (c.cx, c.cy) == (5, 2));
    shell(&mut c, "\x1b[0;0H\x1b[99C\x1b[99B\x1b[?25l\x1b[1;2;3;4;5;6;7;8;9A\x1b[7n");
    check("dropped", (c.cx, c.cy) == (11, 3) && line(&c, 3) == "y");
    shell(&mut c, "\x1b[2;2H\x1b[1K\x1b[3;5H\x1b[J");
    check("erases", rows4(&c) == ["1          z", "   x", "3", ""]);
    shell(&mut c, "\x1b[2;9H\x1b[1J\x1b[3H\x1b[2K12345678901\x1b[2D\x1b[K");
    check("erases_before", rows4(&c) == ["", "", "123456789", ""] && c.cx == 9);
    c.log_begin();
    crate::terminal::emit(&mut c, "\x1b[Hlog\x1b[A\n", false);
    c.log_end();
    check("log_cannot_move", rows4(&c) == ["", "123456789", "log", ""]);
    // A line with the cursor in the middle comes back under the log as it was.
    shell(&mut c, "\x1b[2J> abc\x1b[3D");
    log(&mut c, "usb\n");
    check("edited_line_follows_log", rows4(&c) == ["usb", "> abc", "", ""] && (c.cx, c.cy) == (2, 1));
    shell(&mut c, "\x1b[2D");
    log(&mut c, "disk\n");
    check("cursor_first", rows4(&c) == ["usb", "disk", "> abc", ""] && (c.cx, c.cy) == (0, 2));
    drop(c);
    drop(grid);

    check("font", font::same_as_crate());
    check("picture", [3, 4].into_iter().all(picture_is_whole));

    #[cfg(target_arch = "x86_64")]
    {
        use crate::arch::Key;
        use crate::input::{EXTENDED, KEY_RELEASE, poll_console, push_keys};
        check("decode_page_up", crate::arch::decode_key_event(true, 0x49) == Some(Key::PageUp));
        check("decode_page_down", crate::arch::decode_key_event(true, 0x51) == Some(Key::PageDown));
        check("decode_scroll_lock", crate::arch::decode_key_event(false, 0x46) == Some(Key::Freeze));
        check("decode_break", crate::arch::decode_key_event(true, 0x46) == Some(Key::Freeze));
        let pause = [0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5].map(crate::arch::decode_key);
        check("decode_pause", pause == [None, None, Some(Key::Freeze), None, None, None]);
        // The sequence's 0x1D must not leave Ctrl held: a plain `a` follows.
        check("pause_no_ctrl", crate::arch::decode_key(0x1E) == Some(Key::Char('a')) && crate::arch::decode_key(0x9E).is_none());
        let ctrl_d = [0x1D, 0x20, 0xA0, 0x9D].map(crate::arch::decode_key);
        check("decode_ctrl_d", ctrl_d == [None, Some(Key::CtrlD), None, None]);
        let ctrl_a = [0x1D, 0x1E, 0x9E, 0x9D].map(crate::arch::decode_key);
        check("decode_ctrl_a", ctrl_a == [None, Some(Key::Ctrl('a')), None, None]);
        let named = [(true, 0x47), (true, 0x4F), (true, 0x52), (true, 0x53), (false, 1)];
        let named = named.map(|(extended, code)| crate::arch::decode_key_event(extended, code));
        check("decode_named", named == [Key::Home, Key::End, Key::Insert, Key::Delete, Key::Escape].map(Some));
        let page_up = [EXTENDED | 0x49, EXTENDED | 0x49 | KEY_RELEASE];
        let freeze = [0x46, 0x46 | KEY_RELEASE];
        check("page_up_used", push_keys(&page_up) && poll_console().is_none());
        check("freeze_used", push_keys(&freeze) && poll_console().is_none() && view_state().1);
        check("key_returns", push_keys(&[0x1E, 0x1E | KEY_RELEASE]) && poll_console() == Some(Key::Char('a')) && view_state() == (0, false));
        // DOS-206: the keypad follows Num Lock (key 0x45 toggles it), as on
        // Windows and Linux; Shift+Page Up scrolls like plain Page Up.
        let dec = |code| crate::arch::decode_key_event(false, code);
        crate::arch::set_num_lock(false);
        check("keypad_nav", [dec(0x49), dec(0x51), dec(0x48), dec(0x50), dec(0x4B), dec(0x4D), dec(0x47), dec(0x4C)]
            == [Some(Key::PageUp), Some(Key::PageDown), Some(Key::Up), Some(Key::Down), Some(Key::Left), Some(Key::Right), Some(Key::Home), None]);
        check("keypad_page_up_used", push_keys(&[0x49, 0x49 | KEY_RELEASE]) && poll_console().is_none());
        check("num_lock_toggle", dec(0x45).is_none() && dec(0x45 | 0x80).is_none() && crate::arch::num_lock());
        let decimal = if crate::arch::keymap() == crate::arch::Keymap::Se { ',' } else { '.' };
        check("keypad_digits", [dec(0x49), dec(0x52), dec(0x4C), dec(0x53)]
            == [Some(Key::Char('9')), Some(Key::Char('0')), Some(Key::Char('5')), Some(Key::Char(decimal))]);
        check("keypad_operators", [dec(0x37), dec(0x4A), dec(0x4E), crate::arch::decode_key_event(true, 0x35)]
            == [Some(Key::Char('*')), Some(Key::Char('-')), Some(Key::Char('+')), Some(Key::Char('/'))]);
        let shift_page_up = [0x2A, EXTENDED | 0x49, EXTENDED | 0x49 | KEY_RELEASE, 0x2A | KEY_RELEASE];
        check("shift_page_up_used", push_keys(&shift_page_up) && poll_console().is_none());
        check("shift_released", push_keys(&[0x1E, 0x1E | KEY_RELEASE]) && poll_console() == Some(Key::Char('a')));
        // `keytest`: keys are shown, not used to scroll, until it stops.
        crate::input::KEYTEST_QUIET.store(true, core::sync::atomic::Ordering::Relaxed);
        crate::input::set_keytest(5);
        check("keytest_shows_page_up", push_keys(&page_up) && poll_console() == Some(Key::PageUp));
        crate::input::set_keytest(0);
        crate::input::KEYTEST_QUIET.store(false, core::sync::atomic::Ordering::Relaxed);
        check("keytest_off", push_keys(&page_up) && poll_console().is_none());
    }
    // Never leave the real console scrolled back or frozen.
    scroll_key(crate::arch::Key::Enter);
    ok
}
