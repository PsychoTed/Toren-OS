// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    components::{Output, TRUST_MARGIN},
    placement::Point,
    rect::Rect,
    sak::KeyEvent,
};

use libtoren::PowerAction;
use toren_gui_proto::installed::{Engine, Kind, WINDOWS, own_id};
use toren_settings::Pins;

use crate::installed::{AppId, Docked, Icon, List};
use crate::menu_tree::{AUTOHIDE_ON, DEFAULT, Row, Target, Tree, TreeAction};
use crate::programs::Program;

const LEFT_SUPER: u16 = 0x15b;
const RIGHT_SUPER: u16 = 0x15c;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;
const DELETE: u16 = 0x153;
const UP: u16 = 0x148;
const DOWN: u16 = 0x150;
const PAGE_UP: u16 = 0x149;
const PAGE_DOWN: u16 = 0x151;
/// The key that does what the right button does.
const MENU_KEY: u16 = 0x15d;
/// Rows of the menu, where the output has room for them. However many programs there are, it keeps its size; they scroll in it.
const ROWS: u32 = 12;
/// Programs in other groups than the newest list says.
const MOVES: usize = 8;
/// Rows one wheel step scrolls the entries.
const WHEEL_ROWS: usize = 3;
/// Width of the scroll bar at the right edge of the entries and its
/// smallest thumb, in logical pixels.
pub const SCROLLBAR_WIDTH: u32 = 4;
const MIN_THUMB: u32 = 12;
/// Width of the left pane (groups) and the right pane (entries).
pub const GROUPS_WIDTH: u32 = 128;
pub const ENTRIES_WIDTH: u32 = 184;
const WIDTH: u32 = GROUPS_WIDTH + ENTRIES_WIDTH;
pub const ROW_HEIGHT: u32 = 24;
const PANEL_GAP: u32 = 4;
use crate::apps::{APPS, App};

/// An app is installed when the ISO has its manifest (ADR-0036).
fn installed(app: &str) -> bool {
    APPS.iter().any(|a| a.id == app)
}

/// The grant to see which programs run (docs/ABI.md, "Session launcher").
/// The build allows it for one app only.
const GRANT_USAGE: u32 = 1 << 7;

/// The app that a click on the bar's processor and memory numbers opens,
/// by launch index: the one that may show the details.
pub fn performance() -> Option<usize> {
    APPS.iter().position(|a| a.grants & GRANT_USAGE != 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Button,
    Group(usize),
    Entry(usize),
    Outside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    Launch {
        index: u32,
        /// The place in the home that Files shows first ("documents"), the
        /// page that Settings shows first ("appearance"),
        /// empty for its own choice.
        place: &'static str,
    },
    Power(PowerAction),
    /// Turn `desktop.autohide` on or off (issue #491).
    ToggleAutoHide,
    /// Open the list of all apps and what each may do (ADR-0037).
    Permissions,
    /// Start the installed Linux program at this place in [`Menu::apps`]. A Windows program runs from now on in what the user chose.
    Installed(usize, Option<Engine>),
    /// Start the program that [`Question::Proton`] was about without Proton.
    WithoutProton,
    /// This program ([`Menu::id_of`]) is in this group from now on. The menu has it there already.
    Move(Program, Kind),
    /// This program is in the dock from now on, or not any more.
    Pin(Program, bool),
    /// Put a shortcut to this program on the desktop.
    Shortcut(Program),
    /// Remove the Windows program at this place in [`Menu::apps`], with its `C:`.
    Remove(usize),
    /// Open the file that it was asked about with the Windows program at this place in [`Menu::apps`].
    OpenWith(usize),
    /// Open it with this one of Toren's own apps, in [`APPS`].
    OpenWithOwn(usize),
}

/// The answers to [`Question::Program`], for a Windows program and for any other, and to [`Question::Proton`].
const WINDOWS_ANSWERS: [&str; 7] = [
    "menu-start-wine",
    "menu-start-proton",
    "menu-move-to",
    PIN,
    SHORTCUT,
    "menu-remove-ask",
    "menu-power-cancel",
];
const PROGRAM_ANSWERS: [&str; 4] = ["menu-move-to", PIN, SHORTCUT, "menu-power-cancel"];
const SHORTCUT: &str = "menu-shortcut";
/// Of a program in the dock the same row takes it away.
pub const PIN: &str = "dock-pin";
pub const UNPIN: &str = "dock-unpin";
const PROTON_ANSWERS: [&str; 3] = ["menu-proton-get", "menu-start-wine", "menu-power-cancel"];

/// What the menu asks before it does it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    Power(PowerAction),
    /// Whether to remove the Windows program at this place in [`Menu::apps`].
    Remove(usize),
    /// What to do with this program.
    Program(Program),
    /// Which group to have it in.
    Move(Program),
    /// Whether to get Proton for a program that draws with Direct3D.
    Proton,
    /// Which app opens a file, and from now on others of its type: a Windows program, or this one of Toren's in [`APPS`].
    Open(Option<usize>),
    /// Which program a new shortcut on the desktop is to.
    Shortcut,
}

impl Question {
    /// The rows that explain it. Then come those for no and for yes.
    fn headings(self) -> usize {
        match self {
            Question::Power(_) => 1,
            Question::Remove(_) => 3,
            Question::Program(_) | Question::Move(_) | Question::Open(_) | Question::Shortcut => 1,
            Question::Proton => 2,
        }
    }

    /// Whether the answers are a list to choose from, and not no and yes.
    fn is_list(self) -> bool {
        matches!(
            self,
            Question::Program(_)
                | Question::Move(_)
                | Question::Proton
                | Question::Open(_)
                | Question::Shortcut
        )
    }
}

/// What one row of the open menu shows, for drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// A question, or what explains it.
    Heading(&'static str),
    Entry {
        label: &'static str,
        selected: bool,
        /// The app is not installed: drawn dimmed.
        missing: bool,
    },
    /// A program, by its own name.
    Program {
        name: &'static str,
        icon: Icon,
        selected: bool,
    },
}

/// A program that the user has moved to another group.
#[derive(Clone, Copy)]
struct Moved {
    id: AppId,
    kind: Kind,
    /// The worker has saved it, so the next list says it.
    is_saved: bool,
}

/// The start menu (ADR-0031 section 2): the Super/click handling and the
/// questions around the pure [`Tree`].
pub struct Menu {
    pub visible: bool,
    pub confirm: Option<Question>,
    /// The answer that Enter gives to a question with a list ([`Question::is_list`]): a row below what explains it.
    answer: usize,
    power: bool,
    held_super: u8,
    super_alone: bool,
    captured_keys: [u64; 8],
    forwarded_keys: [u64; 8],
    pressed: Option<Hit>,
    anchor: Option<Point>,
    pending: Option<(usize, u64)>,
    tree: Tree,
    /// The selected entry's app is not installed: its row says so.
    pub notice: bool,
    /// The first entry row shown when the group has more rows than fit.
    scroll: usize,
    /// The group `scroll` belongs to: another group starts at its top.
    scroll_group: usize,
    /// Keep the selected row in view (keys); a wheel turn clears it, so
    /// the view can leave the selection until the next key.
    follow: bool,
    /// Rows shown at the last [`Menu::fit`]: one Page Up or Page Down.
    page: usize,
    /// `desktop.autohide` is on: the toggle row says so.
    pub autohide: bool,
    /// The installed programs.
    pub apps: &'static List,
    /// Toren's own, the first of [`APPS`].
    own: &'static [App],
    /// Those of Toren's own in the dock, and the installed ones, as they are to be when what the user has chosen is saved.
    pub own_pins: Pins,
    pub docked: Docked,
    /// What the user has moved and `apps` does not say yet.
    moved: [Option<Moved>; MOVES],
    /// The menu has opened: whoever takes this looks which programs are installed now.
    pub opened: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Menu {
    pub fn new(power: bool) -> Self {
        Self::with(Tree::new(DEFAULT, power), power, APPS)
    }

    fn with(tree: Tree, power: bool, own: &'static [App]) -> Self {
        let mut menu = Self {
            visible: false,
            confirm: None,
            answer: 0,
            power,
            held_super: 0,
            super_alone: false,
            captured_keys: [0; 8],
            forwarded_keys: [0; 8],
            pressed: None,
            anchor: None,
            pending: None,
            tree,
            notice: false,
            scroll: 0,
            scroll_group: 0,
            follow: true,
            page: 1,
            autohide: false,
            apps: &List::EMPTY,
            own,
            own_pins: Pins::EMPTY,
            docked: Docked::EMPTY,
            moved: [None; MOVES],
            opened: false,
        };
        menu.arrange(None);
        menu
    }

    /// The Apps (start) button's default spot: top left, in the row of
    /// desktop components (ADR-0031 section 1).
    pub const BUTTON: Rect = Rect(8, TRUST_MARGIN, 40, ROW_HEIGHT);

    /// Toren was started to be installed.
    pub fn set_setup(&mut self) {
        self.tree.set_setup();
    }

    /// Another list of installed programs. Forgets a press, which was on what the menu showed then.
    pub fn set_apps(&mut self, apps: &'static List) {
        let same = |i| (apps.id(i), apps.name(i)) == (self.apps.id(i), self.apps.name(i));
        let is_same = apps.len() == self.apps.len() && (0..apps.len()).all(same);
        // Where the selected program is now. One that is not there any more is nowhere.
        let selected = self.tree.program().and_then(|program| match program {
            Program::Own(_) => Some(program),
            Program::Installed(old) => {
                let new = apps.find(self.apps.id(old))?;
                (apps.id(new) == self.apps.id(old)).then_some(Program::Installed(new))
            }
        });
        self.apps = apps;
        self.docked = apps.docked;
        for moved in &mut self.moved {
            // It was made after that.
            moved.take_if(|moved| moved.is_saved);
        }
        self.arrange(selected);
        if !is_same {
            self.pressed = None;
            match self.confirm {
                // It was about a program in the old list.
                Some(Question::Remove(_) | Question::Program(_) | Question::Move(_)) => {
                    self.confirm = None;
                }
                Some(Question::Open(_) | Question::Shortcut) => (self.answer, self.scroll) = (0, 0),
                _ => {}
            }
            self.cancel_hover();
        }
    }

    /// Put the programs in their groups. The selection goes with this one.
    fn arrange(&mut self, selected: Option<Program>) {
        let (own, apps, moved) = (self.own, self.apps, &self.moved);
        let kind = |program| kind_of(program, apps, moved);
        self.tree
            .set_programs(|programs| programs.arrange(own, apps, kind), selected);
    }

    /// Whether the program is in the dock also when it does not run.
    pub fn is_pinned(&self, program: Program) -> bool {
        match program {
            Program::Own(_) => {
                let id = program.id(self.apps);
                self.own_pins.ids().any(|own| own == id)
            }
            Program::Installed(index) => self.docked.has(index),
        }
    }

    /// What the worker knows the program by.
    pub fn id_of(&self, program: Program) -> AppId {
        AppId::new(own_id(program.id(self.apps)))
    }

    /// Have the program in another group, at once. Every program on the same `C:` goes with it.
    fn move_to(&mut self, program: Program, kind: Kind) -> MenuAction {
        let id = self.id_of(program);
        let moved = Moved {
            id,
            kind,
            is_saved: false,
        };
        let is_free = |own: &&mut Option<Moved>| own.is_none_or(|own| own.id == id);
        match self.moved.iter_mut().find(is_free) {
            Some(place) => *place = Some(moved),
            None => {
                self.moved.rotate_left(1);
                self.moved[MOVES - 1] = Some(moved);
            }
        }
        let selected = self.tree.program();
        // It is not in this group any more, and the one that takes its place is another one.
        self.arrange(selected);
        self.pressed = None;
        self.cancel_hover();
        MenuAction::Move(program, kind)
    }

    /// The worker has saved where the program is, or could not.
    pub fn is_moved(&mut self, id: &AppId, kind: Kind, is_done: bool) {
        let same = |own: &Option<Moved>| own.is_some_and(|own| own.id == *id && own.kind == kind);
        if let Some(place) = self.moved.iter_mut().find(|own| same(own)) {
            match place {
                Some(moved) if is_done => moved.is_saved = true,
                _ => {
                    *place = None;
                    self.pressed = None;
                    self.arrange(self.tree.program());
                }
            }
        }
    }

    /// Rows of the menu, so many that switching groups never changes its size.
    fn rows(&self) -> u32 {
        let entries = self.tree.groups().map(|g| g.rows.len()).max();
        let rows = entries.unwrap_or(0).max(self.tree.group_count());
        ROWS.max(rows as u32)
    }

    /// The menu opens above the button, or below a button that has no room
    /// above it (the docked one at the top), and stays inside the output.
    /// A menu that fits on neither side takes the larger one, cut to whole
    /// rows; its entries then scroll ([`Menu::fit`]).
    pub fn menu_rect(&self, button: Rect, output: Output) -> Rect {
        let rows = ROW_HEIGHT * self.rows();
        let x = button.0.min(output.width.saturating_sub(WIDTH));
        let bottom = button.1.saturating_sub(PANEL_GAP);
        let below = button.1.saturating_add(button.3 + PANEL_GAP);
        let room_below = output.height.saturating_sub(below);
        let fits_above = rows.saturating_add(TRUST_MARGIN) <= bottom;
        if !fits_above && (room_below >= rows || room_below > bottom) {
            return Rect(x, below, WIDTH, whole_rows(rows.min(room_below)));
        }
        let height = whole_rows(rows.min(bottom));
        Rect(x, bottom - height, WIDTH, height)
    }

    /// Entry rows the menu shows on this output.
    fn capacity(&self, button: Rect, output: Output) -> usize {
        (self.menu_rect(button, output).3 / ROW_HEIGHT) as usize
    }

    /// Lines of the right pane: a question or the group's rows.
    fn line_count(&self) -> usize {
        match self.confirm {
            Some(question) => question.headings() + self.answers(question),
            None => self.tree.row_count(),
        }
    }

    /// The rows for the answers to a question.
    fn answers(&self, question: Question) -> usize {
        match question {
            Question::Power(_) | Question::Remove(_) => 2,
            Question::Program(program) => self.program_answers(program).len(),
            Question::Move(_) => Kind::ALL.len(),
            Question::Proton => 3,
            Question::Open(own) => self.apps.openers().count() + usize::from(own.is_some()) + 1,
            Question::Shortcut => self.tree.programs().count() + 1,
        }
    }

    fn program_answers(&self, program: Program) -> &'static [&'static str] {
        match program.id(self.apps).starts_with(WINDOWS) {
            true => &WINDOWS_ANSWERS,
            false => &PROGRAM_ANSWERS,
        }
    }

