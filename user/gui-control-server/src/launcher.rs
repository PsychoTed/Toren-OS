// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::{
    components::{Output, TRUST_MARGIN},
    placement::Point,
    rect::Rect,
    sak::KeyEvent,
};

use libtoren::PowerAction;
use toren_gui_proto::installed::{Engine, WINDOWS};

use crate::installed::{Icon, List};
use crate::menu_tree::{AUTOHIDE_ON, DEFAULT, Row, Target, Tree, TreeAction};

const LEFT_SUPER: u16 = 0x15b;
const RIGHT_SUPER: u16 = 0x15c;
const ENTER: u16 = 0x01c;
const ESCAPE: u16 = 0x001;
const DELETE: u16 = 0x153;
const UP: u16 = 0x148;
const DOWN: u16 = 0x150;
const PAGE_UP: u16 = 0x149;
const PAGE_DOWN: u16 = 0x151;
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
use crate::apps::APPS;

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

/// The window slot for a new app (several run at once, ADR-0033 section
/// 8): the terminal pinned in the dock takes slot 0 while it is free;
/// every other launch takes the first free slot after it.
pub fn launch_slot(index: u32, free: impl Fn(usize) -> bool) -> Option<usize> {
    if index == 0 && free(0) {
        return Some(0);
    }
    (1..crate::dock::SLOTS).find(|&slot| free(slot))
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
    /// Open the Permissions page of the app `APPS[index]` (ADR-0037).
    Permissions {
        index: u32,
    },
    /// Start the installed Linux program at this place in [`Menu::apps`]. A Windows program runs from now on in what the user chose.
    Installed(usize, Option<Engine>),
    /// Start the program that [`Question::Proton`] was about without Proton.
    WithoutProton,
    /// Remove the Windows program at this place in [`Menu::apps`], with its `C:`.
    Remove(usize),
    /// Open the file that it was asked about with the Windows program at this place in [`Menu::apps`].
    OpenWith(usize),
    /// Open it with this one of Toren's own apps, in [`APPS`].
    OpenWithOwn(usize),
}

/// The answers to [`Question::Program`] and [`Question::Proton`].
const PROGRAM_ANSWERS: [&str; 4] = [
    "menu-start-wine",
    "menu-start-proton",
    "menu-remove-ask",
    "menu-power-cancel",
];
const PROTON_ANSWERS: [&str; 3] = ["menu-proton-get", "menu-start-wine", "menu-power-cancel"];

/// What the menu asks before it does it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Question {
    Power(PowerAction),
    /// Whether to remove the Windows program at this place in [`Menu::apps`].
    Remove(usize),
    /// What to do with the Windows program at this place in [`Menu::apps`].
    Program(usize),
    /// Whether to get Proton for a program that draws with Direct3D.
    Proton,
    /// Which app opens a file, and from now on others of its type: a Windows program, or this one of Toren's in [`APPS`].
    Open(Option<usize>),
}

impl Question {
    /// The rows that explain it. Then come those for no and for yes.
    fn headings(self) -> usize {
        match self {
            Question::Power(_) => 1,
            Question::Remove(_) => 3,
            Question::Program(_) | Question::Open(_) => 1,
            Question::Proton => 2,
        }
    }

    /// Whether the answers are a list to choose from, and not no and yes.
    fn is_list(self) -> bool {
        matches!(
            self,
            Question::Program(_) | Question::Proton | Question::Open(_)
        )
    }
}

