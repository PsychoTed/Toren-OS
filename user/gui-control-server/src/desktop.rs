// SPDX-License-Identifier: MIT OR Apache-2.0

pub const TOP: u8 = 1;
pub const DOCK: u8 = 2;
pub const MENU: u8 = 4;
pub const TITLE: u8 = 16;

#[cfg(target_os = "none")]
use toren_settings::Zone;

/// The start button and the dock are low: larger corners would make pills of them.
#[cfg(target_os = "none")]
const MOST_ROUND: u32 = 8;

const SECOND: u64 = 1_000_000_000;

/// Only the time in the user's own zone (`zoned`): then nobody has to be told whose it is.
fn clock_label(seconds: Option<u64>, zoned: bool) -> [u8; 12] {
    let Some(seconds) = seconds.filter(|&seconds| seconds < 86_400) else {
        return *if zoned {
            b"  --:--:--  "
        } else {
            b"--:--:-- RTC"
        };
    };
    fn digits(value: u64) -> [u8; 2] {
        [b'0' + (value / 10) as u8, b'0' + (value % 10) as u8]
    }
    let [h1, h2] = digits(seconds / 3600);
    let [m1, m2] = digits((seconds / 60) % 60);
    let [s1, s2] = digits(seconds % 60);
    if zoned {
        [b' ', b' ', h1, h2, b':', m1, m2, b':', s1, s2, b' ', b' ']
    } else {
        [h1, h2, b':', m1, m2, b':', s1, s2, b' ', b'R', b'T', b'C']
    }
}

fn next_tick(now: u64) -> u64 {
    let second = now / SECOND;
    // The syscall reserves u64::MAX for its other deadline representation.
    (second + 1).saturating_mul(SECOND).min(u64::MAX - 1)
}

/// Height of every desktop component (ADR-0031 section 1).
#[cfg(target_os = "none")]
const ROW: u32 = 24;
/// Space between components in the default row, and from the edges.
#[cfg(target_os = "none")]
const GAP: u32 = 8;
/// "hh:mm:ss RTC" in the 7-pixel monospace raster, plus 6 px on each side.
#[cfg(target_os = "none")]
const CLOCK_WIDTH: u32 = 6 + 12 * 7 + 6;
/// Each half has room for "CPU 100%": eight glyphs, at most 7.5 logical pixels
/// wide (15 pixels at 200% scale).
#[cfg(target_os = "none")]
const USAGE_WIDTH: u32 = 2 * (8 + 8 * 8 + 2);

#[cfg(target_os = "none")]
mod native {
    use super::{CLOCK_WIDTH, GAP, ROW, SECOND, USAGE_WIDTH};
    use super::{Zone, clock_label, next_tick, read_clock};
    use crate::app_chip;
    use crate::autohide::{self, AutoHide, Edge};
    use crate::components::{Component, Output, Release, TRUST_MARGIN};
    use crate::desktop_settings::{Layout, Writer};
    use crate::display::Display;
    use crate::dock::{self, Change, Entries, Entry};
    use crate::installed::{Icon, List};
    use crate::launcher::Menu;
    use crate::placement::{Placement as Windows, Point};
    use crate::rect::Rect;
    use crate::slots::{NoRoom, Slots};
    use crate::tray;
    use crate::usage::Usage;
    use libtoren::Error;
    use toren_gui_proto::installed::Name;
    use toren_settings::{AutoHide as Mode, Component as Id, Look};

    // Every colour comes from the selected theme (ADR-0028 section 5).
    use crate::theme::palette;

    /// Draw order, bottom to top; a press goes to the topmost.
    const ORDER: [Id; 5] = [Id::Tray, Id::Usage, Id::Clock, Id::Dock, Id::AppsButton];