    /// The groups that the program is not in.
    fn other_kinds(&self, program: Program) -> impl Iterator<Item = Kind> + use<> {
        let own = kind_of(program, self.apps, &self.moved);
        Kind::ALL.into_iter().filter(move |kind| *kind != own)
    }

    /// The row of a program.
    fn line(&self, program: Program, selected: bool) -> Line {
        let apps: &'static List = self.apps;
        Line::Program {
            name: program.name(apps),
            icon: program.icon(apps),
            selected,
        }
    }

    /// Ask which app opens a file. `own`: the one of Toren's for its type, in [`APPS`]. False: there is nothing to choose from.
    pub fn ask_opener(&mut self, own: Option<usize>) -> bool {
        if self.apps.openers().next().is_none() {
            return false;
        }
        self.close();
        self.open();
        // The list is new already.
        self.opened = false;
        self.ask(Question::Open(own));
        true
    }

    /// Ask which program a new shortcut is to.
    pub fn ask_program(&mut self) {
        self.close();
        self.open();
        self.ask(Question::Shortcut);
    }

    /// Ask whether to get Proton for a program that did not start without it.
    pub fn ask_proton(&mut self) {
        self.close();
        self.open();
        self.ask(Question::Proton);
    }

    fn ask(&mut self, question: Question) {
        (self.confirm, self.answer, self.follow) = (Some(question), 0, true);
    }

    /// Whether the open question has a list of answers.
    fn chooses(&self) -> bool {
        self.confirm.is_some_and(Question::is_list)
    }

    /// Whether [`Self::ask_opener`] still waits for an answer.
    pub fn asks_opener(&self) -> bool {
        matches!(self.confirm, Some(Question::Open(_)))
    }

    /// The first line shown when `capacity` lines fit. Of the questions, only
    /// the one with a list of programs is ever longer than the menu.
    pub fn first_line(&self, capacity: usize) -> usize {
        if self.confirm.is_some() && !self.chooses() {
            return 0;
        }
        self.scroll.min(self.line_count().saturating_sub(capacity))
    }

    /// Bring the scroll position in line with the output, the group and,
    /// after a key, the selected row; the server calls it after every key.
    pub fn fit(&mut self, button: Rect, output: Output) {
        let capacity = self.capacity(button, output);
        self.page = capacity.max(1);
        if let Some(question) = self.confirm {
            let row = question.headings() + self.answer;
            if self.chooses() && self.follow && capacity > 0 {
                // From the first answer the question is in view too.
                let top = if self.answer == 0 { 0 } else { row };
                self.scroll = self.scroll.clamp((row + 1).saturating_sub(capacity), top);
            }
            self.scroll = self.first_line(capacity);
            return;
        }
        if self.tree.group() != self.scroll_group {
            self.scroll_group = self.tree.group();
            self.scroll = 0;
        }
        if self.follow
            && capacity > 0
            && let Some(row) = self.tree.row()
        {
            self.scroll = self.scroll.clamp((row + 1).saturating_sub(capacity), row);
        }
        self.scroll = self.first_line(capacity);
    }

    /// A wheel turn over the open menu scrolls its entries (positive steps
    /// scroll up, as `libtoren::pointer_push`). Returns whether the menu
    /// took the turn: it takes every turn while open, so nothing under it
    /// scrolls.
    pub fn wheel(&mut self, steps: i32, cursor: Point, button: Rect, output: Output) -> bool {
        self.cancel_hover();
        if !self.visible {
            return false;
        }
        let menu = self.menu_rect(button, output);
        let is_fixed = self.confirm.is_some() && !self.chooses();
        if is_fixed || menu.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_none() {
            return true;
        }
        let capacity = self.capacity(button, output);
        let rows = (steps.unsigned_abs() as usize).saturating_mul(WHEEL_ROWS);
        let first = self.first_line(capacity);
        self.scroll = if steps > 0 {
            first.saturating_sub(rows)
        } else {
            first.saturating_add(rows)
        };
        self.follow = false;
        self.fit(button, output);
        true
    }

    /// The scroll bar's thumb inside the menu `rect`, when the entries do
    /// not all fit: the visible hint that there is more.
    pub fn scroll_thumb(&self, rect: Rect) -> Option<Rect> {
        let Rect(x, y, _, h) = rect;
        let capacity = (h / ROW_HEIGHT) as usize;
        let total = self.line_count();
        if capacity == 0 || total <= capacity {
            return None;
        }
        let first = self.first_line(capacity);
        let length = ((u64::from(h) * capacity as u64 / total as u64) as u32)
            .max(MIN_THUMB)
            .min(h);
        let travel = u64::from(h - length);
        let top = (travel * first as u64 / (total - capacity) as u64) as u32;
        Some(Rect(
            x + WIDTH - SCROLLBAR_WIDTH - 1,
            y + top,
            SCROLLBAR_WIDTH,
            length,
        ))
    }

    /// Everything drawn in the open menu, to repaint on a change.
    #[cfg_attr(test, allow(dead_code))]
    pub fn state(
        &self,
    ) -> (
        bool,
        Option<Question>,
        usize,
        Option<usize>,
        bool,
        usize,
        Option<Hit>,
    ) {
        (
            self.visible,
            self.confirm,
            self.tree.group(),
            match self.chooses() {
                true => Some(self.answer),
                false => self.tree.row(),
            },
            self.notice,
            self.scroll,
            self.pressed,
        )
    }

    /// Whether a Super key is held, so the server can act on Super chords
    /// that this menu consumed.
    pub fn super_held(&self) -> bool {
        self.held_super != 0
    }

    /// Forget a press that a component move consumed.
    pub fn dismiss(&mut self) {
        self.close();
    }

    /// The groups of the left pane (message IDs) and the selected one.
    #[cfg_attr(test, allow(dead_code))]
    pub fn groups(&self) -> (impl Iterator<Item = &'static str>, usize) {
        (self.tree.groups().map(|g| g.label), self.tree.group_row())
    }