/// What one row of the open menu shows, for drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// A sub-group label or a question.
    Heading(&'static str),
    Entry {
        label: &'static str,
        selected: bool,
        /// The app is not installed: drawn dimmed.
        missing: bool,
    },
    /// An installed Linux program, by its own name.
    Installed {
        name: &'static str,
        icon: Icon,
        selected: bool,
    },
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
    /// The installed Linux programs.
    pub apps: &'static List,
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
        Self {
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
            tree: Tree::new(DEFAULT, power),
            notice: false,
            scroll: 0,
            scroll_group: 0,
            follow: true,
            page: 1,
            autohide: false,
            apps: &List::EMPTY,
            opened: false,
        }
    }

    /// A menu over another tree, such as one with many apps.
    #[cfg(test)]
    fn with_groups(groups: &'static [crate::menu_tree::Group], power: bool) -> Self {
        Self {
            tree: Tree::new(groups, power),
            ..Self::new(power)
        }
    }

    /// The Apps (start) button's default spot: top left, in the row of
    /// desktop components (ADR-0031 section 1).
    pub const BUTTON: Rect = Rect(8, TRUST_MARGIN, 40, ROW_HEIGHT);

    /// Another list of installed programs. Forgets a press, which was on what the menu showed then.
    pub fn set_apps(&mut self, apps: &'static List) {
        let same = |i| (apps.id(i), apps.name(i)) == (self.apps.id(i), self.apps.name(i));
        let is_same = apps.len() == self.apps.len() && (0..apps.len()).all(same);
        self.apps = apps;
        if !is_same {
            self.tree.set_installed(apps.len());
            self.pressed = None;
            match self.confirm {
                // It was about a program in the old list.
                Some(Question::Remove(_) | Question::Program(_)) => self.confirm = None,
                Some(Question::Open(_)) => (self.answer, self.scroll) = (0, 0),
                _ => {}
            }
            self.cancel_hover();
        }
    }

    /// Rows of the menu: as many as the longest pane, so switching groups
    /// never changes its size. The installed programs scroll in it.
    fn rows(&self) -> u32 {
        let entries = self.tree.groups().map(|g| g.rows.len()).max();
        entries.unwrap_or(0).max(self.tree.group_count()).max(5) as u32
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
            Question::Program(_) => 4,
            Question::Proton => 3,
            Question::Open(own) => self.apps.openers().count() + usize::from(own.is_some()) + 1,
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
            if row >= self.scroll + capacity {
                self.scroll = row + 1 - capacity;
            } else if row < self.scroll {
                // Show the headings right above the row too, so Home and
                // Up into a category show what it is.
                let mut top = row;
                while top > 0
                    && row - (top - 1) < capacity
                    && matches!(self.tree.row_at(top - 1), Some(Row::Heading(_)))
                {
                    top -= 1;
                }
                self.scroll = top;
            }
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
            Some(Question::Open(own)) => Some(self.opener_lines(own)),
            _ => None,
        };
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
                        Line::Installed {
                            name: self.apps.name(app),
                            icon: self.apps.icon(app),
                            selected: false,
                        },
                        Line::Heading("menu-remove-files"),
                    )),
                    "menu-remove-confirm",
                ),
                Question::Program(_) | Question::Proton | Question::Open(_) => return None,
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
                    Row::Heading(id) => Line::Heading(id),
                    Row::Installed(app) => Line::Installed {
                        name: self.apps.name(app),
                        icon: self.apps.icon(app),
                        selected: selected == Some(i),
                    },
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
            .chain(choice.into_iter().flatten())
            .chain(tree.into_iter().flatten())
    }

    /// The rows of [`Question::Program`] and [`Question::Proton`].
    fn choice_lines(&self) -> Option<impl Iterator<Item = Line> + '_> {
        type Rows = ([Option<Line>; 2], &'static [&'static str]);
        let (headings, answers): Rows = match self.confirm? {
            Question::Program(app) => {
                let program = Line::Installed {
                    name: self.apps.name(app),
                    icon: self.apps.icon(app),
                    selected: false,
                };
                ([Some(program), None], &PROGRAM_ANSWERS)
            }
            Question::Proton => {
                let texts = ["menu-proton-question", "menu-proton-why"];
                (texts.map(|text| Some(Line::Heading(text))), &PROTON_ANSWERS)
            }
            _ => return None,
        };
        let answers = answers.iter().enumerate().map(|(at, &label)| Line::Entry {
            label,
            selected: at == self.answer,
            missing: false,
        });
        Some(headings.into_iter().flatten().chain(answers))
    }

    /// The rows of [`Question::Open`].
    fn opener_lines(&self, own: Option<usize>) -> impl Iterator<Item = Line> + '_ {
        let programs = self.apps.openers().map(|app| Line::Installed {
            name: self.apps.name(app),
            icon: self.apps.icon(app),
            selected: false,
        });
        let own = own.and_then(|index| APPS.get(index)).map(|app| app.label);
        let others = own.into_iter().chain(["menu-power-cancel"]);
        let others = others.map(|label| Line::Entry {
            label,
            selected: false,
            missing: false,
        });
        let answers = programs.chain(others).enumerate();
        let answers = answers.map(|(at, mut line)| {
            if let Line::Installed { selected, .. } | Line::Entry { selected, .. } = &mut line {
                *selected = at == self.answer;
            }
            line
        });
        core::iter::once(Line::Heading("menu-open-question")).chain(answers)
    }

    /// One trace line for a test that walks the menu by keyboard
    /// (`apps/toren_qemu.py` `launch`): `gui-menu: <group> <entry>`, or
    /// `gui-menu: closed`.
    #[cfg(any(test, feature = "test-menu-trace"))]
    pub fn trace(&self, out: &mut [u8; 160]) -> usize {
        let (group, prefix, entry) = self.tree.selection();
        let app = self.tree.row().and_then(|row| self.tree.row_at(row));
        let (prefix, entry) = match app {
            Some(Row::Installed(app)) => ("app:", self.apps.id(app)),
            _ => (prefix, entry),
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
            TreeAction::Open(Target::Permissions(app)) => {
                let index = APPS.iter().position(|a| a.id == app)?;
                self.close();
                return Some(MenuAction::Permissions {
                    index: index as u32,
                });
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
                    Question::Program(_) | Question::Proton | Question::Open(_) => return None,
                });
            }
            _ => {}
        }
        None
    }

    /// The answer in this row of [`PROGRAM_ANSWERS`] or [`PROTON_ANSWERS`].
    fn choose(&mut self, question: Question, answer: usize) -> Option<MenuAction> {
        let action = match (question, answer) {
            (Question::Program(app), 0) => MenuAction::Installed(app, Some(Engine::Wine)),
            (Question::Program(app), 1) => MenuAction::Installed(app, Some(Engine::Proton)),
            (Question::Program(app), 2) => {
                self.confirm = Some(Question::Remove(app));
                return None;
            }
            // Back to the program in the menu.
            (Question::Program(_), 3) => {
                self.confirm = None;
                return None;
            }
            (Question::Proton, 0) => MenuAction::Launch {
                index: APPS.iter().position(|app| app.id == "library")? as u32,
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

    /// Ask about the program in this row, if it is a Windows program: whether to remove it, or what to do with it. Others are in the
    /// app library.
    fn ask_about(&mut self, row: usize, question: fn(usize) -> Question) {
        if let Some(Row::Installed(app)) = self.tree.row_at(row)
            && self.apps.id(app).starts_with(WINDOWS)
        {
            self.notice = false;
            self.ask(question(app));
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
            self.ask_about(row, Question::Program);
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
                if let Some(row) = self.tree.row() {
                    self.ask_about(row, Question::Remove);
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
            if self.tree.row() != Some(index)
                && matches!(
                    self.tree.row_at(index),
                    Some(Row::Entry { .. } | Row::Installed(_))
                )
            {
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

    /// The menu is as tall as its longest group: Places (six rows) or
    /// Programs, whose rows come from the app manifests (ADR-0036).
    fn rows() -> u32 {
        DEFAULT.iter().map(|g| g.rows.len() as u32).max().unwrap()
    }

    /// Height of the whole default menu. It grows with every app manifest,
    /// so no test may assume it fits a fixed screen (GUI-105).
    fn menu_height() -> u32 {
        rows() * ROW_HEIGHT
    }

    /// The lowest button top with room for the whole menu above it.
    fn lowest_fit() -> u32 {
        TRUST_MARGIN + menu_height() + PANEL_GAP
    }

    /// A panel low enough for the whole default menu to open above its
    /// button: 200 px, or lower once the installed apps need it.
    fn panel() -> u32 {
        lowest_fit().max(200)
    }

    /// An output tall enough for the whole menu below the docked button.
    fn tall() -> u32 {
        (Menu::BUTTON.1 + ROW_HEIGHT + PANEL_GAP + menu_height()).max(480)
    }

    /// The row of the built-in terminal in the Programs group.
    fn terminal_row() -> u32 {
        DEFAULT[0]
            .rows
            .iter()
            .position(|row| {
                matches!(
                    row,
                    Row::Entry {
                        target: Target::App("terminal"),
                        ..
                    }
                )
            })
            .unwrap() as u32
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
        let places = Point(x + 12, y + 36);
        menu.motion(places, b, o, 0, 200);
        assert_eq!(menu.hover_deadline(), Some(200));
        assert!(!menu.hover_due(199, b, o));
        assert_eq!(menu.tree.group_row(), 0);
        assert!(menu.hover_due(200, b, o));
        assert_eq!(menu.tree.group_row(), 1);
        let settings = Point(x + 12, y + 60);
        menu.motion(settings, b, o, 210, 200);
        for down in [true, false] {
            menu.pointer(settings, b, o, down);
        }
        assert_eq!(menu.tree.group_row(), 2);
        assert_eq!(menu.hover_deadline(), None);
        menu.motion(places, b, o, 220, 200);
        menu.key(KeyEvent {
            scancode: 0x150,
            pressed: true,
        });
        assert_eq!(menu.tree.group_row(), 3);
        assert!(!menu.hover_due(500, b, o));
    }

    /// The list from the first group with installed programs, which is open.
    fn menu_with(ids: &[&str]) -> Menu {
        let mut list = Box::new(List::EMPTY);
        for id in ids {
            let name = toren_gui_proto::installed::Name::clean(id.rsplit('/').next().unwrap());
            // As those that say so, and all of Windows.
            let opens = id.starts_with(WINDOWS) || id.ends_with("Editor");
            list.add(id, &name.unwrap(), opens);
        }
        let mut menu = Menu::new(true);
        menu.set_apps(Box::leak(list));
        menu.open();
        let is_theirs = |menu: &Menu| matches!(menu.tree.row_at(0), Some(Row::Installed(_)));
        for group in 0..menu.tree.group_count() {
            menu.tree.point_group(group);
            if is_theirs(&menu) {
                return menu;
            }
        }
        panic!("no group with installed programs");
    }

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
        assert_eq!(menu.confirm, None);
        assert!(menu.right_button(row(0), b, o, true) && menu.confirm.is_none());
        assert!(menu.right_button(row(0), b, o, false));
        assert_eq!(menu.confirm, Some(Question::Program(0)));
        assert_eq!((menu.lines().count(), menu.line_count()), (5, 5));
        for down in [true, false] {
            assert_eq!(menu.pointer(row(3), b, o, down), (true, None));
        }
        assert_eq!(menu.confirm, Some(Question::Remove(0)));
        let lines: Vec<_> = menu.lines().collect();
        let name = |line| matches!(line, Line::Installed { name, .. } if name == "Notepad++");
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
        menu.ask_about(0, Question::Remove);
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
        let program = |menu: &mut Menu| menu.ask_about(0, Question::Program);
        let start = |engine| (Some(MenuAction::Installed(0, Some(engine))), None);
        assert_eq!(answer(&program, 0), start(Engine::Wine));
        assert_eq!(answer(&program, 1), start(Engine::Proton));
        assert_eq!(answer(&program, 2), (None, Some(Question::Remove(0))));
        assert_eq!(answer(&program, 3), (None, None));
        let proton = Menu::ask_proton;
        let library = APPS.iter().position(|app| app.id == "library").unwrap();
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
        let ids = ["org.kde.Zoo", "windows.a/A", "windows.b/B"];
        let mut menu = menu_with(&ids);
        let names = |menu: &Menu| {
            let name = |line| match line {
                Line::Heading(text) | Line::Entry { label: text, .. } => String::from(text),
                Line::Installed { name, .. } => String::from(name),
            };
            menu.lines().map(name).collect::<Vec<_>>()
        };
        assert!(menu.ask_opener(Some(1)));
        assert!(menu.visible && menu.asks_opener() && !menu.opened);
        let own = APPS[1].label;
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
        let all = ["menu-open-question", "A", "a.b.Editor", "menu-power-cancel"];
        assert_eq!(names(&menu), all);
        // Nothing to choose from: only Toren's apps, or apps that open no files.
        assert!(!menu_with(&["org.kde.Zoo"]).ask_opener(Some(1)));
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
        let is_chosen = |line: &Line| matches!(line, Line::Installed { name, selected: true, .. } if *name == "P59");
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
        menu.set_apps(apps(&["Other"]));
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
        let row = terminal_row();
        menu.motion(
            Point(x + GROUPS_WIDTH + 4, y + row * ROW_HEIGHT + 8),
            b,
            o,
            220,
            200,
        );
        assert_eq!(menu.tree.row(), Some(row as usize));
        assert!(menu.visible && !menu.hover_due(500, b, o));
        assert_eq!(menu.tree.group_row(), 0);
        menu.motion(Point(x + 16, y + 36), b, o, 501, 200);
        menu.dismiss();
        assert_eq!(menu.hover_deadline(), None);
    }

    fn apps(names: &[&str]) -> &'static List {
        let mut list = Box::new(List::EMPTY);
        for name in names {
            let id = format!("org.example.{name}");
            let name = toren_gui_proto::installed::Name::clean(name).unwrap();
            assert!(list.add(&id, &name, false));
        }
        list.sort();
        Box::leak(list)
    }

    #[test]
    fn installed_programs_show_by_name_and_start() {
        let mut menu = Menu::new(true);
        menu.open();
        assert!(core::mem::take(&mut menu.opened));
        let (b, o) = (Menu::BUTTON, output(tall()));
        let before = menu.menu_rect(b, o);
        menu.set_apps(apps(&["Mines", "Calc"]));
        // The menu keeps its size, and the programs' group is the second.
        assert_eq!(menu.menu_rect(b, o), before);
        let Rect(x, y, ..) = before;
        let group = Point(x + 12, y + 36);
        let second = Point(x + GROUPS_WIDTH + 12, y + 36);
        for down in [true, false] {
            assert_eq!(menu.pointer(group, b, o, down).1, None);
        }
        let shown = |menu: &Menu| {
            let names = menu.lines().map(|line| match line {
                Line::Installed { name, .. } => name,
                _ => "-",
            });
            names.collect::<Vec<_>>()
        };
        assert_eq!(shown(&menu), ["Calc", "Mines"]);
        // The list changes under a press: nothing starts.
        menu.pointer(second, b, o, true);
        menu.set_apps(apps(&["Another", "Calc", "Mines"]));
        assert_eq!(menu.pointer(second, b, o, false).1, None);
        assert!(menu.visible);
        // The same list again leaves a press alone.
        menu.pointer(second, b, o, true);
        menu.set_apps(apps(&["Another", "Calc", "Mines"]));
        let (_, action) = menu.pointer(second, b, o, false);
        assert_eq!(action, Some(MenuAction::Installed(1, None)));
        assert_eq!(menu.apps.id(1), "org.example.Calc");
        assert!(!menu.visible);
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
    fn a_new_app_gets_a_free_slot() {
        // The pinned terminal gets slot 0; everything else the next free one.
        assert_eq!(launch_slot(0, |_| true), Some(0));
        assert_eq!(launch_slot(1, |_| true), Some(1));
        assert_eq!(launch_slot(0, |slot| slot != 0 && slot != 1), Some(2));
        assert_eq!(launch_slot(1, |_| false), None);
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
            // Power is the fourth group of the left pane.
            let group = Point(x + 2, y + 3 * ROW_HEIGHT + 2);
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
        // Settings is the third group; the toggle is its third entry (the
        // App permissions rows follow).
        for scancode in [0x14b, 0x150, 0x150, 0x14d, 0x150, 0x150] {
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
        // Below it, past the heading: one Permissions page per app, opened
        // by the powerbox, so the menu closes.
        menu.key(key(ENTER, false));
        menu.key(key(0x150, true));
        menu.key(key(0x150, false));
        let first = crate::apps::PERMISSION_ROWS[0];
        let crate::menu_tree::Row::Entry {
            label,
            target: crate::menu_tree::Target::Permissions(id),
            ..
        } = first
        else {
            panic!("not a permissions row");
        };
        assert_eq!(shown(&menu), Some((label, false)));
        let index = APPS.iter().position(|a| a.id == id).unwrap() as u32;
        assert_eq!(
            menu.key(key(ENTER, true)),
            (true, Some(MenuAction::Permissions { index }))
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
        }];
        let key = |scancode, pressed| KeyEvent { scancode, pressed };
        let mut menu = Menu::with_groups(MISSING, true);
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
        // The Terminal entry of Programs, in the right pane.
        let menu_top = panel - PANEL_GAP - menu_height();
        let terminal = terminal_row();
        let app = Point(
            TASK + GROUPS_WIDTH + 2,
            menu_top + terminal * ROW_HEIGHT + 2,
        );
        assert_eq!(
            menu.pointer(button, bottom_button(panel), output(panel), true),
            (true, None)
        );
        assert_eq!(
            menu.pointer(button, bottom_button(panel), output(panel), false),
            (true, None)
        );
        assert!(menu.visible);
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

    /// A Programs group with `apps` generated entries under headings, as
    /// a system with many app manifests has (ADR-0036).
    fn many_apps(apps: usize) -> &'static [crate::menu_tree::Group] {
        let mut rows = Vec::new();
        for i in 0..apps {
            if i % 10 == 0 {
                rows.push(Row::Heading("menu-heading-utility"));
            }
            let id: &'static str = Box::leak(format!("test-app-{i}").into_boxed_str());
            rows.push(crate::menu_tree::app("menu-app-test", id));
        }
        let rows: &'static [Row] = Box::leak(rows.into_boxed_slice());
        let mut groups: Vec<crate::menu_tree::Group> = vec![crate::menu_tree::Group {
            id: "programs",
            label: "menu-group-programs",
            rows,
        }];
        groups.extend(DEFAULT[1..].iter().map(|g| crate::menu_tree::Group {
            id: g.id,
            label: g.label,
            rows: g.rows,
        }));
        Box::leak(groups.into_boxed_slice())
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
        let groups = many_apps(60);
        let rows = groups[0].rows.len();
        for (width, height) in SCREENS {
            let output = Output { width, height };
            for button in [
                Menu::BUTTON,
                Rect(TASK, height - ROW_HEIGHT, TASK - 1, ROW_HEIGHT),
            ] {
                let mut menu = Menu::with_groups(groups, true);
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
        let groups = many_apps(40);
        let rows = groups[0].rows.len();
        let output = Output {
            width: 640,
            height: 480,
        };
        let button = Rect(TASK, 456, TASK - 1, ROW_HEIGHT);
        let mut menu = Menu::with_groups(groups, true);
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
        let target = (first..first + capacity)
            .find(|&i| matches!(groups[0].rows[i], Row::Entry { .. }))
            .unwrap();
        let point = Point(inside.0, rect.1 + (target - first) as u32 * ROW_HEIGHT + 2);
        menu.pointer(point, button, output, true);
        menu.pointer(point, button, output, false);
        assert_eq!(menu.tree.row(), Some(target));
        // The view stays where the wheel left it.
        assert_eq!(menu.first_line(capacity), first);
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
    fn the_default_menu_scrolls_only_when_it_does_not_fit() {
        let menu = Menu::new(true);
        let output = output(tall());
        let rect = menu.menu_rect(Menu::BUTTON, output);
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
