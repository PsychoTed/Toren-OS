// SPDX-License-Identifier: MIT OR Apache-2.0
//! The panel under the tray's network icon: the Wi-Fi networks in reach, and the password of the one that the user
//! picks. No system calls: those are in `wifi_worker`, drawing is in `wifi_paint`.
//!
//! A trusted surface: the compositor draws it above every window, keeps the keys typed while it is open, and no program
//! can see or cover it. A password is overwritten here as soon as it is passed on, or the panel closes.
#![forbid(unsafe_code)]

use crate::components::{Output, TRUST_MARGIN};
use crate::{placement::Point, rect::Rect, sak::KeyEvent, tray::Wifi};
use toren_keymap::{Key, Keyboard, Layout, Named};

#[allow(dead_code)] // The whole protocol; forgetting is left to the shell.
#[path = "../../wifi-protocol.rs"]
pub mod protocol;
use protocol as wp;

const SECOND: u64 = 1_000_000_000;
/// As the shell's `wifi` (user/shell/src/target/wifi.rs): for a card that is still starting, for a login, and for a look
/// at all channels.
const CARD_NS: u64 = 15 * SECOND;
const JOIN_NS: u64 = 45 * SECOND;
const LOOK_NS: u64 = 15 * SECOND;
/// How often to ask while something is going on, and while only the icon shows it.
const SOON_NS: u64 = SECOND / 4;
const OPEN_NS: u64 = SECOND / 2;
const CLOSED_NS: u64 = 5 * SECOND;

const WIDTH: u32 = 400;
pub const ROW: u32 = 24;
/// The title and the state, above the rows.
pub const HEAD: u32 = 56;
/// A note and the buttons, below them.
const FOOT: u32 = 56;
/// The line above the note that says how the card is protected, when it shows.
pub const WARNING: u32 = 20;
const ROWS: usize = 8;
/// Where the box is on the password's page, below [`HEAD`]. Four rows have room for it.
const KEEP: u32 = 72;
const GAP: u32 = 4;
const BUTTON: u32 = 180;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Name {
    bytes: [u8; wp::NAME_MAX],
    len: usize,
}

impl Name {
    const NONE: Self = Self {
        bytes: [0; wp::NAME_MAX],
        len: 0,
    };

    fn new(name: &[u8]) -> Self {
        let len = name.len().min(wp::NAME_MAX);
        let mut bytes = [0; wp::NAME_MAX];
        bytes[..len].copy_from_slice(&name[..len]);
        Self { bytes, len }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    /// Whoever has the access point chose the name: what the font lacks, draws nothing or is no text becomes `?`.
    pub fn show<'a>(&self, out: &'a mut [u8; wp::NAME_MAX]) -> &'a str {
        let mut len = 0;
        let mut put = |c: char| {
            let c = match c {
                ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{ff}' => c,
                _ => '?',
            };
            // Never longer than what it stands for.
            len += c.encode_utf8(&mut out[len..]).len();
        };
        for part in self.bytes().utf8_chunks() {
            part.valid().chars().for_each(&mut put);
            if !part.invalid().is_empty() {
                put('?');
            }
        }
        core::str::from_utf8(&out[..len]).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    /// This start of Toren has no Wi-Fi.
    Nothing,
    List,
    Password,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Button {
    Search,
    Leave,
    Connect,
    Back,
    /// The box that says if Toren is to remember the network.
    Keep,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Row(usize),
    Button(Button),
    Panel,
    /// The icon, or anywhere else: closes the panel.
    Outside,
}

/// What is known about a network in reach, for its row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Network {
    pub name: Name,
    login: u8,
    /// 0 to 100.
    pub strength: u8,
    known: bool,
    joined: bool,
}

impl Network {
    /// The message ID of what stands at the end of the row.
    pub fn label(&self) -> Option<&'static str> {
        if self.joined {
            Some("wifi-row-joined")
        } else if self.known {
            Some("wifi-row-known")
        } else {
            match self.login {
                wp::PASSWORD_LOGIN => None,
                wp::NO_LOGIN => Some("wifi-row-open"),
                _ => Some("wifi-row-other"),
            }
        }
    }
}