    /// The rows of the right pane.
    pub fn lines(&self) -> impl Iterator<Item = Line> + '_ {
        let opener = match self.confirm {
            Some(Question::Open(own)) => {
                let programs = self.apps.openers().map(Program::Installed);
                Some((programs.chain(own.map(Program::Own)), "menu-open-question"))
            }
            _ => None,
        };
        let opener = opener.map(|(programs, question)| self.program_lines(programs, question));
        let shortcut = (self.confirm == Some(Question::Shortcut))
            .then(|| self.program_lines(self.tree.programs(), "menu-shortcut-question"));
        let choice = self.choice_lines();
        let confirm = self.confirm.and_then(|question| {
            let (first, more, yes) = match question {
                Question::Power(PowerAction::PowerOff) => (
                    Line::Heading("menu-power-off-question"),
                    None,
                    "menu-power-confirm",
                ),
                Question::Power(PowerAction::Restart) => (
                    Line::Heading("menu-power-restart-question"),
                    None,
                    "menu-power-confirm",
                ),
                Question::Remove(app) => (
                    Line::Heading("menu-remove-question"),
                    Some((
                        self.line(Program::Installed(app), false),
                        Line::Heading("menu-remove-files"),
                    )),
                    "menu-remove-confirm",
                ),
                _ => return None,
            };
            let answer = |label, selected| Line::Entry {
                label,
                selected,
                missing: false,
            };
            let more = more
                .into_iter()
                .flat_map(|(program, files)| [program, files]);
            let headings = core::iter::once(first).chain(more);
            Some(headings.chain([answer("menu-power-cancel", false), answer(yes, true)]))
        });
        let tree = self.confirm.is_none().then(|| {
            let selected = self.tree.row();
            (0..self.tree.row_count())
                .filter_map(|i| Some((i, self.tree.row_at(i)?)))
                .map(move |(i, row)| match row {
                    Row::Program(program) => self.line(program, selected == Some(i)),
                    Row::Entry { label, target, .. } => {
                        let missing = target.app().is_some_and(|app| !installed(app));
                        let selected = selected == Some(i);
                        let label = if target == Target::AutoHide && self.autohide {
                            AUTOHIDE_ON
                        } else {
                            label
                        };
                        Line::Entry {
                            label: if selected && self.notice {
                                "menu-not-installed"
                            } else {
                                label
                            },
                            selected,
                            missing,
                        }
                    }
                })
        });
        confirm
            .into_iter()
            .flatten()
            .chain(opener.into_iter().flatten())
            .chain(shortcut.into_iter().flatten())
            .chain(choice.into_iter().flatten())
            .chain(tree.into_iter().flatten())
    }

    /// The rows of [`Question::Program`], [`Question::Move`] and [`Question::Proton`].
    fn choice_lines(&self) -> Option<impl Iterator<Item = Line> + '_> {
        type Rows = ([Option<Line>; 2], &'static [&'static str]);
        let (headings, answers): Rows = match self.confirm? {
            Question::Program(program) => (
                [Some(self.line(program, false)), None],
                self.program_answers(program),
            ),
            Question::Move(program) => ([Some(self.line(program, false)), None], &[]),
            Question::Proton => {
                let texts = ["menu-proton-question", "menu-proton-why"];
                (texts.map(|text| Some(Line::Heading(text))), &PROTON_ANSWERS)
            }
            _ => return None,
        };
        let moved = match self.confirm {
            Some(Question::Move(program)) => Some(self.other_kinds(program)),
            _ => None,
        };
        let moved = moved.map(|kinds| kinds.map(group_label).chain(["menu-power-cancel"]));
        let pinned = match self.confirm {
            Some(Question::Program(program)) => self.is_pinned(program),
            _ => false,
        };
        let answers = answers.iter().map(move |label| match *label {
            PIN if pinned => UNPIN,
            label => label,
        });
        let answers = answers.chain(moved.into_iter().flatten()).enumerate();
        let answers = answers.map(|(at, label)| Line::Entry {
            label,
            selected: at == self.answer,
            missing: false,
        });
        Some(headings.into_iter().flatten().chain(answers))
    }

    /// The rows of [`Question::Open`] and [`Question::Shortcut`]: programs to choose from.
    fn program_lines(
        &self,
        programs: impl Iterator<Item = Program>,
        question: &'static str,
    ) -> impl Iterator<Item = Line> {
        let cancel = Line::Entry {
            label: "menu-power-cancel",
            selected: false,
            missing: false,
        };
        let answers = programs.map(|program| self.line(program, false));
        let answers = answers.chain([cancel]).enumerate();
        let answers = answers.map(|(at, mut line)| {
            if let Line::Program { selected, .. } | Line::Entry { selected, .. } = &mut line {
                *selected = at == self.answer;
            }
            line
        });
        core::iter::once(Line::Heading(question)).chain(answers)
    }

    /// One trace line for a test that walks the menu by keyboard
    /// (`apps/toren_qemu.py` `launch`): `gui-menu: <group> <entry>`, or
    /// `gui-menu: closed`.
    #[cfg(any(test, feature = "test-menu-trace"))]
    pub fn trace(&self, out: &mut [u8; 160]) -> usize {
        let (group, prefix, entry) = self.tree.selection();
        let (prefix, entry) = match self.tree.program() {
            Some(program) => ("app:", program.id(self.apps)),
            None => (prefix, entry),
        };
        let parts: [&str; 5] = if self.visible {
            ["gui-menu: ", group, " ", prefix, entry]
        } else {
            ["gui-menu: closed", "", "", "", ""]
        };
        let mut length = 0;
        for part in parts.iter().chain(&["\n"]) {
            let end = (length + part.len()).min(out.len());
            out[length..end].copy_from_slice(&part.as_bytes()[..end - length]);
            length = end;
        }
        length
    }

    fn open(&mut self) {
        self.visible = true;
        self.opened = true;
        self.notice = false;
        self.scroll = 0;
        self.follow = true;
        self.tree.open(&installed);
        self.scroll_group = self.tree.group();
    }

    fn close(&mut self) {
        self.cancel_hover();
        self.visible = false;
        self.confirm = None;
        self.pressed = None;
        self.notice = false;
    }

    fn act(&mut self, action: Option<TreeAction>) -> Option<MenuAction> {
        self.notice = false;
        match action? {
            TreeAction::Close => self.close(),
            TreeAction::NotInstalled(_) => self.notice = true,
            TreeAction::Open(Target::Power(action)) => {
                self.confirm = Some(Question::Power(action));
            }
            TreeAction::Open(Target::AutoHide) => return Some(MenuAction::ToggleAutoHide),
            TreeAction::Open(
                target @ (Target::App(_) | Target::Settings(_) | Target::Place(_)),
            ) => {
                let app = target.app()?;
                let index = APPS.iter().position(|a| a.id == app)?;
                self.close();
                return Some(MenuAction::Launch {
                    index: index as u32,
                    place: match target {
                        Target::Place(id) | Target::Settings(id) => id,
                        _ => "",
                    },
                });
            }
            TreeAction::Open(Target::Installed(app)) => {
                self.close();
                return Some(MenuAction::Installed(app, None));
            }
            TreeAction::Open(Target::Permissions) => {
                self.close();
                return Some(MenuAction::Permissions);
            }
        }
        None
    }

    /// A choice on the question: after what explains it, the first row cancels and the second confirms.
    fn confirm_row(&mut self, row: usize) -> Option<MenuAction> {
        let question = self.confirm?;
        if let Question::Open(own) = question {
            let answer = row.checked_sub(question.headings())?;
            let program = self.apps.openers().nth(answer).map(MenuAction::OpenWith);
            let own = own.filter(|_| answer + 2 == self.answers(question));
            let action = program.or(own.map(MenuAction::OpenWithOwn));
            // The last one is no. There is nothing behind this question to go back to.
            self.close();
            return action;
        }
        if question == Question::Shortcut {
            let answer = row.checked_sub(question.headings())?;
            let program = self.tree.programs().nth(answer);
            self.close();
            return program.map(MenuAction::Shortcut);
        }
        if question.is_list() {
            let answer = row.checked_sub(question.headings())?;
            return self.choose(question, answer);
        }
        match row.checked_sub(question.headings()) {
            Some(0) => self.confirm = None,
            Some(1) => {
                self.close();
                return Some(match question {
                    Question::Power(action) => MenuAction::Power(action),
                    Question::Remove(app) => MenuAction::Remove(app),
                    _ => return None,
                });
            }
            _ => {}
        }
        None
    }

    /// The answer in this row below the question.
    fn choose(&mut self, question: Question, answer: usize) -> Option<MenuAction> {
        if let Question::Move(program) = question {
            let kind = self.other_kinds(program).nth(answer);
            // The last one is no. Then the menu is as before.
            if kind.is_some() || answer + 1 == self.answers(question) {
                self.confirm = None;
            }
            return kind.map(|kind| self.move_to(program, kind));
        }
        if let Question::Program(program) = question {
            let label = self.program_answers(program).get(answer)?;
            let engine = match *label {
                "menu-start-wine" => Engine::Wine,
                "menu-start-proton" => Engine::Proton,
                "menu-move-to" => {
                    self.ask(Question::Move(program));
                    return None;
                }
                PIN => {
                    self.confirm = None;
                    return Some(MenuAction::Pin(program, !self.is_pinned(program)));
                }
                SHORTCUT => {
                    self.close();
                    return Some(MenuAction::Shortcut(program));
                }
                "menu-remove-ask" => {
                    if let Program::Installed(app) = program {
                        self.confirm = Some(Question::Remove(app));
                    }
                    return None;
                }
                // Back to the program in the menu.
                _ => {
                    self.confirm = None;
                    return None;
                }
            };
            self.close();
            return match program {
                Program::Installed(app) => Some(MenuAction::Installed(app, Some(engine))),
                Program::Own(_) => None,
            };
        }
        let action = match (question, answer) {
            (Question::Proton, 0) => MenuAction::Launch {
                index: crate::apps::installer()? as u32,
                place: "proton",
            },
            (Question::Proton, 1) => MenuAction::WithoutProton,
            (Question::Proton, 2) => {
                self.close();
                return None;
            }
            _ => return None,
        };
        self.close();
        Some(action)
    }

    /// Ask what to do with the program in this row.
    fn ask_about(&mut self, row: usize) {
        if let Some(Row::Program(program)) = self.tree.row_at(row) {
            self.notice = false;
            self.tree.point_row(row);
            self.ask(Question::Program(program));
        }
    }

    /// Ask whether to remove the selected program, if it is a Windows program. The others are removed in the app library.
    fn ask_to_remove(&mut self) {
        if let Some(Program::Installed(app)) = self.tree.program()
            && self.apps.id(app).starts_with(WINDOWS)
        {
            self.notice = false;
            self.ask(Question::Remove(app));
        }
    }

    /// The right button. Whether the menu took it: it takes every press while it is open, so that nothing under it does.
    pub fn right_button(
        &mut self,
        cursor: Point,
        button: Rect,
        output: Output,
        down: bool,
    ) -> bool {
        self.cancel_hover();
        let menu = self.menu_rect(button, output);
        let is_in = menu.intersect(Rect(cursor.0, cursor.1, 1, 1)).is_some();
        if !self.visible {
            return false;
        }
        // The release opens the question, so that no other press answers it.
        if !down
            && is_in
            && cursor.0 >= menu.0 + GROUPS_WIDTH
            && self.confirm.is_none()
            && self.pressed.is_none()
        {
            let row = ((cursor.1 - menu.1) / ROW_HEIGHT) as usize;
            let row = row + self.first_line(self.capacity(button, output));
            self.ask_about(row);
        }
        true
    }

    pub fn key(&mut self, event: KeyEvent) -> (bool, Option<MenuAction>) {
        self.cancel_hover();
        let super_bit = match event.scancode {
            LEFT_SUPER => 1,
            RIGHT_SUPER => 2,
            _ => 0,
        };
        if super_bit != 0 {
            if event.pressed && self.held_super & super_bit == 0 {
                self.super_alone = self.held_super == 0 && self.forwarded_keys == [0; 8];
                self.held_super |= super_bit;
            } else if !event.pressed && self.held_super & super_bit != 0 {
                self.held_super &= !super_bit;
                if self.held_super == 0 && self.super_alone {
                    if self.visible {
                        self.close();
                    } else {
                        self.open();
                    }
                }
            }
            return (true, None);
        }
        let index = usize::from(event.scancode);
        let Some(word) = self.captured_keys.get_mut(index / 64) else {
            return (self.visible, None);
        };
        let bit = 1u64 << (index % 64);
        let forwarded = &mut self.forwarded_keys[index / 64];
        if !event.pressed {
            *forwarded &= !bit;
            let captured = *word & bit != 0;
            *word &= !bit;
            return (captured, None);
        }
        self.super_alone = false;
        if *word & bit != 0 {
            return (true, None);
        }
        if self.held_super != 0 {
            if *forwarded & bit == 0 {
                *word |= bit;
            }
            return (true, None);
        }
        if !self.visible {
            *forwarded |= bit;
            return (false, None);
        }
        if *forwarded & bit != 0 {
            return (true, None);
        }
        *word |= bit;
        let action = match event.scancode {
            ESCAPE => {
                self.close();
                None
            }
            ENTER if let Some(question) = self.confirm.filter(|q| q.is_list()) => {
                self.confirm_row(question.headings() + self.answer)
            }
            UP | DOWN if let Some(question) = self.confirm.filter(|q| q.is_list()) => {
                self.follow = true;
                let last = self.answers(question) - 1;
                self.answer = match event.scancode {
                    UP => self.answer.checked_sub(1).unwrap_or(last),
                    _ if self.answer == last => 0,
                    _ => self.answer + 1,
                };
                None
            }
            ENTER if let Some(question) = self.confirm => self.confirm_row(question.headings() + 1),
            _ if self.confirm.is_some() => None,
            DELETE => {
                self.ask_to_remove();
                None
            }
            MENU_KEY => {
                if let Some(row) = self.tree.row() {
                    self.ask_about(row);
                }
                None
            }
            // P and R: the power shortcuts, still behind the confirmation.
            0x19 if self.power => {
                self.confirm = Some(Question::Power(PowerAction::PowerOff));
                None
            }
            0x13 if self.power => {
                self.confirm = Some(Question::Power(PowerAction::Restart));
                None
            }
            PAGE_UP | PAGE_DOWN => {
                self.follow = true;
                // One row stays in view, as in most lists.
                let rows = self.page.saturating_sub(1).max(1);
                self.tree.page(event.scancode == PAGE_DOWN, rows);
                self.act(None)
            }
            _ => {
                self.follow = true;
                let action = self.tree.key(event, &installed);
                self.act(action)
            }
        };
        (true, action)
    }

    pub fn cancel_hover(&mut self) {
        self.anchor = None;
        self.pending = None;
    }

    pub fn hover_deadline(&self) -> Option<u64> {
        self.pending.map(|(_, at)| at)
    }

    pub fn hover_due(&mut self, now: u64, button: Rect, output: Output) -> bool {
        let Some((group, at)) = self.pending else {
            return false;
        };
        if now < at {
            return false;
        }
        self.cancel_hover();
        if !self.visible || self.confirm.is_some() || self.pressed.is_some() {
            return false;
        }
        self.tree.point_group(group);
        self.notice = false;
        self.fit(button, output);
        true
    }

    /// The triangle runs from the last point in the active group to the
    /// two ends of the entries divider. Cross products avoid division.
    fn toward_entries(Point(ax, ay): Point, Point(x, y): Point, rect: Rect) -> bool {
        let divider = rect.0 + GROUPS_WIDTH;
        if x <= ax || x >= divider {
            return false;
        }
        let dx = i64::from(x - ax);
        let dy = i64::from(y) - i64::from(ay);
        let projected = dy * i64::from(divider - ax);
        let top = i64::from(rect.1) - i64::from(ay);
        top * dx <= projected && projected <= (top + i64::from(rect.3)) * dx
    }

    pub fn motion(&mut self, point: Point, button: Rect, output: Output, now: u64, delay: u64) {
        let rect = self.menu_rect(button, output);
        let is_in = rect.intersect(Rect(point.0, point.1, 1, 1)).is_some();
        if let Some(question) = self.confirm.filter(|q| q.is_list())
            && is_in
            && point.0 >= rect.0 + GROUPS_WIDTH
            && self.pressed.is_none()
        {
            let row = ((point.1 - rect.1) / ROW_HEIGHT) as usize;
            let row = row + self.first_line(self.capacity(button, output));
            if let Some(answer) = row.checked_sub(question.headings())
                && answer < self.answers(question)
            {
                self.answer = answer;
            }
        }
        if !self.visible
            || self.confirm.is_some()
            || self.pressed.is_some()
            || rect.intersect(Rect(point.0, point.1, 1, 1)).is_none()
        {
            self.cancel_hover();
            return;
        }
        let row = ((point.1 - rect.1) / ROW_HEIGHT) as usize;
        if point.0 >= rect.0 + GROUPS_WIDTH {
            self.cancel_hover();
            let index = row + self.first_line(self.capacity(button, output));
            if self.tree.row() != Some(index) && self.tree.row_at(index).is_some() {
                self.notice = false;
                self.tree.point_row(index);
            }
        } else if row == self.tree.group_row() {
            self.pending = None;
            self.anchor = Some(point);
        } else if row >= self.tree.group_count() {
            self.cancel_hover();
        } else {
            let crossing = self
                .anchor
                .is_some_and(|a| Self::toward_entries(a, point, rect));
            // Continued diagonal travel renews the grace period. A stopped
            // pointer still selects the new category after a bounded wait.
            if crossing || self.pending.map(|p| p.0) != Some(row) {
                let wait = if crossing {
                    delay.saturating_mul(2)
                } else {
                    delay
                };
                self.pending = Some((row, now.saturating_add(wait)));
            }
        }
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn pressed(&self) -> Option<Hit> {
        self.pressed
    }

    pub fn button_state(&self, Point(x, y): Point, button: Rect) -> (bool, bool, bool) {
        let over = button.intersect(Rect(x, y, 1, 1)).is_some();
        (
            over,
            over && self.pressed == Some(Hit::Button),
            self.visible,
        )
    }

    pub fn pointer(
        &mut self,
        cursor: Point,
        button: Rect,
        output: Output,
        down: bool,
    ) -> (bool, Option<MenuAction>) {
        self.cancel_hover();
        let result = self.pointer_at(cursor, button, output, down);
        self.fit(button, output);
        result
    }

    fn pointer_at(
        &mut self,
        cursor: Point,
        button: Rect,
        output: Output,
        down: bool,
    ) -> (bool, Option<MenuAction>) {
        let point = Rect(cursor.0, cursor.1, 1, 1);
        let menu = self.menu_rect(button, output);
        let target = if button.intersect(point).is_some() {
            Hit::Button
        } else if self.visible && menu.intersect(point).is_some() {
            let row = ((cursor.1 - menu.1) / ROW_HEIGHT) as usize;
            if cursor.0 < menu.0 + GROUPS_WIDTH {
                Hit::Group(row)
            } else {
                Hit::Entry(row + self.first_line(self.capacity(button, output)))
            }
        } else {
            Hit::Outside
        };
        if down {
            if self.pressed.is_some() {
                return (true, None);
            }
            if self.visible || target == Hit::Button {
                self.pressed = Some(target);
                return (true, None);
            }
        } else if let Some(pressed) = self.pressed.take() {
            if pressed == target {
                match target {
                    Hit::Button if !self.visible => self.open(),
                    Hit::Button | Hit::Outside => self.close(),
                    Hit::Group(group) => {
                        self.confirm = None;
                        self.notice = false;
                        self.tree.point_group(group);
                    }
                    Hit::Entry(row) if self.confirm.is_some() => {
                        return (true, self.confirm_row(row));
                    }
                    Hit::Entry(row) => {
                        let action = self.tree.click_row(row, &installed);
                        return (true, self.act(action));
                    }
                }
            }
            return (true, None);
        }
        (false, None)
    }
}