    /// What a click on a component asks for.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Click {
        Dock(Entry),
        /// The processor and memory numbers.
        Usage,
        /// A tray icon with a panel.
        Tray(tray::Item),
        /// The padlock with the name of the app that has the focus, in this window.
        Permissions(usize),
    }

    /// The app that [`Desktop::sync_chip`] shows.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ChipApp {
        /// Toren's own, in `APPS`.
        Own(usize),
        /// An installed one, by its name.
        Installed(Name),
    }

    pub struct Desktop {
        height: u32,
        width: u32,
        #[cfg(feature = "bundled-wallpaper")]
        wallpaper: crate::wallpaper_cache::Cache,
        clock_second: Option<u64>,
        retrying_clock: bool,
        label: [u8; 12],
        usage: Usage,
        /// Indexed by `Id as usize`.
        components: [Component; 5],
        clock_look: Look,
        writer: Option<Writer>,
        pinned: bool,
        /// The app of each window, in `APPS`.
        pub dock_apps: Slots<Option<usize>>,
        /// Installed apps' own icons, for their windows.
        pub dock_pictures: Slots<Option<u8>>,
        /// The installed program of each window, by its place in the menu's list.
        pub dock_installed: Slots<Option<u16>>,
        entries: Entries,
        /// The window with the focus, as last drawn in the dock.
        dock_focus: Option<usize>,
        dock_drawn: Rect,
        dock_press: Option<Option<Entry>>,
        /// The same for the right button.
        dock_right_press: Option<Entry>,
        /// For `Managed::trace_dock`: the entries are others than it has said.
        #[cfg(feature = "test-menu-trace")]
        pub dock_changed: bool,
        /// The window with the focus and its app, in `APPS`, beside the start
        /// button (`app_chip`).
        chip: Option<(usize, ChipApp)>,
        chip_drawn: Option<Rect>,
        chip_app: Option<ChipApp>,
        /// The window whose padlock a press is on.
        chip_press: Option<usize>,
        usage_press: bool,
        /// A press on the network icon.
        tray_press: Option<tray::Item>,
        /// The user has the system unlocked: the tray says so.
        unlocked: bool,
        wifi: tray::Wifi,
        sound: tray::Sound,
        autohide: AutoHide,
        /// Edges whose components are hidden now (issue #491), a bit per
        /// [`Edge`].
        hidden: u8,
    }

    impl Desktop {
        /// `pinned` enables the launcher's saved shortcuts.
        pub fn new(
            display: &Display,
            source: Option<libtoren::Handle>,
            pinned: bool,
        ) -> Result<Self, Error> {
            let output = display.output();
            // The wallpaper is decoded at the panel's physical size.
            #[cfg(feature = "bundled-wallpaper")]
            let physical = display.physical_output();
            // The installed ones are not known yet.
            let pins = dock::Pinned {
                own: if pinned {
                    crate::theme::dock_pins()
                } else {
                    toren_settings::Pins::EMPTY
                },
                installed: &[],
            };
            let none = dock::Windows {
                apps: &[],
                pictures: &[],
                installed: &[],
                order: &[],
            };
            let mut entries = Entries::default();
            entries.make_room(0)?;
            entries.update(pins, none, |_| false, |_| false, output.width);
            let mut desktop = Self {
                height: output.height,
                width: output.width,
                #[cfg(feature = "bundled-wallpaper")]
                wallpaper: Default::default(),
                clock_second: None,
                retrying_clock: false,
                label: clock_label(None, false),
                usage: Usage::new(),
                components: [
                    Component::new(Point(CLOCK_WIDTH, ROW), false),
                    Component::new(Point(Menu::BUTTON.2, ROW), true),
                    Component::new(Point(tray::width(), ROW), true),
                    Component::new(Point(USAGE_WIDTH, ROW), true),
                    Component::new(Point(entries.width(), dock::HEIGHT), true),
                ],
                clock_look: Look::Panel,
                writer: None,
                pinned,
                dock_apps: Slots::new(),
                dock_pictures: Slots::new(),
                dock_installed: Slots::new(),
                entries,
                dock_focus: None,
                dock_drawn: Rect(0, 0, 0, 0),
                dock_press: None,
                dock_right_press: None,
                #[cfg(feature = "test-menu-trace")]
                dock_changed: true,
                chip: None,
                chip_drawn: None,
                chip_app: None,
                chip_press: None,
                usage_press: false,
                tray_press: None,
                unlocked: false,
                wifi: tray::Wifi::default(),
                sound: tray::Sound::default(),
                autohide: AutoHide::new(Mode::Off),
                hidden: 0,
            };
            desktop.dock_drawn = desktop.rect(Id::Dock);
            if let Some(handle) = source {
                #[cfg(feature = "bundled-wallpaper")]
                if desktop
                    .wallpaper
                    .load(handle, physical.width, physical.height, physical.height)
                    .is_err()
                {
                    let _ = libtoren::debug_write(
                        "gui-desktop: wallpaper unavailable; using solid background\n",
                    );
                }
                #[cfg(not(feature = "bundled-wallpaper"))]
                let _ = handle.close();
            }
            // Components are drawn once the saved layout is known.
            desktop.paint_background(display)?;
            Ok(desktop)
        }

        pub fn refresh_glass(&mut self) {
            #[cfg(feature = "bundled-wallpaper")]
            self.wallpaper.refresh(crate::theme::style());
        }

        pub fn panel(
            &self,
            display: &Display,
            rect: Rect,
            layer: u8,
            solid: [u8; 3],
        ) -> Result<bool, Error> {
            #[cfg(feature = "bundled-wallpaper")]
            if self.wallpaper.paint_glass(display, rect, layer)? {
                return Ok(true);
            }
            #[cfg(not(feature = "bundled-wallpaper"))]
            let _ = layer;
            let Rect(x, y, w, h) = rect;
            display.fill_rect(x, y, w, h, solid)?;
            Ok(false)
        }

        pub fn start_button(
            &self,
            display: &Display,
            (hover, pressed, open): (bool, bool, bool),
        ) -> Result<(), Error> {
            let Rect(x, y, w, h) = self.apps_rect();
            let p = palette();
            let radius = u32::from(crate::theme::style().corner_radius)
                .min(super::MOST_ROUND)
                .min(h / 2)
                .min(w / 2);
            let edge = if pressed {
                3
            } else if open {
                2
            } else {
                u32::from(hover)
            };
            let light = core::array::from_fn(|i| {
                ((u16::from(p.surface_raised[i]) * 3 + u16::from(p.text_bright[i])) / 4) as u8
            });
            // A one-row span keeps the glass sample anchored to the desktop.
            for row in 0..h {
                let depth = row.min(h - 1 - row);
                let inset = |border: u32| {
                    let r = radius.saturating_sub(border);
                    border + crate::window_style::inset(r, depth - border)
                };
                let outer = inset(0);
                let inner = if depth < edge {
                    w / 2
                } else {
                    inset(edge).max(outer)
                };
                if inner > outer {
                    for left in [outer, w - inner] {
                        display.fill_rect(x + left, y + row, inner - outer, 1, p.accent)?;
                    }
                }
                if inner < w / 2 {
                    let width = w - 2 * inner;
                    if row == 0 {
                        display.fill_rect(x + inner, y, width, 1, light)?;
                    } else {
                        self.panel(
                            display,
                            Rect(x + inner, y + row, width, 1),
                            super::TOP,
                            p.surface_raised,
                        )?;
                    }
                }
            }
            display.start_icon(x + (w - 20) / 2, y + (h - 20) / 2, p.text);
            Ok(())
        }

        pub fn paint_background(&self, display: &Display) -> Result<(), Error> {
            #[cfg(feature = "bundled-wallpaper")]
            if self.wallpaper.paint(display, self.height)? {
                return Ok(());
            }
            display.fill_band(0, self.height as usize, palette().background)
        }

        pub fn load_settings(&mut self, handle: Option<libtoren::Handle>) {
            if let Some(handle) = handle {
                let Layout {
                    placements,
                    clock_look,
                    autohide,
                } = Layout::load(handle);
                self.autohide = AutoHide::new(autohide);
                for (component, placement) in self.components.iter_mut().zip(placements) {
                    component.placement = placement;
                }
                self.clock_look = clock_look;
                self.dock_drawn = self.rect(Id::Dock);
                // Locked or unreadable layouts are shown but never moved.
                self.writer = Layout::writable(handle)
                    .then(|| Writer::start(handle).ok())
                    .flatten();
                // Store a layout from a larger output: the Apps button and
                // clock at the far corners, the dock at the left edge. The
                // next boot must clamp them on screen.
                #[cfg(feature = "test-layout-seed")]
                if let Some(writer) = &self.writer {
                    use toren_settings::{FRACTION, Placement};
                    writer.save(
                        Id::AppsButton,
                        Placement::Free {
                            x: FRACTION,
                            y: FRACTION,
                        },
                    );
                    writer.save(Id::Clock, Placement::Free { x: FRACTION, y: 0 });
                    writer.save(
                        Id::Dock,
                        Placement::Free {
                            x: 0,
                            y: FRACTION / 2,
                        },
                    );
                    writer.save_look(Look::Transparent);
                }
            }
        }

        /// The scale changed, so the output has another logical size. A component on its way
        /// stays where it is. The wallpaper is in physical pixels: only another
        /// resolution changes it.
        pub fn rescale(&mut self, windows: &Windows, installed: &[u16], display: &Display) {
            let _ = self.release(windows.cursor());
            let output = display.output();
            (self.width, self.height) = (output.width, output.height);
            #[cfg(feature = "bundled-wallpaper")]
            {
                let output = display.physical_output();
                self.wallpaper.fit(output.width, output.height);
            }
            self.sync_dock(windows, installed);
            self.dock_drawn = self.rect(Id::Dock);
        }

        pub fn output(&self) -> Output {
            Output {
                width: self.width,
                height: self.height,
            }
        }

        /// Default spots: Apps button top left; usage, tray and clock top
        /// right; the dock centred at the bottom.
        fn default_rect(&self, id: Id) -> Rect {
            let clock = Rect(
                self.width.saturating_sub(GAP + CLOCK_WIDTH),
                TRUST_MARGIN,
                CLOCK_WIDTH,
                ROW,
            );
            let tray = Rect(
                clock.0.saturating_sub(GAP + tray::width()),
                TRUST_MARGIN,
                tray::width(),
                ROW,
            );
            match id {
                Id::Clock => clock,
                Id::Tray => tray,
                Id::Usage => Rect(
                    tray.0.saturating_sub(GAP + USAGE_WIDTH),
                    TRUST_MARGIN,
                    USAGE_WIDTH,
                    ROW,
                ),
                Id::AppsButton => Menu::BUTTON,
                Id::Dock => dock::default_rect(self.width, self.height, self.entries.width()),
            }
        }

        /// `desktop.autohide` (issue #491).
        pub fn autohide(&self) -> Mode {
            self.autohide.mode
        }

        /// Change `desktop.autohide` now and save it when the layout is
        /// writable. A locked layout keeps the saved value: the change
        /// lasts until the desktop starts again.
        pub fn set_autohide(&mut self, mode: Mode) {
            self.autohide = AutoHide::new(mode);
            if let Some(writer) = &self.writer {
                writer.save_autohide(mode);
            }
        }

        fn edge(&self, id: Id) -> Edge {
            Edge::of(self.rect(id), self.output())
        }

        /// Whether a component is drawn and takes presses: auto-hide may
        /// hide its edge.
        pub fn shown(&self, id: Id) -> bool {
            self.hidden & AutoHide::mask(self.edge(id)) == 0
        }

        /// The areas of the top and bottom components, where a revealed
        /// edge stays shown.
        fn bands(&self) -> [Rect; 2] {
            let rects = self.rects();
            let rows = [crate::placement::TOP_ROW, crate::placement::BOTTOM_ROW];
            [0, 1].map(|i| autohide::band(Edge::ALL[i], &rects, self.output(), rows[i]))
        }

        /// The pointer moved: rest on an edge row to reveal its components.
        pub fn autohide_pointer(&mut self, cursor: Point, now: u64) {
            let (output, bands) = (self.output(), self.bands());
            self.autohide.pointer(cursor, output, bands, now);
        }

        /// Recompute which edges hide: `maximized` says whether the top
        /// window is maximized, `menu_open` keeps the Apps button's edge and
        /// `tray_open`, a panel under one of its icons, the tray's.
        /// Returns the rects to repaint when that changed, and when to call
        /// again for a pending reveal.
        pub fn sync_autohide(
            &mut self,
            maximized: bool,
            menu_open: bool,
            tray_open: bool,
            now: u64,
        ) -> (Option<[Rect; 6]>, Option<u64>) {
            self.autohide.tick(now);
            let mut kept = 0;
            if menu_open {
                kept |= AutoHide::mask(self.edge(Id::AppsButton));
            }
            if tray_open {
                kept |= AutoHide::mask(self.edge(Id::Tray));
            }
            for id in ORDER {
                if self.components[id as usize].grabbed() {
                    kept |= AutoHide::mask(self.edge(id));
                }
            }
            let hidden = self.autohide.hidden(maximized, kept);
            let changed = core::mem::replace(&mut self.hidden, hidden) != hidden;
            (changed.then(|| self.rects()), self.autohide.deadline())
        }

        pub fn rect(&self, id: Id) -> Rect {
            self.components[id as usize].rect(self.output(), self.default_rect(id))
        }

        pub fn clock_rect(&self) -> Rect {
            self.rect(Id::Clock)
        }

        pub fn apps_rect(&self) -> Rect {
            self.rect(Id::AppsButton)
        }

        /// Every component's rect, for repainting after a move.
        pub fn rects(&self) -> [Rect; 6] {
            let [a, b, c, d, e] = ORDER.map(|id| self.rect(id));
            [a, b, c, d, e, self.chip_rect().unwrap_or(Rect(0, 0, 0, 0))]
        }

        /// The place beside the start button, when an app has the focus.
        fn chip_rect(&self) -> Option<Rect> {
            let name = self.chip_name()?;
            app_chip::place(self.apps_rect(), self.width, name.as_str())
        }

        fn chip_name(&self) -> Option<Name> {
            let (_, app) = self.chip?;
            match app {
                ChipApp::Own(app) => {
                    Name::clean(crate::i18n::text(crate::apps::APPS.get(app)?.label))
                }
                ChipApp::Installed(name) => Some(name),
            }
        }

        /// The window whose padlock is at `cursor`.
        fn on_chip(&self, cursor: Point) -> Option<usize> {
            let rect = self.chip_rect().filter(|_| self.shown(Id::AppsButton))?;
            rect.intersect(Rect(cursor.0, cursor.1, 1, 1))?;
            self.chip.map(|(slot, _)| slot)
        }

        /// Show the app that has the focus. Every launched app is there but
        /// the terminal (`APPS[0]`), which is part of the system and not
        /// locked in (ADR-0037 section 5). `installed`: the name of the installed app that a
        /// window is of. Returns what to repaint when it changed.
        pub fn sync_chip(
            &mut self,
            windows: &Windows,
            installed: impl Fn(usize) -> Option<Name>,
        ) -> [Option<Rect>; 2] {
            self.chip = windows.dock_focus().and_then(|slot| {
                let app = match self.dock_apps[slot] {
                    Some(app) => (app != 0).then_some(ChipApp::Own(app)),
                    None => installed(slot).map(ChipApp::Installed),
                };
                Some((slot, app?))
            });
            let new = self.chip_rect();
            let old = core::mem::replace(&mut self.chip_drawn, new);
            // Two windows of one app look the same.
            let app = self.chip.map(|(_, app)| app);
            if (old, core::mem::replace(&mut self.chip_app, app)) == (new, app) {
                return [None; 2];
            }
            #[cfg(feature = "test-menu-trace")]
            match (new, self.chip_name()) {
                (Some(Rect(x, y, w, h)), Some(name)) => crate::input::trace_line(format_args!(
                    "gui-permissions: {} {} {}\n",
                    x + w / 2,
                    y + h / 2,
                    name.as_str()
                )),
                _ => crate::input::trace_line(format_args!("gui-permissions: none\n")),
            }
            [old.filter(|_| old != new), new]
        }

        fn paint_chip(&self, display: &Display) -> Result<(), Error> {
            let (Some(rect), Some(name)) = (self.chip_rect(), self.chip_name()) else {
                return Ok(());
            };
            if !self.shown(Id::AppsButton) {
                return Ok(());
            }
            self.status_panel(display, rect)?;
            display.shape(app_chip::icon(rect), crate::vector::PADLOCK, palette().text);
            let Rect(x, y, width, _) = app_chip::name(rect);
            display.desktop_text(x, y, width, name.as_str())
        }

        /// Have room for this many windows.
        pub fn make_room(&mut self, windows: usize) -> Result<(), NoRoom> {
            self.entries.make_room(windows)?;
            self.dock_pictures.make_room(windows)?;
            self.dock_installed.make_room(windows)?;
            self.dock_apps.make_room(windows)
        }

        /// The next window of the group in the dock whose window `front` has the focus.
        pub fn next_of_group(&self, windows: &Windows, front: usize) -> usize {
            let of = dock::Windows {
                apps: &self.dock_apps,
                pictures: &self.dock_pictures,
                installed: &self.dock_installed,
                order: windows.order(),
            };
            of.next(front, |slot| windows.is_listed(slot))
        }

        /// Each entry of the dock, and where to click it.
        #[cfg(feature = "test-menu-trace")]
        pub fn dock_entries(&self) -> impl Iterator<Item = (Entry, Point)> + '_ {
            let Rect(x, y, _, height) = self.rect(Id::Dock);
            let at = move |index| Point(x + self.entries.centre(index), y + height / 2);
            let entries = self.entries.iter().enumerate();
            entries.map(move |(index, entry)| (entry, at(index)))
        }

        /// The other windows of the program that the one in `slot` is of, and that one.
        pub fn alike(&self, windows: &Windows, slot: usize, other: usize) -> bool {
            let of = dock::Windows {
                apps: &self.dock_apps,
                pictures: &self.dock_pictures,
                installed: &self.dock_installed,
                order: windows.order(),
            };
            windows.is_listed(other) && of.alike(slot, other)
        }

        /// The menu has another list of installed programs, which entries name by their places in it.
        pub fn forget_dock_press(&mut self) {
            if let Some(entry) = self.dock_press.as_mut() {
                *entry = None;
            }
            self.dock_right_press = None;
        }

        /// The right button. The entry of the dock that it has clicked, if it has.
        pub fn right_button(&mut self, cursor: Point, down: bool) -> (bool, Option<Entry>) {
            let (entry, _) = self.dock_pointer(cursor);
            if down {
                self.dock_right_press = entry;
                return (entry.is_some(), None);
            }
            let pressed = self.dock_right_press.take();
            (pressed.is_some(), pressed.filter(|_| pressed == entry))
        }

        /// Recompute the dock's entries from the windows, and from what the user has pinned there of the installed programs. Returns the area
        /// to repaint when the dock changed.
        pub fn sync_dock(&mut self, windows: &Windows, installed: &[u16]) -> Option<Rect> {
            // A modal dialog has no entry of its own: it belongs to its
            // parent's (ADR-0037), and never minimizes on its own.
            let listed = |slot| windows.is_listed(slot);
            // Without the menu there are no installed ones.
            let pins = dock::Pinned {
                own: if self.pinned {
                    crate::theme::dock_pins()
                } else {
                    toren_settings::Pins::EMPTY
                },
                installed,
            };
            let of = dock::Windows {
                apps: &self.dock_apps,
                pictures: &self.dock_pictures,
                installed: &self.dock_installed,
                order: windows.order(),
            };
            let minimized = |slot| windows.minimized(slot);
            let change = self.entries.update(pins, of, listed, minimized, self.width);
            let focus = windows.dock_focus();
            let same = core::mem::replace(&mut self.dock_focus, focus) == focus;
            match change {
                Change::None if same => return None,
                // A background launch or a pin edit must not retarget a held press.
                Change::Entries => {
                    self.forget_dock_press();
                    #[cfg(feature = "test-menu-trace")]
                    {
                        self.dock_changed = true;
                    }
                }
                _ => {}
            }
            let entries = &self.entries;
            self.components[Id::Dock as usize].set_size(Point(entries.width(), dock::HEIGHT));
            let old = self.dock_drawn;
            let new = self.rect(Id::Dock);
            self.dock_drawn = new;
            // One rect covering the old and the new extent.
            let left = old.0.min(new.0);
            let top = old.1.min(new.1);
            let right = (old.0 + old.2).max(new.0 + new.2);
            let bottom = (old.1 + old.3).max(new.1 + new.3);
            Some(Rect(left, top, right - left, bottom - top))
        }

        pub fn covers(&self, cursor: Point) -> bool {
            ORDER.into_iter().any(|id| {
                self.shown(id)
                    && self
                        .rect(id)
                        .intersect(Rect(cursor.0, cursor.1, 1, 1))
                        .is_some()
            }) || self.on_chip(cursor).is_some()
        }

        /// The tray icon with a panel that is under the pointer.
        pub fn tray_item(&self, cursor: Point) -> Option<tray::Item> {
            let rect = self.shown(Id::Tray).then(|| self.rect(Id::Tray))?;
            rect.intersect(Rect(cursor.0, cursor.1, 1, 1))?;
            tray::hit(rect.0, cursor.0)
                .filter(|item| matches!(item, tray::Item::Network | tray::Item::Sound))
        }

        /// Start a move. Returns true when the press belongs to a component
        /// other than the Apps button; a press on the Apps button also
        /// reaches the menu, which opens it unless the pointer moves past
        /// the drag threshold.
        pub fn press(&mut self, cursor: Point) -> bool {
            let hit = |rect: Rect| rect.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_some();
            let Some(id) = ORDER
                .into_iter()
                .rev()
                .find(|&id| self.shown(id) && hit(self.rect(id)))
            else {
                self.chip_press = self.on_chip(cursor);
                return self.chip_press.is_some();
            };
            if id == Id::Dock {
                self.dock_press = Some(self.entries.hit(self.rect(Id::Dock), cursor.0));
            }
            self.usage_press = id == Id::Usage;
            self.tray_press = self.tray_item(cursor).filter(|_| id == Id::Tray);
            if self.writer.is_none() {
                // A locked layout still takes clicks, but nothing moves.
                return matches!(id, Id::Dock | Id::Usage) || self.tray_press.is_some();
            }
            let rect = self.rect(id);
            self.components[id as usize].press(cursor, rect);
            id != Id::AppsButton
        }

        /// Returns true once the Apps button has started to move.
        pub fn motion(&mut self, cursor: Point) -> bool {
            let output = self.output();
            for id in ORDER {
                let dock = self.default_rect(id);
                self.components[id as usize].motion(cursor, output, dock);
            }
            self.components[Id::AppsButton as usize].moving()
        }

        /// End a move. Returns whether the release ended a move (it must
        /// not reach the menu or the windows) and what it clicked.
        pub fn release(&mut self, cursor: Point) -> (bool, Option<Click>) {
            let mut consumed = false;
            let mut dock_click = false;
            let press = self.dock_press.take();
            if let Some(slot) = self.chip_press.take() {
                // The focus can have moved to another app since the press.
                let same = self.on_chip(cursor) == Some(slot);
                return (true, same.then_some(Click::Permissions(slot)));
            }
            // A locked layout never grabs a component: every press is a click.
            let mut usage_click = core::mem::take(&mut self.usage_press) && self.writer.is_none();
            let tray_press = self.tray_press.take();
            let mut tray_click = tray_press.filter(|_| self.writer.is_none());
            let dock_rect = self.rect(Id::Dock);
            for id in ORDER {
                match self.components[id as usize].release() {
                    Release::Moved(placement) => {
                        if let Some(writer) = &self.writer {
                            writer.save(id, placement);
                        }
                        consumed = true;
                    }
                    Release::Unchanged => consumed = true,
                    Release::Click if id == Id::Dock => dock_click = true,
                    Release::Click if id == Id::Usage => usage_click = true,
                    Release::Click if id == Id::Tray => {
                        tray_click = tray_press;
                        consumed = true;
                    }
                    Release::Click | Release::Ignored => {}
                }
            }
            // A locked layout never grabs the dock, so every press is a click.
            let dock_click = dock_click || (self.writer.is_none() && press.is_some());
            let inside = |rect: Rect| rect.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_some();
            let mut clicked = None;
            if usage_click {
                consumed = true;
                clicked = inside(self.rect(Id::Usage)).then_some(Click::Usage);
            }
            if let Some(item) = tray_click {
                consumed = true;
                let same = self.tray_item(cursor) == Some(item);
                clicked = same.then_some(Click::Tray(item));
            }
            if let Some(at_press) = press.filter(|_| dock_click) {
                consumed = true;
                // A click is a press and a release on the same entry.
                if inside(dock_rect) && at_press == self.entries.hit(dock_rect, cursor.0) {
                    clicked = at_press.map(Click::Dock);
                }
            }
            (consumed, clicked)
        }

        // A shared profile for three independently positioned panels.
        // Leave the central 16 rows full-width for incremental clock updates.
        fn status_panel(&self, display: &Display, Rect(x, y, w, h): Rect) -> Result<(), Error> {
            let r = u32::from(crate::theme::style().corner_radius).min(6);
            let surface = palette().surface;
            for depth in 0..4 {
                let pad = crate::window_style::inset(r, depth);
                for row in [y + depth, y + h - 1 - depth] {
                    self.panel(
                        display,
                        Rect(x + pad, row, w - 2 * pad, 1),
                        super::TOP,
                        surface,
                    )?;
                }
            }
            self.panel(display, Rect(x, y + 4, w, h - 8), super::TOP, surface)?;
            Ok(())
        }

        /// Tray, usage and clock: drawn by the compositor in every mode.
        pub fn paint_widgets(&self, display: &Display) -> Result<(), Error> {
            self.paint_chip(display)?;
            if self.shown(Id::Tray) {
                let Rect(x, y, w, h) = self.rect(Id::Tray);
                self.status_panel(display, Rect(x, y, w, h))?;
                let p = palette();
                let ink = if toren_settings::meets_contrast(p.text_dim, p.surface, 30) {
                    p.text_dim
                } else {
                    p.text
                };
                #[cfg(feature = "bundled-wallpaper")]
                let ink = self.wallpaper.tray_ink().unwrap_or(ink);
                for (index, item) in tray::ITEMS.iter().enumerate() {
                    if let Some(icon @ Rect(ix, iy, ..)) = tray::rect(index, x, y) {
                        if self.unlocked && matches!(item, tray::Item::Security) {
                            display.shape_icon(ix, iy, &tray::OPEN_LOCK, p.warning);
                            continue;
                        }
                        // Tray icons whose status service does not exist yet (ADR-0031 s3)
                        // are dim and have a question mark.
                        let (ink, mark) = match (item, self.wifi) {
                            (tray::Item::Network, tray::Wifi::Joined) => {
                                (p.text, tray::Wifi::Joined.mark())
                            }
                            (tray::Item::Network, wifi) => (ink, wifi.mark()),
                            (tray::Item::Sound, _) if self.sound == tray::Sound::On => {
                                (p.text, self.sound.mark())
                            }
                            (tray::Item::Sound, _) => (ink, self.sound.mark()),
                            _ => (ink, tray::UNKNOWN),
                        };
                        display.shape_icon(ix, iy, item.shape(), ink);
                        let Rect(bx, by, ..) = tray::unavailable(icon);
                        for &(dx, dy, w, h) in mark {
                            display.fill_rect(bx + dx, by + dy, w, h, ink)?;
                        }
                    }
                }
            }
            if self.shown(Id::Usage) {
                let Rect(x, y, w, h) = self.rect(Id::Usage);
                self.status_panel(display, Rect(x, y, w, h))?;
                let half = w / 2;
                for (left, label) in [x, x + half].into_iter().zip(self.usage.labels()) {
                    display.desktop_text(left + 8, y + 4, half - 8, label)?;
                }
                display.fill_rect(x + w / 2, y + 7, 1, 10, palette().text_dim)?;
            }
            if self.clock_look == Look::Panel && self.shown(Id::Clock) {
                let Rect(x, y, w, h) = self.clock_rect();
                self.status_panel(display, Rect(x, y, w, h))?;
            }
            Ok(())
        }

        /// Whether it is over the dock, which lies above the windows.
        pub fn over_dock(&self, cursor: Point) -> bool {
            let point = Rect(cursor.0, cursor.1, 1, 1);
            self.shown(Id::Dock) && self.rect(Id::Dock).intersect(point).is_some()
        }

        pub fn dock_pointer(&self, cursor: Point) -> (Option<Entry>, bool) {
            let rect = self.rect(Id::Dock);
            let point = Rect(cursor.0, cursor.1, 1, 1);
            if !self.shown(Id::Dock)
                || rect.intersect(point).is_none()
                || (self.shown(Id::AppsButton) && self.apps_rect().intersect(point).is_some())
            {
                return (None, false);
            }
            let hit = self.entries.hit(rect, cursor.0);
            (
                hit,
                hit.is_some() && self.dock_press.is_some_and(|e| e == hit),
            )
        }

        pub fn paint_dock(
            &self,
            display: &Display,
            cursor: Point,
            apps: Option<&List>,
        ) -> Result<(), Error> {
            if !self.shown(Id::Dock) {
                return Ok(());
            }
            let Rect(x, y, w, h) = self.rect(Id::Dock);
            let p = palette();
            let radius = u32::from(crate::theme::style().corner_radius)
                .min(super::MOST_ROUND)
                .min(h / 2)
                .min(w / 2);
            let light = core::array::from_fn(|i| {
                ((u16::from(p.surface_raised[i]) * 3 + u16::from(p.text_bright[i])) / 4) as u8
            });
            let mut glass = false;
            for line in 0..h {
                let pad = crate::window_style::inset(radius, line.min(h - 1 - line));
                if line == 0 {
                    display.fill_rect(x + pad, y, w - 2 * pad, 1, light)?;
                } else {
                    glass = self.panel(
                        display,
                        Rect(x + pad, y + line, w - 2 * pad, 1),
                        super::DOCK,
                        p.surface,
                    )?;
                }
            }
            let (hover, pressed) = self.dock_pointer(cursor);
            let focus = self.dock_focus;
            for (i, entry) in self.entries.iter().enumerate() {
                let centre = x + self.entries.centre(i);
                let (app, active, small) = match entry {
                    Entry::App(index) => (Some(index), false, false),
                    Entry::Installed(_) => (None, false, false),
                    // Of several windows the one in front speaks for all.
                    Entry::Window(slot) | Entry::Group(slot) => (
                        self.dock_apps[slot],
                        focus == Some(slot),
                        self.entries.minimized(slot),
                    ),
                };
                let over = hover == Some(entry);
                if over || (active && !glass) {
                    let fill = if over && pressed {
                        p.background
                    } else if active {
                        p.surface_raised
                    } else {
                        p.surface
                    };
                    let half = self.entries.half_tile();
                    for line in 0..26 {
                        let pad = crate::window_style::inset(
                            radius.min(6).min(half),
                            line.min(25 - line),
                        );
                        display.fill_rect(
                            centre - half + pad,
                            y + 3 + line,
                            2 * (half - pad),
                            1,
                            fill,
                        )?;
                    }
                }
                if active || over {
                    display.fill_rect(
                        centre - 8,
                        y + 2,
                        16,
                        if active { 2 } else { 1 },
                        p.accent,
                    )?;
                }
                let top = y + 5 + u32::from(over && pressed);
                let picture = match entry {
                    Entry::Window(slot) | Entry::Group(slot) => self.dock_pictures[slot],
                    Entry::Installed(index) => match apps.map(|apps| apps.icon(index)) {
                        Some(Icon::At(number)) => Some(number),
                        _ => None,
                    },
                    Entry::App(_) => None,
                };
                match picture {
                    Some(number) => {
                        let picture = crate::installed_worker::picture(number);
                        display.picture(centre - 10, top, 20, picture);
                    }
                    None => {
                        let mask = crate::apps::dock_mask(app);
                        display.mask(centre - 10, top, p.text, mask);
                    }
                }
                if matches!(entry, Entry::Group(_)) {
                    // Three short lines instead of one: there are several.
                    for start in [centre - 8, centre - 2, centre + 4] {
                        display.fill_rect(start, y + 27, 4, 2, p.accent)?;
                    }
                } else if let Entry::Window(_) = entry {
                    if small {
                        for start in [centre - 6, centre + 2] {
                            display.fill_rect(start, y + 27, 4, 2, p.accent)?;
                        }
                    } else {
                        let half = if active { 9 } else { 3 };
                        display.fill_rect(centre - half, y + 27, 2 * half, 2, p.accent)?;
                    }
                }
            }
            Ok(())
        }

        pub fn paint_clock(
            &self,
            display: &Display,
            _scratch: &mut [u8; crate::pixels::BYTES],
        ) -> Result<(), Error> {
            if !self.shown(Id::Clock) {
                return Ok(());
            }
            let text = core::str::from_utf8(&self.label).map_err(|_| Error::InvalidArgument)?;
            let Rect(x, y, width, _) = self.clock_rect();
            if self.clock_look == Look::Transparent {
                // Composed over the background like window titles; the
                // caller repaints the clock's rect underneath first.
                return display.desktop_text(x, y + 4, width, text);
            }
            self.panel(
                display,
                Rect(x, y + 4, width, 16),
                super::TOP,
                palette().surface,
            )?;
            display.desktop_text(x + 6, y + 4, width - 6, text)
        }

        /// Where the numbers come from; without it they stay placeholders.
        pub fn load_usage(&mut self, source: Option<libtoren::Handle>) {
            self.usage.read_from(source);
        }

        /// Whether the user has the system unlocked. Returns what to repaint when that changed.
        pub fn set_unlocked(&mut self, unlocked: bool) -> Option<Rect> {
            let changed = core::mem::replace(&mut self.unlocked, unlocked) != unlocked;
            #[cfg(feature = "test-menu-trace")]
            if changed {
                let state = if unlocked { "open" } else { "locked" };
                crate::input::trace_line(format_args!("gui-tray: system {state}\n"));
            }
            (changed && self.shown(Id::Tray)).then(|| self.rect(Id::Tray))
        }

        /// What the network icon says. Returns what to repaint when that changed.
        pub fn set_wifi(&mut self, wifi: tray::Wifi) -> Option<Rect> {
            let changed = core::mem::replace(&mut self.wifi, wifi) != wifi;
            (changed && self.shown(Id::Tray)).then(|| self.rect(Id::Tray))
        }

        /// The same for the loudspeaker.
        pub fn set_sound(&mut self, sound: tray::Sound) -> Option<Rect> {
            let changed = core::mem::replace(&mut self.sound, sound) != sound;
            (changed && self.shown(Id::Tray)).then(|| self.rect(Id::Tray))
        }

        /// Read the numbers once a second, on the clock's wake. Returns the
        /// rows to repaint when one that can be seen changed.
        pub fn refresh_usage(&mut self, now: u64) -> Option<Rect> {
            let changed = self.usage.refresh(now / SECOND);
            let Rect(x, y, width, _) = self.rect(Id::Usage);
            (changed && self.shown(Id::Usage)).then_some(Rect(x, y + 4, width, 16))
        }

        /// `gui-usage: <x> <y> CPU  12% RAM  34%`: what was drawn, and where to
        /// click it (`apps/check-usage.py`).
        #[cfg(feature = "test-menu-trace")]
        pub fn trace_usage(&self, Rect(x, y, width, height): Rect) {
            let [processor, memory] = self.usage.labels();
            crate::input::trace_line(format_args!(
                "gui-usage: {} {} {processor} {memory}",
                x + width / 4,
                y + height / 2
            ));
        }

        pub fn refresh_clock(&mut self, now: u64) -> (u64, bool) {
            let second = now / SECOND;
            if self.clock_second != Some(second) {
                let zone = toren_settings::local_zone();
                let time = read_clock(zone);
                if time == Err(Error::WouldBlock) && !self.retrying_clock {
                    // A periodic wake can align with the RTC update window.
                    // Retry once outside it without flashing the placeholder.
                    self.retrying_clock = true;
                    return (now.saturating_add(5_000_000).min(u64::MAX - 1), false);
                }
                self.retrying_clock = false;
                self.label = clock_label(time.ok(), zone != Zone::UTC);
                self.clock_second = Some(second);
                return (next_tick(now), true);
            }
            (next_tick(now), false)
        }
    }
}