/// What the user wants done next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wish {
    /// `target`, with the password that is typed.
    Join,
    /// `target`, with the password that Toren remembers.
    JoinKnown,
    Leave,
    Remember,
}

/// A login that goes on.
#[derive(Clone, Copy)]
struct Joining {
    since: u64,
}

/// A search that goes on.
#[derive(Clone, Copy)]
struct Looking {
    until: u64,
    card: bool,
}

pub struct Panel {
    /// There is somebody to ask.
    service: bool,
    page: Page,
    open: bool,
    changed: bool,
    /// The last answer about the state; `None` before it, or if nobody answers.
    status: Option<u8>,
    /// The traffic takes a cable.
    cable: bool,
    /// Nothing shields the network card fully.
    exposed: bool,
    broken: bool,
    current: Name,
    known: [u8; wp::LIST_MAX],
    known_len: usize,
    nearby: [u8; wp::NEARBY_MAX],
    nearby_len: usize,
    looking: Option<Looking>,
    joining: Option<Joining>,
    wish: Option<Wish>,
    /// The box beside the password.
    keep: bool,
    /// Whether the disk can keep the password, once the service has said so.
    can_keep: Option<u8>,
    want_can_keep: bool,
    /// To remember as soon as it is joined, however long that takes and whether or not the panel is open.
    to_keep: Option<Name>,
    want_known: bool,
    want_look: bool,
    next_state: u64,
    next_nearby: u64,
    /// The network that the user picked last.
    target: Name,
    password: [u8; wp::PASSWORD_MAX],
    password_len: usize,
    /// A message ID.
    note: Option<&'static str>,
    selected: Option<usize>,
    scroll: usize,
    /// How many rows fit, as last laid out.
    rows: usize,
    pressed: Option<Hit>,
    keyboard: Keyboard,
    /// Keys that went down here: they come up here too, also when the panel is closed by then.
    captured: [u64; 8],
}

impl Panel {
    pub const fn new(service: bool) -> Self {
        Self {
            service,
            page: Page::List,
            open: false,
            changed: false,
            status: None,
            cable: false,
            exposed: false,
            broken: false,
            current: Name::NONE,
            known: [0; wp::LIST_MAX],
            known_len: 0,
            nearby: [0; wp::NEARBY_MAX],
            nearby_len: 0,
            looking: None,
            joining: None,
            wish: None,
            keep: true,
            can_keep: None,
            want_can_keep: false,
            to_keep: None,
            want_known: false,
            want_look: false,
            next_state: 0,
            next_nearby: 0,
            target: Name::NONE,
            password: [0; wp::PASSWORD_MAX],
            password_len: 0,
            note: None,
            selected: None,
            scroll: 0,
            rows: ROWS,
            pressed: None,
            keyboard: Keyboard::new(Layout::Us),
            captured: [0; 8],
        }
    }

    // What shows ------------------------------------------------------

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether something that shows changed since the last call.
    #[cfg(target_os = "none")]
    pub fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn target(&self) -> &Name {
        &self.target
    }