/// The group of a program: where the user has moved it, or else where its maker wants it.
fn kind_of(program: Program, apps: &List, moved: &[Option<Moved>; MOVES]) -> Kind {
    let id = own_id(program.id(apps));
    let moved = moved.iter().flatten().rfind(|own| own.id.as_str() == id);
    match (moved, program) {
        (Some(moved), _) => moved.kind,
        (None, Program::Installed(index)) => apps.kind(index),
        (None, Program::Own(index)) => {
            let own = apps.own_kind(index);
            own.unwrap_or_else(|| Kind::of(APPS.get(index).and_then(|app| app.category)))
        }
    }
}

fn group_label(kind: Kind) -> &'static str {
    let group = DEFAULT.iter().find(|group| group.programs == Some(kind));
    group.map_or("", |group| group.label)
}

/// A clipped menu height cut to whole rows, so no row is half drawn; a
/// space smaller than one row stays as it is.
fn whole_rows(height: u32) -> u32 {
    if height >= ROW_HEIGHT {
        height - height % ROW_HEIGHT
    } else {
        height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::placement::TASK;

    /// Height of the whole menu, which is the same however many programs there are.
    fn menu_height() -> u32 {
        ROWS * ROW_HEIGHT
    }

    /// The lowest button top with room for the whole menu above it.
    fn lowest_fit() -> u32 {
        TRUST_MARGIN + menu_height() + PANEL_GAP
    }

    /// A panel low enough for the whole default menu to open above its
    /// button.
    fn panel() -> u32 {
        lowest_fit().max(200)
    }

    /// An output tall enough for the whole menu below the docked button.
    fn tall() -> u32 {
        (Menu::BUTTON.1 + ROW_HEIGHT + PANEL_GAP + menu_height()).max(480)
    }

    /// The row of the group with this id in the left pane.
    fn group_row(menu: &Menu, id: &str) -> u32 {
        menu.tree.groups().position(|group| group.id == id).unwrap() as u32
    }

    fn open_group(menu: &mut Menu, id: &str) {
        menu.tree.point_group(group_row(menu, id) as usize);
    }

    /// The row that the selected one has in what the open menu shows.
    fn shown_row(menu: &Menu, button: Rect, output: Output) -> u32 {
        let first = menu.first_line(menu.capacity(button, output));
        (menu.tree.row().unwrap() - first) as u32
    }

    fn output(panel_y: u32) -> Output {
        // The space below a button ends at the bottom of the output.
        Output {
            width: 640,
            height: panel_y,
        }
    }

    /// A button floating near the bottom of the output.
    fn bottom_button(panel_y: u32) -> Rect {
        Rect(TASK, panel_y, TASK - 1, ROW_HEIGHT)
    }

    #[test]
    fn hover_waits_but_clicks_and_keys_do_not() {
        let mut menu = Menu::new(true);
        menu.open();
        let b = Menu::BUTTON;
        let o = output(tall());
        let Rect(x, y, ..) = menu.menu_rect(b, o);
        let first = group_row(&menu, "places");
        let at = |row| Point(x + 12, y + row * ROW_HEIGHT + 12);
        let places = at(first);
        menu.motion(places, b, o, 0, 200);
        assert_eq!(menu.hover_deadline(), Some(200));
        assert!(!menu.hover_due(199, b, o));
        assert_eq!(menu.tree.group_row(), 0);
        assert!(menu.hover_due(200, b, o));
        assert_eq!(menu.tree.group_row() as u32, first);
        let settings = at(first + 1);
        menu.motion(settings, b, o, 210, 200);
        for down in [true, false] {
            menu.pointer(settings, b, o, down);
        }
        assert_eq!(menu.tree.group_row() as u32, first + 1);
        assert_eq!(menu.hover_deadline(), None);
        menu.motion(places, b, o, 220, 200);
        menu.key(KeyEvent {
            scancode: 0x150,
            pressed: true,
        });
        assert_eq!(menu.tree.group_row() as u32, first + 2);
        assert!(!menu.hover_due(500, b, o));
    }

    fn list(ids: &[&str]) -> &'static List {
        let mut list = Box::new(List::EMPTY);
        for id in ids {
            let name =
                toren_gui_proto::installed::Name::clean(id.rsplit(['/', '.']).next().unwrap());
            // As those that say so, and all of Windows.
            let opens = id.starts_with(WINDOWS) || id.ends_with("Editor");
            assert!(list.add(id, &name.unwrap(), opens, [0; 2]));
        }
        list.sort();
        Box::leak(list)
    }

    /// An open menu with these installed programs and none of Toren's.
    fn menu_with(ids: &[&str]) -> Menu {
        let mut menu = Menu::with(Tree::new(DEFAULT, true), true, &[]);
        menu.set_apps(list(ids));
        menu.open();
        menu
    }

    /// The names of the programs that the open menu shows.
    fn programs(menu: &Menu) -> Vec<&'static str> {
        let names = menu.lines().filter_map(|line| match line {
            Line::Program { name, .. } => Some(name),
            _ => None,
        });
        names.collect()
    }

    /// Press and release a key. The server fits the menu after every one.
    fn tap(menu: &mut Menu, scancode: u16) -> Option<MenuAction> {
        let [(_, action), _] =
            [true, false].map(|pressed| menu.key(KeyEvent { scancode, pressed }));
        action
    }

    /// A question about a program that runs in Wine, and one about any other.
    const WINE_ROWS: usize = 1 + WINDOWS_ANSWERS.len();

    #[test]
    fn the_right_button_asks_and_then_a_windows_program_is_removed() {
        let (b, o) = (Menu::BUTTON, output(tall()));
        let mut menu = menu_with(&["windows.npp/a/Notepad++", "org.kde.Zoo"]);
        let Rect(x, y, ..) = menu.menu_rect(b, o);
        let row = |row: u32| Point(x + GROUPS_WIDTH + 4, y + row * ROW_HEIGHT + 8);
        // An app from the library is removed there. The press goes to nobody else.
        for down in [true, false] {
            assert!(menu.right_button(row(1), b, o, down));
        }
        assert_eq!(menu.confirm, Some(Question::Program(Program::Installed(1))));
        assert_eq!((menu.lines().count(), menu.line_count()), (5, 5));
        for down in [true, false] {
            menu.pointer(row(4), b, o, down);
        }
        assert_eq!(menu.confirm, None);
        assert!(menu.right_button(row(0), b, o, true) && menu.confirm.is_none());
        assert!(menu.right_button(row(0), b, o, false));
        assert_eq!(menu.confirm, Some(Question::Program(Program::Installed(0))));
        assert_eq!(
            (menu.lines().count(), menu.line_count()),
            (WINE_ROWS, WINE_ROWS)
        );
        for down in [true, false] {
            assert_eq!(menu.pointer(row(6), b, o, down), (true, None));
        }
        assert_eq!(menu.confirm, Some(Question::Remove(0)));
        let lines: Vec<_> = menu.lines().collect();
        let name = |line| matches!(line, Line::Program { name, .. } if name == "Notepad++");
        assert!(name(lines[1]));
        assert_eq!((lines.len(), menu.line_count()), (5, 5));
        // Neither the explanation nor another right click answers.
        for down in [true, false] {
            assert_eq!(menu.pointer(row(1), b, o, down), (true, None));
            assert!(menu.right_button(row(4), b, o, down));
        }
        for down in [true, false] {
            menu.pointer(row(3), b, o, down);
        }
        assert!(menu.visible && menu.confirm.is_none());
        tap(&mut menu, DELETE);
        menu.pointer(row(4), b, o, true);
        let removed = Some(MenuAction::Remove(0));
        assert_eq!(menu.pointer(row(4), b, o, false), (true, removed));
        assert!(!menu.visible && !menu.right_button(row(0), b, o, true));
    }

    #[test]
    fn the_user_chooses_what_a_windows_program_runs_in() {
        let answer = |ask: &dyn Fn(&mut Menu), downs| {
            let mut menu = menu_with(&["windows.game/a/Game"]);
            ask(&mut menu);
            assert_eq!(menu.lines().count(), menu.line_count());
            for scancode in core::iter::repeat_n(DOWN, downs).chain([ENTER]) {
                for pressed in [true, false] {
                    let (_, action) = menu.key(KeyEvent { scancode, pressed });
                    if action.is_some() {
                        assert!(!menu.visible);
                        return (action, None);
                    }
                }
            }
            (None, menu.confirm)
        };
        let program = |menu: &mut Menu| menu.ask_about(0);
        let start = |engine| (Some(MenuAction::Installed(0, Some(engine))), None);
        assert_eq!(answer(&program, 0), start(Engine::Wine));
        assert_eq!(answer(&program, 1), start(Engine::Proton));
        let to = Question::Move(Program::Installed(0));
        assert_eq!(answer(&program, 2), (None, Some(to)));
        let shortcut = Some(MenuAction::Shortcut(Program::Installed(0)));
        assert_eq!(answer(&program, 4), (shortcut, None));
        assert_eq!(answer(&program, 5), (None, Some(Question::Remove(0))));
        assert_eq!(answer(&program, 6), (None, None));
        let proton = Menu::ask_proton;
        let library = crate::apps::installer().unwrap();
        let get = MenuAction::Launch {
            index: library as u32,
            place: "proton",
        };
        assert_eq!(answer(&proton, 0), (Some(get), None));
        assert_eq!(answer(&proton, 1), (Some(MenuAction::WithoutProton), None));
        assert_eq!(answer(&proton, 2), (None, None));
    }

    #[test]
    fn the_menu_asks_which_app_opens_a_file() {
        let (b, o) = (Menu::BUTTON, output(tall()));
        let press = |scancode| KeyEvent {
            scancode,
            pressed: true,
        };
        let release = |scancode| KeyEvent {
            scancode,
            pressed: false,
        };
        let ids = ["org.kde.zoo.0", "windows.a/A", "windows.b/B"];
        let mut menu = menu_with(&ids);
        let names = |menu: &Menu| {
            let name = |line| match line {
                Line::Heading(text) | Line::Entry { label: text, .. } => String::from(text),
                Line::Program { name, .. } => String::from(name),
            };
            menu.lines().map(name).collect::<Vec<_>>()
        };
        assert!(menu.ask_opener(Some(1)));
        assert!(menu.visible && menu.asks_opener() && !menu.opened);
        let own = crate::i18n::text(APPS[1].label);
        let all = ["menu-open-question", "A", "B", own, "menu-power-cancel"];
        assert_eq!(names(&menu), all);
        assert_eq!(menu.line_count(), all.len());
        // Down past the last one is the first again.
        for (downs, action) in [
            (0, Some(MenuAction::OpenWith(1))),
            (1, Some(MenuAction::OpenWith(2))),
            (2, Some(MenuAction::OpenWithOwn(1))),
            (3, None),
            (4, Some(MenuAction::OpenWith(1))),
        ] {
            assert!(menu.ask_opener(Some(1)));
            for _ in 0..downs {
                menu.key(press(DOWN));
                menu.key(release(DOWN));
            }
            assert_eq!(menu.key(press(ENTER)), (true, action));
            menu.key(release(ENTER));
            assert!(!menu.visible && !menu.asks_opener());
        }
        // Without an app of Toren's, by the mouse. The question itself is no answer.
        let Rect(x, y, ..) = menu.menu_rect(b, o);
        let row = |row: u32| Point(x + GROUPS_WIDTH + 4, y + row * ROW_HEIGHT + 8);
        assert!(menu.ask_opener(None));
        for (at, action) in [(0, None), (2, Some(MenuAction::OpenWith(2)))] {
            menu.motion(row(at), b, o, 0, 0);
            menu.pointer(row(at), b, o, true);
            assert_eq!(menu.pointer(row(at), b, o, false), (true, action));
        }
        assert!(menu.ask_opener(None));
        menu.key(press(ESCAPE));
        assert!(!menu.asks_opener());
        // A Linux app that opens files is among them.
        let mut menu = menu_with(&["windows.a/A", "a.b.Editor"]);
        assert!(menu.ask_opener(None));
        let all = ["menu-open-question", "A", "Editor", "menu-power-cancel"];
        assert_eq!(names(&menu), all);
        // Nothing to choose from: only Toren's apps, or apps that open no files.
        assert!(!menu_with(&["org.kde.Zoo"]).ask_opener(Some(1)));
    }

    #[test]
    fn a_new_shortcut_is_to_any_program() {
        let mut menu = menu_with(&["org.kde.Zoo", "windows.a/A"]);
        menu.ask_program();
        // The list of programs may be old.
        assert!(menu.visible && menu.opened);
        let all: Vec<_> = menu.tree.programs().collect();
        assert!(all.contains(&Program::Installed(0)) && all.contains(&Program::Installed(1)));
        assert_eq!(menu.line_count(), all.len() + 2);
        assert_eq!(menu.lines().count(), menu.line_count());
        tap(&mut menu, DOWN);
        let action = tap(&mut menu, ENTER);
        assert_eq!(action, Some(MenuAction::Shortcut(all[1])));
        assert!(!menu.visible);
        // The last answer is no.
        menu.ask_program();
        tap(&mut menu, UP);
        assert_eq!(tap(&mut menu, ENTER), None);
        assert!(!menu.visible);
    }

    #[test]
    fn a_long_list_of_programs_scrolls_in_the_question() {
        let ids: Vec<_> = (0..60).map(|i| format!("windows.p{i}/P{i:02}")).collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        // On any screen that is lower than the list, however many apps Toren has of its own.
        let (b, o) = (Menu::BUTTON, output(600));
        let mut menu = menu_with(&ids);
        assert!(menu.ask_opener(None));
        menu.fit(b, o);
        assert_eq!(menu.first_line(menu.capacity(b, o)), 0);
        for up in [UP, UP] {
            menu.key(KeyEvent {
                scancode: up,
                pressed: true,
            });
            menu.key(KeyEvent {
                scancode: up,
                pressed: false,
            });
            menu.fit(b, o);
        }
        let first = menu.first_line(menu.capacity(b, o));
        let seen: Vec<_> = menu.lines().skip(first).take(menu.capacity(b, o)).collect();
        let is_chosen = |line: &Line| matches!(line, Line::Program { name, selected: true, .. } if *name == "P59");
        assert!(first > 0 && seen.iter().any(is_chosen));
    }

    #[test]
    fn delete_asks_too_and_a_new_list_takes_the_question_back() {
        let mut menu = menu_with(&["windows.npp/a/Notepad++"]);
        let press = |scancode| KeyEvent {
            scancode,
            pressed: true,
        };
        menu.tree.point_row(0);
        menu.key(press(DELETE));
        assert_eq!(menu.confirm, Some(Question::Remove(0)));
        menu.set_apps(list(&["org.example.Other"]));
        assert_eq!(menu.confirm, None);
        let mut menu = menu_with(&["windows.npp/a/Notepad++"]);
        menu.tree.point_row(0);
        menu.key(press(DELETE));
        assert_eq!(menu.key(press(ENTER)).1, Some(MenuAction::Remove(0)));
    }

    #[test]
    fn diagonal_crossing_preserves_the_list_and_hover_never_activates() {
        let mut menu = Menu::default();
        menu.open();
        let b = Menu::BUTTON;
        let o = output(tall());
        let Rect(x, y, ..) = menu.menu_rect(b, o);
        menu.motion(Point(x + 16, y + 12), b, o, 0, 200);
        menu.motion(Point(x + 80, y + 36), b, o, 10, 200);
        assert_eq!(menu.hover_deadline(), Some(410));
        assert!(!menu.hover_due(211, b, o));
        let row = menu.first_line(menu.capacity(b, o)) + 1;
        menu.motion(
            Point(x + GROUPS_WIDTH + 4, y + ROW_HEIGHT + 8),
            b,
            o,
            220,
            200,
        );
        assert_eq!(menu.tree.row(), Some(row));
        assert!(menu.visible && !menu.hover_due(500, b, o));
        assert_eq!(menu.tree.group_row(), 0);
        menu.motion(Point(x + 16, y + 36), b, o, 501, 200);
        menu.dismiss();
        assert_eq!(menu.hover_deadline(), None);
    }

    #[test]
    fn the_window_that_installs_is_in_the_menu_only_in_that_boot() {
        let index = crate::apps::setup().unwrap();
        let id = crate::apps::APPS[index as usize].id;
        let has = |menu: &mut Menu| {
            (0..menu.tree.group_count()).any(|group| {
                menu.tree.point_group(group);
                let rows = (0..menu.tree.row_count()).filter_map(|row| menu.tree.row_at(row));
                rows.into_iter().any(
                    |row| matches!(row, Row::Entry { target: Target::App(app), .. } if app == id),
                )
            })
        };
        let mut menu = Menu::new(true);
        assert!(!has(&mut menu));
        menu.set_setup();
        assert!(has(&mut menu));
    }

    #[test]
    fn installed_programs_show_by_name_and_start() {
        let mut menu = menu_with(&[]);
        assert!(core::mem::take(&mut menu.opened));
        let (b, o) = (Menu::BUTTON, output(tall()));
        let before = menu.menu_rect(b, o);
        menu.set_apps(list(&["org.example.Mines", "org.example.Calc"]));
        // The menu keeps its size, and the programs' group is the first.
        assert_eq!(menu.menu_rect(b, o), before);
        let Rect(x, y, ..) = before;
        let second = Point(x + GROUPS_WIDTH + 12, y + 36);
        for down in [true, false] {
            let group = Point(x + 12, y + 12);
            assert_eq!(menu.pointer(group, b, o, down).1, None);
        }
        assert_eq!(programs(&menu), ["Calc", "Mines"]);
        // The list changes under a press: nothing starts.
        menu.pointer(second, b, o, true);
        let three = [
            "org.example.Another",
            "org.example.Calc",
            "org.example.Mines",
        ];
        menu.set_apps(list(&three));
        assert_eq!(menu.pointer(second, b, o, false).1, None);
        assert!(menu.visible);
        // The same list again leaves a press alone.
        menu.pointer(second, b, o, true);
        menu.set_apps(list(&three));
        let (_, action) = menu.pointer(second, b, o, false);
        assert_eq!(action, Some(MenuAction::Installed(1, None)));
        assert_eq!(menu.apps.id(1), "org.example.Calc");
        assert!(!menu.visible);
    }

    #[test]
    fn the_selection_follows_the_program_to_its_place_in_a_new_list() {
        let mut menu = menu_with(&["org.example.Calc", "org.example.Mines"]);
        menu.tree.point_row(1);
        menu.set_apps(list(&["a.b.Another", "a.b.Beta", "org.example.Mines"]));
        assert_eq!(tap(&mut menu, ENTER), Some(MenuAction::Installed(2, None)));
    }

    #[test]
    fn a_program_of_torens_has_its_icon_and_can_be_moved() {
        let mut menu = Menu::new(true);
        menu.open();
        let terminal = |line: Line| {
            matches!(
                line,
                Line::Program {
                    icon: Icon::Own(0),
                    selected: true,
                    ..
                }
            )
        };
        assert!(menu.lines().any(terminal));
        tap(&mut menu, MENU_KEY);
        assert_eq!(menu.confirm, Some(Question::Program(Program::Own(0))));
        tap(&mut menu, ENTER);
        assert_eq!(menu.confirm, Some(Question::Move(Program::Own(0))));
        let labels = menu.lines().filter_map(|line| match line {
            Line::Entry { label, .. } => Some(label),
            _ => None,
        });
        let all = ["menu-group-games", "menu-group-tools", "menu-power-cancel"];
        assert_eq!(labels.collect::<Vec<_>>(), all);
        assert_eq!(menu.line_count(), 1 + all.len());
        tap(&mut menu, DOWN);
        let moved = tap(&mut menu, ENTER);
        assert_eq!(moved, Some(MenuAction::Move(Program::Own(0), Kind::Tool)));
        // The menu is open still, and has it there.
        assert!(menu.visible && menu.confirm.is_none());
        let has = |menu: &mut Menu, id| {
            open_group(menu, id);
            menu.lines().any(|line| {
                matches!(
                    line,
                    Line::Program {
                        icon: Icon::Own(0),
                        ..
                    }
                )
            })
        };
        assert!(has(&mut menu, "tools") && !has(&mut menu, "programs"));
        // The user has not chosen anything after all.
        open_group(&mut menu, "tools");
        menu.tree.point_row(0);
        menu.ask_about(0);
        menu.ask(Question::Move(Program::Own(0)));
        for _ in 0..2 {
            tap(&mut menu, DOWN);
        }
        assert_eq!(tap(&mut menu, ENTER), None);
        assert!(menu.visible && menu.confirm.is_none() && has(&mut menu, "tools"));
    }

    #[test]
    fn a_program_is_pinned_and_unpinned_where_it_is_in_the_menu() {
        let mut menu = menu_with(&["windows.npp/a/Npp", "org.kde.Zoo"]);
        let choose = |menu: &mut Menu, row, label| {
            menu.ask_about(row);
            let has = |line| matches!(line, Line::Entry { label: own, .. } if own == label);
            let at = menu.lines().position(has).unwrap();
            for _ in 1..at {
                tap(menu, DOWN);
            }
            let action = tap(menu, ENTER);
            // Like a program that is moved: the menu is as before.
            assert!(menu.visible && menu.confirm.is_none());
            action
        };
        for app in [1, 0] {
            let program = Program::Installed(app);
            let pinned = choose(&mut menu, app, PIN);
            assert_eq!(pinned, Some(MenuAction::Pin(program, true)));
            menu.docked.set(app, true);
            assert!(menu.is_pinned(program));
        }
        assert_eq!(menu.docked.places(), [1, 0]);
        let unpinned = choose(&mut menu, 1, UNPIN);
        let program = Program::Installed(1);
        assert_eq!(unpinned, Some(MenuAction::Pin(program, false)));
        menu.docked.set(1, false);
        assert_eq!(menu.docked.places(), [0]);
        // The next list says what there is.
        menu.set_apps(list(&["windows.npp/a/Npp"]));
        assert!(!menu.is_pinned(Program::Installed(0)));
        assert!(!menu.is_pinned(Program::Own(0)));
        menu.own_pins = Pins::DEFAULT;
        assert!(menu.is_pinned(Program::Own(0)) && !menu.is_pinned(Program::Own(1)));
    }

    #[test]
    fn a_moved_program_stays_until_the_worker_says_otherwise() {
        let ids = ["org.kde.Mines", "windows.npp/a/Help", "windows.npp/a/Npp"];
        let mut menu = menu_with(&ids);
        let shown = |menu: &mut Menu, id| {
            open_group(menu, id);
            programs(menu)
        };
        // All on one `C:` go together.
        let npp = AppId::new("windows.npp");
        let action = menu.move_to(Program::Installed(2), Kind::Tool);
        assert_eq!(action, MenuAction::Move(Program::Installed(2), Kind::Tool));
        assert_eq!(menu.id_of(Program::Installed(2)), npp);
        assert_eq!(shown(&mut menu, "tools"), ["Help", "Npp"]);
        // A list from before changes nothing.
        menu.set_apps(list(&ids));
        assert_eq!(shown(&mut menu, "tools"), ["Help", "Npp"]);
        // It could not be saved.
        menu.is_moved(&npp, Kind::Tool, false);
        assert_eq!(shown(&mut menu, "programs"), ["Help", "Mines", "Npp"]);
        // It was, but the user has chosen another group since.
        menu.move_to(Program::Installed(2), Kind::Tool);
        menu.move_to(Program::Installed(2), Kind::Game);
        menu.is_moved(&npp, Kind::Tool, true);
        menu.set_apps(list(&ids));
        assert_eq!(shown(&mut menu, "games"), ["Help", "Npp"]);
        menu.is_moved(&npp, Kind::Game, true);
        assert_eq!(shown(&mut menu, "games"), ["Help", "Npp"]);
        // From then on the list says it.
        menu.set_apps(list(&ids));
        assert_eq!(shown(&mut menu, "programs"), ["Help", "Mines", "Npp"]);
        // However many there are, the last ones count.
        for _ in 0..MOVES + 1 {
            menu.move_to(Program::Installed(1), Kind::Game);
            menu.move_to(Program::Installed(0), Kind::Tool);
        }
        assert_eq!(shown(&mut menu, "games"), ["Mines"]);
    }

    #[test]
    fn the_list_says_where_a_program_is() {
        let mut own = Box::new(List::EMPTY);
        let name = toren_gui_proto::installed::Name::clean("Mines").unwrap();
        assert!(own.add("org.kde.Mines", &name, false, [0; 2]));
        own.set_kind(0, Kind::Game);
        own.set_own_kind(0, Some(Kind::Game));
        let mut menu = Menu::new(true);
        menu.set_apps(Box::leak(own));
        open_group(&mut menu, "games");
        let names = programs(&menu);
        assert!(names.contains(&"Mines") && names.contains(&crate::i18n::text(APPS[0].label)));
    }

    #[test]
    fn the_docked_button_opens_the_menu_below_itself() {
        let menu = Menu::new(true);
        let rect = menu.menu_rect(Menu::BUTTON, output(tall()));
        assert_eq!(
            rect,
            Rect(8, 8 + ROW_HEIGHT + PANEL_GAP, WIDTH, menu_height())
        );
        assert!(rect.intersect(Menu::BUTTON).is_none());
    }

    #[test]
    fn a_button_press_taken_by_a_move_does_not_swallow_the_next_click() {
        let mut menu = Menu::default();
        let button = bottom_button(200);
        let on_button = Point(TASK + 2, 201);
        assert_eq!(
            menu.pointer(on_button, button, output(200), true),
            (true, None)
        );
        assert_eq!(menu.button_state(on_button, button), (true, true, false));
        assert_eq!(
            menu.button_state(Point(0, 0), button),
            (false, false, false)
        );
        // The Apps button moved, so its release never reaches the menu.
        menu.dismiss();
        assert_eq!(menu.button_state(on_button, button), (true, false, false));
        assert!(!menu.visible);
        assert_eq!(
            menu.pointer(on_button, button, output(200), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(on_button, button, output(200), false),
            (true, None)
        );
        assert!(menu.visible);
    }

    #[test]
    fn menu_follows_a_floating_button_and_stays_on_the_output() {
        let menu = Menu::new(true);
        let rows = menu_height();
        let lowest = lowest_fit();
        // Room below every button tested here, however many apps there are.
        let screen = output((lowest + ROW_HEIGHT + PANEL_GAP + rows).max(456));
        // Room above: open above with the same gap as on the panel.
        let y = panel();
        let button = Rect(300, y, TASK - 1, ROW_HEIGHT);
        assert_eq!(
            menu.menu_rect(button, screen),
            Rect(300, y - PANEL_GAP - rows, WIDTH, rows)
        );
        // Just enough room above: the menu touches the trusted margin.
        let button = Rect(300, lowest, TASK - 1, ROW_HEIGHT);
        assert_eq!(
            menu.menu_rect(button, screen),
            Rect(300, TRUST_MARGIN, WIDTH, rows)
        );
        // Near the top: open below instead of into the trusted margin.
        let button = Rect(300, 8, TASK - 1, ROW_HEIGHT);
        let below = menu.menu_rect(button, screen);
        assert_eq!(below, Rect(300, 8 + ROW_HEIGHT + PANEL_GAP, WIDTH, rows));
        assert!(below.intersect(button).is_none());
        // A menu above may not reach into the trusted margin either, not
        // even by one pixel.
        for y in [80, lowest - 1] {
            let button = Rect(300, y, TASK - 1, ROW_HEIGHT);
            assert_eq!(
                menu.menu_rect(button, screen),
                Rect(300, y + ROW_HEIGHT + PANEL_GAP, WIDTH, rows)
            );
        }
        // At the right edge the menu shifts left instead of leaving the output.
        let button = Rect(640 - 71, y, 71, ROW_HEIGHT);
        assert_eq!(menu.menu_rect(button, screen).0, 640 - WIDTH);
    }

    #[test]
    fn double_click_on_either_power_action_cannot_confirm_it() {
        let panel = panel();
        let open_power = |menu: &mut Menu| {
            menu.visible = true;
            let Rect(x, y, _, _) = menu.menu_rect(bottom_button(panel), output(panel));
            let group = Point(x + 2, y + group_row(menu, "power") * ROW_HEIGHT + 2);
            for down in [true, false] {
                menu.pointer(group, bottom_button(panel), output(panel), down);
            }
            (x + GROUPS_WIDTH + 2, y + 2)
        };
        for row in [0, 1] {
            let mut menu = Menu::new(true);
            let (x, y) = open_power(&mut menu);
            let point = Point(x, y + row * ROW_HEIGHT);
            for down in [true, false, true, false] {
                assert_eq!(
                    menu.pointer(point, bottom_button(panel), output(panel), down),
                    (true, None)
                );
            }
        }
        let mut menu = Menu::new(true);
        let (x, y) = open_power(&mut menu);
        let restart = Point(x, y + ROW_HEIGHT);
        let confirm = Point(x, y + 2 * ROW_HEIGHT);
        menu.pointer(restart, bottom_button(panel), output(panel), true);
        assert_eq!(
            menu.pointer(restart, bottom_button(panel), output(panel), false),
            (true, None)
        );
        assert_eq!(menu.confirm, Some(Question::Power(PowerAction::Restart)));
        menu.pointer(confirm, bottom_button(panel), output(panel), true);
        assert_eq!(
            menu.pointer(confirm, bottom_button(panel), output(panel), false),
            (true, Some(MenuAction::Power(PowerAction::Restart)))
        );
    }

    #[test]
    fn the_autohide_toggle_keeps_the_menu_open_and_shows_its_state() {
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::new(true);
        menu.key(key(LEFT_SUPER, true));
        menu.key(key(LEFT_SUPER, false));
        open_group(&mut menu, "settings");
        // The toggle is its third entry.
        for scancode in [0x14d, 0x150, 0x150] {
            assert_eq!(menu.key(key(scancode, true)), (true, None));
            menu.key(key(scancode, false));
        }
        let shown = |menu: &Menu| {
            menu.lines().find_map(|line| match line {
                Line::Entry {
                    label,
                    selected: true,
                    missing,
                } => Some((label, missing)),
                _ => None,
            })
        };
        assert_eq!(shown(&menu), Some((crate::menu_tree::AUTOHIDE_OFF, false)));
        assert_eq!(
            menu.key(key(ENTER, true)),
            (true, Some(MenuAction::ToggleAutoHide))
        );
        assert!(menu.visible);
        menu.autohide = true;
        assert_eq!(shown(&menu), Some((AUTOHIDE_ON, false)));
        // Below it: the list of what all apps may do. The powerbox opens it, so the menu closes.
        menu.key(key(ENTER, false));
        menu.key(key(0x150, true));
        menu.key(key(0x150, false));
        assert_eq!(shown(&menu), Some(("menu-settings-permissions", false)));
        assert_eq!(
            menu.key(key(ENTER, true)),
            (true, Some(MenuAction::Permissions))
        );
        assert!(!menu.visible);
    }

    #[test]
    fn missing_apps_show_a_notice_and_keep_the_menu_open() {
        const MISSING: &[crate::menu_tree::Group] = &[crate::menu_tree::Group {
            id: "settings",
            label: "menu-group-settings",
            rows: &[
                Row::Entry {
                    label: "menu-settings-appearance",
                    hint: None,
                    target: Target::Settings("a-later-page"),
                },
                Row::Entry {
                    label: "menu-settings-localisation",
                    hint: None,
                    target: Target::Settings("another-one"),
                },
            ],
            programs: None,
        }];
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::with(Tree::new(MISSING, true), true, &[]);
        menu.key(key(LEFT_SUPER, true));
        menu.key(key(LEFT_SUPER, false));
        assert!(menu.visible);
        assert_eq!(menu.key(key(0x14d, true)), (true, None));
        menu.key(key(0x14d, false));
        let missing = menu.tree.row().unwrap();
        assert_eq!(menu.key(key(ENTER, true)), (true, None));
        assert!(menu.visible && menu.notice);
        let lines: Vec<Line> = menu.lines().collect();
        assert_eq!(
            lines[missing],
            Line::Entry {
                label: "menu-not-installed",
                selected: true,
                missing: true
            }
        );
        // Any other key clears the notice.
        menu.key(key(0x150, true));
        assert!(!menu.notice);
    }

    #[test]
    fn power_needs_a_separate_confirmation_and_repeats_are_ignored() {
        let mut menu = Menu::new(true);
        menu.visible = true;
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        assert_eq!(menu.key(key(0x19, true)), (true, None));
        assert_eq!(menu.confirm, Some(Question::Power(PowerAction::PowerOff)));
        assert_eq!(menu.key(key(0x19, true)), (true, None));
        assert_eq!(menu.key(key(0x19, false)), (true, None));
        assert_eq!(menu.key(key(ESCAPE, true)), (true, None));
        assert!(!menu.visible);
        menu.visible = true;
        assert_eq!(menu.key(key(0x13, true)), (true, None));
        assert_eq!(
            menu.key(key(ENTER, true)),
            (true, Some(MenuAction::Power(PowerAction::Restart)))
        );
        assert_eq!(menu.key(key(ENTER, true)), (true, None));
    }

    #[test]
    fn super_combo_is_consumed_even_when_super_is_released_first() {
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::default();
        const L: u16 = 0x26;
        assert_eq!(menu.key(key(L, true)), (false, None));
        assert!(!menu.super_held());
        menu.key(key(LEFT_SUPER, true));
        assert!(menu.super_held());
        assert_eq!(menu.key(key(L, true)), (true, None));
        // A release belonging to a prior client press must still pass.
        assert_eq!(menu.key(key(L, false)), (false, None));
        assert_eq!(menu.key(key(L, true)), (true, None));
        menu.key(key(LEFT_SUPER, false));
        assert_eq!(menu.key(key(L, true)), (true, None));
        assert_eq!(menu.key(key(L, false)), (true, None));
        assert_eq!(menu.key(key(L, true)), (false, None));
        assert!(!menu.visible);
    }

    #[test]
    fn menu_leaves_a_gap_before_the_apps_button() {
        let panel = panel();
        let Rect(_, top, _, height) =
            Menu::default().menu_rect(bottom_button(panel), output(panel));
        assert_eq!(height, menu_height());
        assert_eq!(top + height, panel - PANEL_GAP);
        assert!(
            Menu::default()
                .menu_rect(bottom_button(panel), output(panel))
                .intersect(bottom_button(panel))
                .is_none()
        );
    }

    #[test]
    fn menu_rect_is_clipped_to_the_space_above_a_short_panel() {
        assert_eq!(
            Menu::default().menu_rect(bottom_button(5), output(5)),
            Rect(TASK, 0, WIDTH, 1)
        );
        assert_eq!(
            Menu::default().menu_rect(bottom_button(2), output(2)),
            Rect(TASK, 0, WIDTH, 0)
        );
    }

    #[test]
    fn only_a_bare_super_tap_toggles_and_activation_consumes_repeat_and_release() {
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::default();
        for event in [
            key(LEFT_SUPER, true),
            key(ESCAPE, true),
            key(LEFT_SUPER, false),
        ] {
            menu.key(event);
        }
        assert!(!menu.visible);
        menu.key(key(RIGHT_SUPER, true));
        menu.key(key(RIGHT_SUPER, true));
        menu.key(key(RIGHT_SUPER, false));
        assert!(menu.visible);
        assert_eq!(
            menu.key(key(ENTER, true)),
            (
                true,
                Some(MenuAction::Launch {
                    index: 0,
                    place: "",
                })
            )
        );
        assert_eq!(menu.key(key(ENTER, true)), (true, None));
        assert_eq!(menu.key(key(ENTER, false)), (true, None));
        assert!(!menu.visible);
    }

    #[test]
    fn click_requires_release_on_the_same_menu_entry() {
        let mut menu = Menu::default();
        let panel = panel();
        let button = Point(TASK + 2, panel + 1);
        let menu_top = panel - PANEL_GAP - menu_height();
        assert_eq!(
            menu.pointer(button, bottom_button(panel), output(panel), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(button, bottom_button(panel), output(panel), false),
            (true, None)
        );
        assert!(menu.visible);
        // The selected entry: the terminal.
        let terminal = shown_row(&menu, bottom_button(panel), output(panel));
        let app = Point(
            TASK + GROUPS_WIDTH + 2,
            menu_top + terminal * ROW_HEIGHT + 2,
        );
        assert_eq!(
            menu.pointer(app, bottom_button(panel), output(panel), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(Point(0, 0), bottom_button(panel), output(panel), false),
            (true, None)
        );
        assert!(menu.visible);
        assert_eq!(
            menu.pointer(app, bottom_button(panel), output(panel), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(app, bottom_button(panel), output(panel), false),
            (
                true,
                Some(MenuAction::Launch {
                    index: 0,
                    place: "",
                })
            )
        );
        assert!(!menu.visible);
    }

    /// A menu with this many installed programs, as the user's can have, and none of Toren's.
    fn many_apps(apps: usize) -> Menu {
        let ids: Vec<_> = (0..apps)
            .map(|i| format!("org.example.App{i:02}"))
            .collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        let mut menu = Menu::with(Tree::new(DEFAULT, true), true, &[]);
        menu.set_apps(list(&ids));
        menu
    }

    #[test]
    fn the_numbers_in_the_bar_open_the_only_app_that_may_see_the_programs() {
        assert!(performance().is_some());
        let others = APPS.iter().filter(|app| app.grants & GRANT_USAGE != 0);
        assert_eq!(others.count(), 1);
    }

    #[test]
    fn trace_names_the_group_and_the_app_by_id() {
        let mut menu = Menu::default();
        let mut line = [0; 160];
        let text = |menu: &Menu, line: &mut [u8; 160]| {
            let length = menu.trace(line);
            String::from_utf8(line[..length].to_vec()).unwrap()
        };
        assert_eq!(text(&menu, &mut line), "gui-menu: closed\n");
        for pressed in [true, false] {
            menu.key(KeyEvent {
                scancode: LEFT_SUPER,
                pressed,
            });
        }
        assert_eq!(text(&menu, &mut line), "gui-menu: programs app:terminal\n");
    }

    fn press(menu: &mut Menu, scancode: u16, button: Rect, output: Output) {
        menu.key(KeyEvent {
            scancode,
            pressed: true,
        });
        menu.key(KeyEvent {
            scancode,
            pressed: false,
        });
        // The server fits the menu after every key.
        menu.fit(button, output);
    }

    /// The selected row is inside the shown lines.
    fn selection_shown(menu: &Menu, capacity: usize) -> bool {
        let first = menu.first_line(capacity);
        menu.tree
            .row()
            .is_some_and(|row| row >= first && row < first + capacity)
    }

    /// Logical output sizes from 640x480 at 100 % to 1280x720 at 300 %
    /// (display.scale works in logical pixels, scale.rs).
    const SCREENS: [(u32, u32); 4] = [(640, 480), (1024, 768), (427, 240), (1920, 1080)];

    #[test]
    fn many_apps_scroll_with_the_keyboard_and_keep_the_selection_in_view() {
        let rows = 60;
        for (width, height) in SCREENS {
            let output = Output { width, height };
            for button in [
                Menu::BUTTON,
                Rect(TASK, height - ROW_HEIGHT, TASK - 1, ROW_HEIGHT),
            ] {
                let mut menu = many_apps(rows);
                press(&mut menu, LEFT_SUPER, button, output);
                assert!(menu.visible);
                let rect = menu.menu_rect(button, output);
                // On the output, clear of the button, whole rows only.
                assert!(rect.1 + rect.3 <= height && rect.intersect(button).is_none());
                assert_eq!(rect.3 % ROW_HEIGHT, 0, "{width}x{height}");
                let capacity = (rect.3 / ROW_HEIGHT) as usize;
                assert!(capacity >= 4 && capacity < rows, "{width}x{height}");
                assert!(menu.scroll_thumb(rect).is_some(), "a visible scroll hint");
                // Down through every entry: the selection never leaves the view.
                press(&mut menu, 0x147, button, output);
                assert_eq!(menu.first_line(capacity), 0, "Home shows the top");
                let mut last = menu.tree.row();
                loop {
                    press(&mut menu, 0x150, button, output);
                    assert!(selection_shown(&menu, capacity));
                    if menu.tree.row() == last {
                        break;
                    }
                    last = menu.tree.row();
                }
                assert_eq!(menu.first_line(capacity), rows - capacity, "at the bottom");
                let thumb = menu.scroll_thumb(rect).unwrap();
                assert_eq!(thumb.1 + thumb.3, rect.1 + rect.3, "thumb at the end");
                // Page Up, Home, Page Down and End.
                press(&mut menu, PAGE_UP, button, output);
                assert!(selection_shown(&menu, capacity));
                assert!(menu.tree.row() < last);
                press(&mut menu, 0x147, button, output);
                assert_eq!(menu.first_line(capacity), 0);
                assert_eq!(menu.scroll_thumb(rect).unwrap().1, rect.1);
                let before = menu.tree.row().unwrap();
                press(&mut menu, PAGE_DOWN, button, output);
                let after = menu.tree.row().unwrap();
                assert!(after > before && after - before < capacity);
                assert!(selection_shown(&menu, capacity));
                press(&mut menu, 0x14f, button, output);
                assert_eq!(menu.tree.row(), last);
                assert!(selection_shown(&menu, capacity));
            }
        }
    }

    #[test]
    fn the_wheel_scrolls_many_apps_and_clicks_hit_the_shown_row() {
        let rows = 40;
        let output = Output {
            width: 640,
            height: 480,
        };
        let button = Rect(TASK, 456, TASK - 1, ROW_HEIGHT);
        let mut menu = many_apps(rows);
        assert!(!menu.wheel(-1, Point(0, 0), button, output), "closed");
        press(&mut menu, LEFT_SUPER, button, output);
        let rect = menu.menu_rect(button, output);
        let capacity = (rect.3 / ROW_HEIGHT) as usize;
        let inside = Point(rect.0 + GROUPS_WIDTH + 2, rect.1 + 2);
        // Down (negative steps) shows later rows, up shows earlier ones.
        assert!(menu.wheel(-1, inside, button, output));
        assert_eq!(menu.first_line(capacity), WHEEL_ROWS);
        assert!(menu.wheel(-100, inside, button, output));
        assert_eq!(menu.first_line(capacity), rows - capacity);
        assert!(menu.wheel(1, inside, button, output));
        assert_eq!(menu.first_line(capacity), rows - capacity - WHEEL_ROWS);
        // A turn outside the open menu changes nothing but is taken.
        assert!(menu.wheel(-1, Point(rect.0 + WIDTH + 5, 2), button, output));
        assert_eq!(menu.first_line(capacity), rows - capacity - WHEEL_ROWS);
        // A click lands on the row drawn under the pointer.
        let first = menu.first_line(capacity);
        let target = first + 1;
        let point = Point(inside.0, rect.1 + (target - first) as u32 * ROW_HEIGHT + 2);
        menu.pointer(point, button, output, true);
        menu.pointer(point, button, output, false);
        assert_eq!(menu.tree.row(), Some(target));
        // The view stays where the wheel left it.
        assert_eq!(menu.first_line(capacity), first);
        assert!(!menu.visible, "it starts");
        press(&mut menu, LEFT_SUPER, button, output);
        // Another group starts at its top and has no scroll bar.
        menu.pointer(
            Point(rect.0 + 2, rect.1 + ROW_HEIGHT + 2),
            button,
            output,
            true,
        );
        menu.pointer(
            Point(rect.0 + 2, rect.1 + ROW_HEIGHT + 2),
            button,
            output,
            false,
        );
        assert_eq!(menu.tree.group_row(), 1);
        assert_eq!(menu.first_line(capacity), 0);
        assert_eq!(menu.scroll_thumb(rect), None);
    }

    #[test]
    fn the_menu_scrolls_only_when_it_does_not_fit() {
        let menu = many_apps(ROWS as usize);
        let rect = menu.menu_rect(Menu::BUTTON, output(tall()));
        assert_eq!(rect.3, menu_height());
        assert_eq!(menu.scroll_thumb(rect), None);
        // A top button on a screen too short for the menu: below, clipped.
        let short = Output {
            width: 640,
            height: 8 + ROW_HEIGHT + PANEL_GAP + 3 * ROW_HEIGHT + 5,
        };
        let rect = menu.menu_rect(Menu::BUTTON, short);
        assert_eq!(rect.1, 8 + ROW_HEIGHT + PANEL_GAP);
        assert_eq!(rect.3, 3 * ROW_HEIGHT);
    }
}