#[cfg(target_os = "none")]
pub use native::{Click, Desktop};

/// Seconds since midnight to show. Without a zone it is what the computer's own clock shows.
#[cfg(target_os = "none")]
fn read_clock(zone: Zone) -> Result<u64, libtoren::Error> {
    let shown = libtoren::wall_clock_get()?;
    if zone == Zone::UTC {
        return Ok(shown);
    }
    let utc = libtoren::unix_time_ns()? / SECOND;
    let now = zone.clock(shown, utc as i64, crate::theme::local_rtc());
    Ok(now.seconds().rem_euclid(86_400) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats_rtc_and_advances_on_monotonic_second_boundaries() {
        assert_eq!(&clock_label(Some(0), false), b"00:00:00 RTC");
        assert_eq!(&clock_label(Some(3723), false), b"01:02:03 RTC");
        assert_eq!(&clock_label(Some(86_400), false), b"--:--:-- RTC");
        assert_eq!(&clock_label(None, false), b"--:--:-- RTC");
        assert_eq!(&clock_label(Some(3723), true), b"  01:02:03  ");
        assert_eq!(&clock_label(None, true), b"  --:--:--  ");
        assert_eq!(next_tick(SECOND - 1), SECOND);
        assert_eq!(next_tick(SECOND), 2 * SECOND);
        assert_eq!(next_tick(u64::MAX - 2), u64::MAX - 1);
    }
}