    /// How many characters are typed. They are all ASCII.
    pub fn typed(&self) -> usize {
        self.password_len
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    #[cfg(target_os = "none")]
    pub fn pressed(&self) -> Option<Hit> {
        self.pressed
    }

    /// For the icon.
    pub fn sign(&self) -> Wifi {
        match self.status {
            Some(wp::JOINED) => Wifi::Joined,
            _ if self.joining.is_some() => Wifi::Joining,
            Some(wp::JOINING) => Wifi::Joining,
            // Nobody has asked for the card yet, or there is none.
            None | Some(wp::NO_CARD | wp::WAITING) => Wifi::Unknown,
            Some(_) => Wifi::Off,
        }
    }

    /// The line under the title: a message ID, and the network it is about.
    pub fn state(&self) -> (&'static str, Option<&Name>) {
        let current = Some(&self.current).filter(|name| name.len != 0);
        let busy = self.looking.is_some() || self.want_look;
        if self.page == Page::Nothing {
            return ("wifi-no-service", None);
        }
        if self.broken {
            return ("wifi-broken", None);
        }
        match self.status {
            Some(wp::JOINED) => ("wifi-joined", current),
            _ if self.joining.is_some() => ("wifi-joining", Some(&self.target)),
            Some(wp::JOINING | wp::WAITING) if current.is_some() => ("wifi-joining", current),
            None | Some(wp::JOINING | wp::WAITING) => ("wifi-starting", None),
            Some(wp::NO_CARD) if busy => ("wifi-starting", None),
            Some(wp::NO_CARD) => ("wifi-no-card", None),
            Some(wp::LOST) => ("wifi-lost", None),
            Some(_) => ("wifi-idle", None),
        }
    }

    /// Below the rows: the note, the buttons and perhaps a warning.
    pub fn foot(&self) -> u32 {
        FOOT + if self.exposed { WARNING } else { 0 }
    }

    /// The line above the note.
    pub fn warning(&self) -> Option<&'static str> {
        self.exposed.then_some("wifi-less-protected")
    }

    /// The line under the rows.
    pub fn note(&self) -> Option<&'static str> {
        match self.page {
            Page::Password if self.keyboard.caps_lock() => Some("trusted-unlock-caps"),
            Page::List if self.looking.is_some() || self.want_look => Some("wifi-searching"),
            Page::List if self.cable => self.note.or(Some("wifi-cable")),
            Page::Password => self.note.or(self.keep_note()),
            _ => self.note,
        }
    }

    /// What the user has to know before they choose if the network is remembered.
    fn keep_note(&self) -> Option<&'static str> {
        match self.can_keep? {
            wp::POSSIBLE_PLAIN if self.keep => Some("wifi-readable"),
            wp::POSSIBLE | wp::POSSIBLE_PLAIN => None,
            why => Some(not_kept(why)),
        }
    }

    /// `None`: there is no box, because the password cannot be kept.
    pub fn keeps(&self) -> Option<bool> {
        let can = matches!(
            self.can_keep,
            None | Some(wp::POSSIBLE | wp::POSSIBLE_PLAIN)
        );
        can.then_some(self.keep)
    }

    fn list(&self) -> &[u8] {
        &self.nearby[..self.nearby_len]
    }

    /// The networks in reach, the strongest first.
    pub fn networks(&self) -> impl Iterator<Item = Network> {
        wp::networks(self.list()).map(|(name, login, strength)| Network {
            name: Name::new(name),
            login,
            strength: strength.min(100),
            known: self.is_known(name),
            joined: self.status == Some(wp::JOINED) && self.current.bytes() == name,
        })
    }

    /// The rows that show, with their number and place.
    pub fn rows(&self, panel: Rect) -> impl Iterator<Item = (usize, Rect, Network)> {
        let Rect(x, y, width, _) = panel;
        let count = if self.page == Page::List {
            self.rows
        } else {
            0
        };
        let networks = self.networks().enumerate().skip(self.scroll).take(count);
        networks.zip(0..).map(move |((number, network), row)| {
            let place = Rect(x + 8, y + HEAD + row * ROW, width - 16, ROW);
            (number, place, network)
        })
    }

    /// More networks than rows.
    #[cfg(target_os = "none")]
    pub fn overflows(&self) -> bool {
        self.page == Page::List && self.networks().count() > self.rows
    }

    /// Where the view of the list is, in thousandths: its start and its length.
    #[cfg(target_os = "none")]
    pub fn view(&self) -> (u32, u32) {
        let count = self.networks().count().max(1);
        let part = |n: usize| (n * 1000 / count) as u32;
        (part(self.scroll), part(self.rows.min(count)))
    }

    /// The buttons that show, with their message IDs.
    pub fn buttons(
        &self,
        panel: Rect,
    ) -> impl Iterator<Item = (Rect, Button, &'static str)> + use<> {
        let leave = matches!(
            self.status,
            Some(wp::JOINED | wp::JOINING | wp::WAITING | wp::NOT_FOUND)
        ) && self.current.len != 0;
        let buttons = match self.page {
            Page::Nothing => [None, None, None],
            Page::List => [
                Some((Button::Search, "wifi-search")),
                leave.then_some((Button::Leave, "wifi-leave")),
                None,
            ],
            Page::Password => [
                Some((Button::Connect, "wifi-connect")),
                Some((Button::Back, "wifi-back")),
                self.keeps().map(|_| (Button::Keep, "wifi-keep")),
            ],
        };
        let Rect(x, y, width, height) = panel;
        let button = BUTTON.min(width.saturating_sub(24) / 2);
        let low = y + height - 32;
        let places = [
            Rect(x + 8, low, button, 24),
            Rect(x + width - 8 - button, low, button, 24),
            Rect(x + 8, y + HEAD + KEEP, width - 16, 20),
        ];
        buttons
            .into_iter()
            .zip(places)
            .filter_map(|(b, place)| b.map(|(b, label)| (place, b, label)))
    }

    /// Where the panel is, if it is open: at the icon's tray, on the side with more room.
    pub fn place(&mut self, tray: Rect, output: Output) -> Option<Rect> {
        if !self.open {
            return None;
        }
        let Rect(x, y, width, height) = tray;
        let below = output.height.saturating_sub(y + height + 2 * GAP);
        let above = y.saturating_sub(TRUST_MARGIN + GAP);
        let room = below.max(above);
        self.rows = ((room.saturating_sub(HEAD + self.foot()) / ROW) as usize).clamp(4, ROWS);
        let panel_height = (HEAD + self.foot() + self.rows as u32 * ROW).min(output.height);
        let panel_width = WIDTH.min(output.width);
        let left = (x + width)
            .saturating_sub(panel_width)
            .min(output.width - panel_width);
        let top = if below >= above {
            y + height + GAP
        } else {
            y.saturating_sub(GAP + panel_height)
        };
        let top = top.min(output.height - panel_height);
        self.keep_in_view();
        Some(Rect(left, top, panel_width, panel_height))
    }

    fn keep_in_view(&mut self) {
        let count = self.networks().count();
        self.scroll = self.scroll.min(count.saturating_sub(self.rows));
    }

    // The user --------------------------------------------------------

    /// The user clicked the icon. `keyboard` knows which keys are down and the locks.
    pub fn open(&mut self, keyboard: Keyboard, layout: Layout, now: u64) {
        self.keyboard = keyboard;
        self.keyboard.set_layout(layout);
        self.open = true;
        self.changed = true;
        self.pressed = None;
        self.note = None;
        self.scroll = 0;
        self.selected = None;
        if !self.service {
            self.page = Page::Nothing;
            return;
        }
        self.show(Page::List);
        self.want_known = true;
        self.next_state = now;
        self.search();
    }

    /// Nothing typed is left. A login that was begun goes on.
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.changed = true;
            self.pressed = None;
            // Without the panel nobody sees the list.
            self.looking = None;
            self.want_look = false;
            if self.wish != Some(Wish::Join) {
                self.wipe();
            }
        }
    }

    /// The secure attention view opens: the keys that are down come up there.
    pub fn interrupt(&mut self) {
        self.close();
        self.captured = [0; 8];
    }

    fn show(&mut self, page: Page) {
        if self.page != page {
            self.pressed = None;
        }
        self.wipe();
        self.page = page;
        self.want_can_keep = page == Page::Password;
        self.changed = true;
    }

    fn wipe(&mut self) {
        wipe(&mut self.password);
        self.password_len = 0;
    }

    fn search(&mut self) {
        if self.looking.is_none() {
            self.want_look = true;
            self.changed = true;
        }
    }

    fn is_known(&self, name: &[u8]) -> bool {
        let mut rest = &self.known[..self.known_len];
        while let Some((&length, more)) = rest.split_first() {
            let Some((known, more)) = more.split_at_checked(length.into()) else {
                return false;
            };
            if known == name {
                return true;
            }
            rest = more;
        }
        false
    }

    fn pick(&mut self, number: usize) {
        let Some(network) = self.networks().nth(number) else {
            return;
        };
        self.selected = Some(number);
        self.changed = true;
        self.note = None;
        if network.joined {
            return;
        }
        // The one picked before has its turn no more.
        self.wish = self.wish.filter(|wish| *wish == Wish::Remember);
        self.target = network.name;
        self.keep = true;
        self.can_keep = None;
        if network.known {
            self.joining = None;
            self.wish = Some(Wish::JoinKnown);
        } else {
            match network.login {
                wp::PASSWORD_LOGIN => self.show(Page::Password),
                wp::NO_LOGIN => {
                    self.wipe();
                    self.joining = None;
                    self.wish = Some(Wish::Join);
                }
                _ => self.note = Some("wifi-other"),
            }
        }
    }

    fn act(&mut self, button: Button) {
        self.changed = true;
        self.note = None;
        match button {
            Button::Search => self.search(),
            Button::Leave => {
                self.joining = None;
                self.wish = Some(Wish::Leave);
            }
            Button::Connect if self.password_len < wp::PASSWORD_MIN => {
                self.note = Some("wifi-short");
            }
            // The page goes when the password is on its way.
            Button::Connect => {
                self.joining = None;
                self.wish = Some(Wish::Join);
            }
            Button::Back => {
                self.wish = None;
                self.show(Page::List);
            }
            Button::Keep => self.keep = !self.keep,
        }
    }

    pub fn hit(&self, panel: Rect, Point(x, y): Point) -> Hit {
        let at = |rect: Rect| rect.intersect(Rect(x, y, 1, 1)).is_some();
        if !at(panel) {
            return Hit::Outside;
        }
        if let Some((_, button, _)) = self.buttons(panel).find(|&(rect, ..)| at(rect)) {
            return Hit::Button(button);
        }
        let row = self.rows(panel).find(|&(_, rect, _)| at(rect));
        row.map_or(Hit::Panel, |(number, ..)| Hit::Row(number))
    }

    /// The left button. `false`: it is not for the panel.
    pub fn button(&mut self, down: bool, panel: Option<Rect>, at: Point) -> bool {
        let Some(panel) = panel.filter(|_| self.open) else {
            return !down && self.pressed.take().is_some();
        };
        let hit = self.hit(panel, at);
        if down {
            self.pressed = Some(hit);
            self.changed = true;
            return true;
        }
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        self.changed = true;
        if pressed == hit {
            match hit {
                Hit::Outside => self.close(),
                Hit::Row(number) => self.pick(number),
                Hit::Button(button) => self.act(button),
                Hit::Panel => {}
            }
        }
        true
    }

    /// `false`: the pointer is not over the panel.
    pub fn wheel(&mut self, steps: i32, panel: Option<Rect>, at: Point) -> bool {
        let Some(panel) = panel.filter(|_| self.open) else {
            return false;
        };
        if self.hit(panel, at) == Hit::Outside {
            return false;
        }
        // Up is positive, as for the menu.
        let rows = steps.unsigned_abs() as usize * 3;
        let old = self.scroll;
        self.scroll = if steps > 0 {
            self.scroll.saturating_sub(rows)
        } else {
            self.scroll.saturating_add(rows)
        };
        self.keep_in_view();
        self.changed |= self.scroll != old;
        true
    }

    /// `false`: the key is not for the panel.
    pub fn key(&mut self, event: KeyEvent) -> bool {
        let bit = 1u64 << (event.scancode % 64);
        let caps = self.keyboard.caps_lock();
        let key = self
            .open
            .then(|| self.keyboard.key(event.scancode, event.pressed))
            .flatten();
        let Some(word) = self.captured.get_mut(usize::from(event.scancode) / 64) else {
            return self.open;
        };
        let held = *word & bit != 0;
        if !event.pressed {
            *word &= !bit;
            return held;
        }
        if !self.open {
            // It repeats after the panel closed.
            return held;
        }
        *word |= bit;
        self.changed |= caps != self.keyboard.caps_lock();
        let Some(key) = key else { return true };
        // Holding Enter must not answer the next page too.
        let fresh = !held;
        match (key.key, self.page) {
            (Key::Named(Named::Escape), Page::List | Page::Nothing) if fresh => self.close(),
            (Key::Named(Named::Escape), Page::Password) if fresh => self.act(Button::Back),
            (Key::Named(Named::Enter), Page::List) if fresh => {
                if let Some(number) = self.selected {
                    self.pick(number);
                }
            }
            (Key::Named(Named::Enter), Page::Password) if fresh => self.act(Button::Connect),
            (Key::Named(Named::Tab), Page::Password) => {
                if fresh && self.keeps().is_some() {
                    self.keep = !self.keep;
                }
            }
            (Key::Named(Named::ArrowDown), Page::List) => self.step(true),
            (Key::Named(Named::ArrowUp), Page::List) => self.step(false),
            (Key::Named(Named::Backspace), Page::Password) => {
                if let Some(last) = self.password_len.checked_sub(1) {
                    self.password[last] = 0;
                    self.password_len = last;
                    self.changed = true;
                }
            }
            (_, Page::Password) if self.wish.is_none() => {
                if let Some(text) = key.text {
                    self.add(text);
                }
            }
            _ => {}
        }
        true
    }

    fn step(&mut self, down: bool) {
        let count = self.networks().count();
        let Some(last) = count.checked_sub(1) else {
            return;
        };
        let selected = match (self.selected, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(number), true) => (number + 1).min(last),
            (Some(number), false) => number.saturating_sub(1).min(last),
        };
        self.selected = Some(selected);
        self.scroll = self
            .scroll
            .min(selected)
            .max((selected + 1).saturating_sub(self.rows));
        self.changed = true;
    }

    fn add(&mut self, text: char) {
        self.changed = true;
        // Enter comes as text too.
        if text.is_control() {
            return;
        }
        if !(' '..='~').contains(&text) || self.password_len == wp::PASSWORD_MAX {
            self.note = Some("wifi-short");
            return;
        }
        self.note = None;
        self.password[self.password_len] = text as u8;
        self.password_len += 1;
    }

    // The service -------------------------------------------------------

    /// The next request, if it is time for one: its operation and how much of `out` belongs to it. The caller wipes
    /// `out`, which may hold the password, and gives the answer to [`Self::answered`] before it asks again.
    pub fn next(&mut self, now: u64, out: &mut [u8; wp::JOIN_MAX]) -> Option<(u32, usize)> {
        if !self.service {
            return None;
        }
        if let Some(wish) = self.wish.take() {
            if wish != Wish::Remember {
                self.to_keep = None;
            }
            let mut name = |name: &Name| {
                out[..name.len].copy_from_slice(name.bytes());
                name.len
            };
            match wish {
                Wish::JoinKnown => return Some((wp::JOIN_KNOWN, name(&self.target))),
                Wish::Join | Wish::Leave => {
                    let leave = wish == Wish::Leave;
                    let name = if leave { &[] } else { self.target.bytes() };
                    let password = &self.password[..if leave { 0 } else { self.password_len }];
                    let keep = !password.is_empty() && self.keeps() == Some(true);
                    let length = wp::encode(name, false, password, out);
                    if self.page == Page::Password {
                        self.show(Page::List);
                    }
                    self.wipe();
                    if let Some(length) = length {
                        self.joining = (!leave).then_some(Joining { since: now });
                        self.to_keep = keep.then_some(self.target);
                        return Some((wp::JOIN, length));
                    }
                    self.note = Some("wifi-short");
                }
                Wish::Remember => {
                    out[0] = 1;
                    return Some((wp::REMEMBER, 1));
                }
            }
        }
        if core::mem::take(&mut self.want_can_keep) {
            let name = self.target.bytes();
            out[..name.len()].copy_from_slice(name);
            return Some((wp::CAN_REMEMBER, name.len()));
        }
        if core::mem::take(&mut self.want_known) {
            return Some((wp::LIST, 0));
        }
        if core::mem::take(&mut self.want_look) {
            // The time to look starts when there is a card.
            let until = now.saturating_add(CARD_NS);
            self.looking = Some(Looking { until, card: false });
            self.next_nearby = now;
            return Some((wp::LOOK, 0));
        }
        if now >= self.next_state {
            return Some((wp::STATE, 0));
        }
        if self.looking.is_some() && now >= self.next_nearby {
            return Some((wp::NEARBY, 0));
        }
        None
    }

    /// When [`Self::next`] has something, unless the user acts before.
    pub fn deadline(&self) -> Option<u64> {
        if !self.service {
            return None;
        }
        if self.wish.is_some() || self.want_can_keep || self.want_known || self.want_look {
            return Some(0);
        }
        let nearby = self.looking.map(|_| self.next_nearby);
        Some(nearby.map_or(self.next_state, |at| at.min(self.next_state)))
    }

    /// `None`: the call failed.
    pub fn answered(&mut self, op: u32, answer: Option<&[u8]>, now: u64) {
        match (op, answer) {
            (wp::STATE, _) => self.state_answered(answer, now),
            (wp::LIST, _) => {
                // The disk may be locked: then none is known.
                let names = answer.unwrap_or(&[]);
                self.known_len = names.len().min(wp::LIST_MAX);
                self.known[..self.known_len].copy_from_slice(&names[..self.known_len]);
                self.changed = true;
            }
            (wp::NEARBY, Some(list)) => self.nearby_answered(list, now),
            (wp::NEARBY | wp::LOOK, None) => {
                self.looking = None;
                self.note = Some("wifi-broken");
                self.changed = true;
            }
            (wp::JOIN_KNOWN, Some(&[wp::KEPT])) => {
                self.joining = Some(Joining { since: now });
                self.next_state = now;
                self.changed = true;
            }
            (wp::JOIN_KNOWN, Some(_)) => {
                // It was forgotten meanwhile, or the disk does not answer.
                self.want_known = true;
                self.ask_password(None);
            }
            (wp::JOIN, Some(_)) => {
                self.next_state = now;
                self.changed = true;
            }
            (wp::JOIN | wp::JOIN_KNOWN, None) => {
                self.joining = None;
                self.note = Some("wifi-broken");
                self.changed = true;
            }
            (wp::REMEMBER, _) => self.remember_answered(answer),
            (wp::CAN_REMEMBER, _) => {
                self.can_keep = Some(one(answer));
                self.changed = true;
            }
            _ => {}
        }
    }

    fn state_answered(&mut self, answer: Option<&[u8]>, now: u64) {
        let seen = |panel: &Self| {
            let state = (panel.status, panel.cable, panel.exposed, panel.broken);
            (state, panel.current, panel.sign())
        };
        let old = seen(self);
        match answer.and_then(<[u8]>::split_first) {
            Some((&status, name)) if name.len() <= wp::NAME_MAX => {
                self.status = Some(status & !(wp::CABLE | wp::EXPOSED));
                self.exposed = status & wp::EXPOSED != 0;
                self.cable = status & wp::CABLE != 0;
                self.current = Name::new(name);
                self.broken = false;
            }
            _ => {
                self.status = None;
                self.cable = false;
                self.current = Name::NONE;
                self.broken = true;
                self.joining = None;
            }
        }
        if let (Some(joining), Some(status)) = (self.joining, self.status) {
            self.follow_login(joining, status, now);
        }
        match self.status {
            Some(wp::JOINED)
                if self.wish.is_none() && self.to_keep.is_some_and(|name| name == self.current) =>
            {
                self.to_keep = None;
                self.wish = Some(Wish::Remember);
            }
            // The password is gone.
            Some(wp::WRONG_PASSWORD | wp::BAD_REQUEST | wp::LOST) => self.to_keep = None,
            _ => {}
        }
        let soon = self.joining.is_some() || self.status == Some(wp::JOINING);
        let wait = match (self.open, soon) {
            (_, true) => SOON_NS,
            (true, false) => OPEN_NS,
            (false, false) => CLOSED_NS,
        };
        self.next_state = now.saturating_add(wait);
        self.changed |= old != seen(self);
    }

    fn follow_login(&mut self, joining: Joining, status: u8, now: u64) {
        let limit = match status {
            wp::NO_CARD => CARD_NS,
            wp::WAITING | wp::JOINING => JOIN_NS,
            _ => 0,
        };
        if now < joining.since.saturating_add(limit) {
            return;
        }
        self.joining = None;
        self.changed = true;
        match status {
            wp::JOINED => {}
            wp::WRONG_PASSWORD => self.ask_password(Some("wifi-wrong")),
            wp::NOT_FOUND => self.note = Some("wifi-not-found"),
            wp::WAITING | wp::JOINING => self.note = Some("wifi-slow"),
            wp::BAD_REQUEST => self.note = Some("wifi-short"),
            // The state says the rest.
            _ => {}
        }
    }

    fn ask_password(&mut self, note: Option<&'static str>) {
        // Not over another network that the user is typing a password for.
        if self.open && self.page == Page::List {
            self.show(Page::Password);
        }
        self.note = note;
        self.changed = true;
    }

    fn nearby_answered(&mut self, list: &[u8], now: u64) {
        let Some(looking) = &mut self.looking else {
            return;
        };
        if list.is_empty() {
            let card = !matches!(self.status, None | Some(wp::WAITING | wp::NO_CARD));
            if card && !looking.card {
                looking.card = true;
                looking.until = now.saturating_add(LOOK_NS);
            }
            self.next_nearby = now.saturating_add(SOON_NS);
            if now >= looking.until {
                self.note = looking.card.then_some("wifi-broken");
                self.looking = None;
                self.changed = true;
            }
            return;
        }
        self.looking = None;
        self.changed = true;
        // A press on a row must not pick another network that takes its place.
        if matches!(self.pressed, Some(Hit::Row(_))) {
            self.pressed = Some(Hit::Panel);
        }
        let chosen = self.selected.and_then(|n| self.networks().nth(n));
        let whole = wp::nearby_end(list) == Ok(Some(list.len()));
        self.nearby_len = if whole { list.len() } else { 0 };
        self.nearby[..self.nearby_len].copy_from_slice(&list[..self.nearby_len]);
        self.selected =
            chosen.and_then(|old| self.networks().position(|network| network.name == old.name));
        self.keep_in_view();
        if self.nearby_len <= 1 && self.page == Page::List {
            self.note = Some("wifi-none");
        }
    }

    fn remember_answered(&mut self, answer: Option<&[u8]>) {
        self.changed = true;
        let result = one(answer);
        self.want_known |= result == wp::KEPT;
        // Not under the password of another network.
        if self.page == Page::List {
            self.note = Some(match result {
                wp::KEPT => "wifi-remembered",
                why => not_kept(why),
            });
        }
    }
}

/// The answer to `REMEMBER` or `CAN_REMEMBER`.
fn one(answer: Option<&[u8]>) -> u8 {
    match answer {
        Some(&[result]) => result,
        _ => wp::NOT_SAVED,
    }
}

/// Why a network is not remembered, as a message ID.
fn not_kept(why: u8) -> &'static str {
    match why {
        wp::NO_DISK => "wifi-no-disk",
        wp::FULL => "wifi-full",
        _ => "wifi-not-saved",
    }
}

/// Writes zeros that the compiler may not leave out.
pub fn wipe(bytes: &mut [u8]) {
    bytes.fill(0);
    core::hint::black_box(bytes);
}

#[cfg(test)]
#[path = "wifi_tests.rs"]
mod tests;
