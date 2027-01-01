// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: its title bar with the path and the menu, the commands of a place
//! that has its own, the places beside the folder, and the line that answers
//! the user.

use crate::files::{APPS, Access, Ask, FOLDER, Files, Msg, Naming, PLACES, SYSTEM, Shown};
use crate::format::{self, Column, leaf, parent};
use crate::icons::{Icon, icon};
use crate::ids;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, EntryKind, Header, Length, List, MenuItem, MsgId, Role, SCROLL_BAR,
    SemanticRole, SystemLock, Text, button, column, label, list, menu, menu_item, menu_separator,
    region, row,
};

/// The sidebar with the room around its rows.
const SIDEBAR: u32 = 184;
const ROW: u32 = 32;
const MODIFIED: u32 = 150;
const KIND: u32 = 130;
const SIZE: u32 = 90;
/// Folders of the path that have a button; the ones above are behind Up.
const CRUMBS: usize = 4;

pub fn view(files: &Files) -> Element<'_, Msg> {
    let body = match files.access {
        Access::Open => folder(files),
        Access::Waiting => message(ids::OPENING, None),
        Access::Off => message(ids::ACCESS_OFF, Some(ids::ACCESS_OFF_HELP)),
        Access::Unavailable => message(ids::ACCESS_NONE, None),
    };
    let mut items = Vec::from_iter(command_row(files));
    items.push(body.fill());
    items.push(answer(files));
    row(vec![
        column(vec![sidebar(files).fill()])
            .padding(8)
            .length(Length::Fixed(SIDEBAR)),
        column(items).padding(8).spacing(6),
    ])
}

fn enabled<'a>(element: Element<'a, Msg>, on: bool, message: Msg) -> Element<'a, Msg> {
    if on {
        element.on_press(message)
    } else {
        element
    }
}

/// A square button with a drawing; without a message it cannot be pressed.
fn tool<'a>(name: MsgId, drawing: Icon, message: Option<Msg>) -> Element<'a, Msg> {
    let on = message.is_some();
    drawn(name, drawing, on, message)
}

/// The same for a button that may have something else to do: a menu.
fn drawn<'a>(name: MsgId, drawing: Icon, on: bool, message: Option<Msg>) -> Element<'a, Msg> {
    let role = if on { Role::Text } else { Role::TextDim };
    let mut button = region(0, 0.0, 0.0, 24.0, 24.0, Text::id(name))
        .role(SemanticRole::Button)
        .disabled(!on);
    if let Some(message) = message {
        button = button.on_press(message);
    }
    Element::from(icon(drawing, role).region(button))
        .padding(5)
        .length(Length::Fixed(34))
}

/// The title bar. The title is above the sidebar, and the path says what the window shows.
pub fn header(files: &Files) -> Header<'_, Msg> {
    let open = files.access == Access::Open;
    let mut items = vec![
        tool(
            ids::BACK,
            Icon::Back,
            (open && (files.shown != FOLDER || !files.back.is_empty())).then_some(Msg::Back),
        ),
        tool(
            ids::FORWARD,
            Icon::Forward,
            (open && !files.forward.is_empty()).then_some(Msg::Forward),
        ),
        tool(
            ids::UP,
            Icon::Up,
            (open && files.shown == FOLDER && !files.at_top()).then_some(Msg::Up),
        ),
    ];
    // The path, one button per folder.
    let mut crumbs = if files.looking() {
        vec![(Text::id(ids::PLACE_SYSTEM), 6, SYSTEM.to_vec())]
    } else {
        vec![(Text::id(ids::PLACE_HOME), 4, Vec::new())]
    };
    if files.shown != FOLDER {
        crumbs = Vec::new();
    } else if !files.at_top() {
        let cuts = (1..files.folder.len()).filter(|&i| files.folder[i] == b'/');
        let all: Vec<&[u8]> = cuts
            .map(|cut| &files.folder[..cut])
            .chain([&files.folder[..]])
            .collect();
        let hidden = all.len().saturating_sub(CRUMBS);
        for path in &all[hidden..] {
            let name = format::name(leaf(path));
            let width = name.chars().count() as u32;
            crumbs.push((Text::data(name), width, path.to_vec()));
        }
    }
    // A place that is no folder, such as the trash.
    let other = PLACES
        .iter()
        .find(|place| files.shown != FOLDER && place.shows == files.shown);
    let place = match other {
        Some(place) => place.icon,
        None if files.looking() => Icon::System,
        None => Icon::Home,
    };
    // What the path starts with, on the field that it is in.
    let mut path_row = vec![
        Element::from(icon(place, Role::Accent))
            .padding(9)
            .length(Length::Fixed(34)),
    ];
    if let Some(place) = other {
        path_row.push(label(Text::id(place.label)).align(Align::Start).truncate());
    }
    for (text, chars, path) in crumbs {
        let here = path == files.folder;
        path_row.push(
            button(text)
                .flat()
                .truncate()
                .selected(here)
                .on_press(Msg::Go(path))
                .length(Length::Fixed((28 + chars * 10).clamp(56, 170))),
        );
    }
    path_row.push(label(Text::data("")).fill()); // i18n: data (the empty rest)
    items.push(row(path_row).spacing(4).panel().fill());
    Header::new()
        .start(items)
        .end(vec![menu_button(files)])
        .sidebar(SIDEBAR)
}

/// A command, and the keys that do the same.
struct Command {
    name: MsgId,
    keys: Option<MsgId>,
    on: bool,
    message: Msg,
}

fn command(name: MsgId, on: bool, message: Msg) -> Command {
    Command {
        name,
        keys: None,
        on,
        message,
    }
}

impl Command {
    fn keys(self, keys: MsgId) -> Self {
        Self {
            keys: Some(keys),
            ..self
        }
    }
}

/// What the user can do in the place that is shown.
#[derive(Default)]
struct Commands {
    /// With the selected entry.
    entry: Vec<Command>,
    /// With the place itself.
    place: Vec<Command>,
}

fn commands(files: &Files) -> Commands {
    if files.access != Access::Open || files.shown == Shown::Network {
        return Commands::default();
    }
    if files.shown == Shown::Trash {
        let ready = files.trash_ready();
        let chosen = ready && files.chosen_thrown().is_some();
        return Commands {
            entry: vec![
                command(ids::RESTORE, chosen, Msg::Restore),
                command(ids::REMOVE_FOR_GOOD, chosen, Msg::RemoveForGood).keys(ids::KEYS_REMOVE),
            ],
            place: vec![command(
                ids::EMPTY_TRASH,
                ready && !files.thrown.is_empty(),
                Msg::Empty,
            )],
        };
    }
    if files.shown == Shown::Saved {
        let chosen = files.may_undo() && files.chosen_state().is_some();
        return Commands {
            entry: vec![command(ids::GO_BACK, chosen, Msg::Undo)],
            place: vec![command(ids::CANCEL, true, Msg::Back)],
        };
    }
    if files.looking() || files.closed() {
        return match files.lock {
            SystemLock::Locked => {
                let name = match files.looking() {
                    true => ids::SYSTEM_UNLOCK,
                    false => ids::APPS_UNLOCK,
                };
                Commands {
                    entry: Vec::new(),
                    place: vec![command(name, files.may_unlock(), Msg::Unlock)],
                }
            }
            SystemLock::Waits(_) => Commands {
                entry: Vec::new(),
                place: vec![command(ids::CANCEL, true, Msg::Lock)],
            },
            SystemLock::Unlocked(_) => {
                let mut place = vec![command(ids::UNDO_CHANGES, files.may_undo(), Msg::Saved)];
                if files.saved.skipped {
                    place.push(command(ids::USE_AGAIN, files.may_undo(), Msg::UseAgain));
                }
                place.push(command(ids::LOCK_NOW, true, Msg::Lock));
                Commands {
                    entry: vec![
                        command(ids::REPLACE, files.may_replace(), Msg::Replace),
                        command(
                            ids::RESTORE_ORIGINAL,
                            files.may_restore_original(),
                            Msg::RestoreOriginal,
                        ),
                    ],
                    place,
                }
            }
        };
    }
    let ready = files.ready();
    let chosen = files.chosen().is_some();
    let mut place = vec![
        command(ids::NEW_FOLDER, ready, Msg::NewFolder).keys(ids::KEYS_NEW_FOLDER),
        command(ids::NEW_DOCUMENT, ready, Msg::NewDocument),
        command(ids::PASTE, ready && files.clip.is_some(), Msg::Paste).keys(ids::KEYS_PASTE),
    ];
    if files.private() {
        place.push(command(ids::LOCK_NOW, true, Msg::Lock));
    }
    let start = match files.may_start_in_wine() {
        true => ids::START_WINDOWS,
        false => ids::START_FILE,
    };
    Commands {
        entry: vec![
            command(ids::OPEN_WITH, files.may_open_with(), Msg::OpenWith),
            command(start, files.may_start(), Msg::Start),
            command(ids::RENAME, ready && chosen, Msg::Rename).keys(ids::KEYS_RENAME),
            command(ids::CUT, ready && chosen, Msg::Cut).keys(ids::KEYS_CUT),
            command(ids::COPY, files.may_copy() && chosen, Msg::Copy).keys(ids::KEYS_COPY),
            command(ids::REMOVE, ready && chosen, Msg::Remove).keys(ids::KEYS_REMOVE),
        ],
        place,
    }
}

/// The commands that only this place has, as buttons: they say what it is
/// for. What works in every folder is in the menus alone.
fn command_row(files: &Files) -> Option<Element<'_, Msg>> {
    let Commands { mut entry, place } = commands(files);
    entry.extend(place);
    if files.shown == FOLDER && !files.looking() && !files.closed() {
        entry.retain(|command| matches!(command.message, Msg::Lock));
    }
    let button = |command: Command| {
        enabled(
            button(Text::id(command.name)).truncate(),
            command.on,
            command.message,
        )
    };
    let buttons: Vec<_> = entry.into_iter().map(button).collect();
    (!buttons.is_empty()).then(|| row(buttons).spacing(4))
}

fn items(commands: Vec<Command>) -> Vec<MenuItem<Msg>> {
    let item = |command: Command| {
        let mut item = menu_item(Text::id(command.name));
        if let Some(keys) = command.keys {
            item = item.keys(Text::id(keys));
        }
        match command.on {
            true => item.on_press(command.message),
            false => item,
        }
    };
    commands.into_iter().map(item).collect()
}

/// Every command in one menu, for who has no second button on the pointer.
fn menu_button(files: &Files) -> Element<'_, Msg> {
    let Commands { entry, place } = commands(files);
    if entry.is_empty() && place.is_empty() {
        return drawn(ids::MENU, Icon::Menu, false, None);
    }
    let mut all = items(entry);
    if !all.is_empty() {
        all.push(menu_separator());
    }
    all.extend(items(place));
    all.push(menu_separator());
    let refresh = command(ids::REFRESH, true, Msg::Refresh).keys(ids::KEYS_REFRESH);
    all.extend(items(vec![refresh]));
    drawn(ids::MENU, Icon::Menu, true, None).popup(menu(all))
}

/// The menu of the selected entry, and that of the place.
pub fn menus(files: &Files) -> (Vec<MenuItem<Msg>>, Vec<MenuItem<Msg>>) {
    let Commands { mut entry, place } = commands(files);
    if let Some(index) = files.selected {
        entry.insert(0, command(ids::OPEN, true, Msg::Open(index)));
    }
    (items(entry), items(place))
}

/// What the menu of the desktop has besides.
pub fn desktop_items(files: &Files) -> [MenuItem<Msg>; 2] {
    let shortcut = menu_item(Text::id(ids::NEW_SHORTCUT));
    let shortcut = match files.ready() {
        true => shortcut.on_press(Msg::NewShortcut),
        false => shortcut,
    };
    let show = menu_item(Text::id(ids::SHOW_IN_FILES)).on_press(Msg::ShowInFiles);
    [shortcut, show]
}

/// The list of a place with its menus: of the selected entry, and of the
/// place on the empty part.
fn with_menus<'a>(files: &Files, mut entries: List<'a, Msg>) -> Element<'a, Msg> {
    let Commands { entry, place } = commands(files);
    if !entry.is_empty() {
        entries = entries.row_menu(menu(items(entry)));
    }
    Element::from(entries)
        .flat()
        .context_menu(menu(items(place)))
        .id("files")
}

fn sidebar(files: &Files) -> Element<'_, Msg> {
    let places = list(PLACES.len(), |index| {
        let place = &PLACES[index];
        let (role, text) = match place.shows {
            Shown::Network => (Role::TextDim, Role::TextDim),
            _ => (Role::Accent, Role::Text),
        };
        row(vec![
            Element::from(icon(place.icon, role))
                .padding(4)
                .length(Length::Fixed(28)),
            label(Text::id(place.label))
                .align(Align::Start)
                .color(text)
                .truncate(),
        ])
        .spacing(4)
    })
    .row_height(ROW)
    .name(Text::id(ids::PLACES))
    .selected(files.place())
    .on_select(Msg::Place);
    Element::from(places).flat()
}

fn message<'a>(text: MsgId, help: Option<MsgId>) -> Element<'a, Msg> {
    let mut items = vec![
        label(Text::data("")).fill(), // i18n: data (space above)
        label(Text::id(text)).size(toren_gui::app::TextSize::Title),
    ];
    if let Some(help) = help {
        items.push(label(Text::id(help)).color(Role::TextDim));
    }
    if ![ids::OPENING, ids::NETWORK_LATER, ids::APPS_CLOSED].contains(&text) {
        items.push(button(Text::id(ids::TRY_AGAIN)).on_press(Msg::Retry));
    }
    items.push(label(Text::data("")).fill()); // i18n: data (space below)
    column(items).spacing(8)
}

/// The list with its headings: the open folder, or the trash.
fn folder(files: &Files) -> Element<'_, Msg> {
    if files.shown == Shown::Network {
        return message(ids::NETWORK_LATER, Some(ids::NETWORK_LATER_HELP));
    }
    if files.closed() {
        return message(ids::APPS_CLOSED, Some(ids::APPS_CLOSED_HELP));
    }
    if files.shown == Shown::Saved {
        return states(files);
    }
    let trash = files.shown == Shown::Trash;
    let (order, descending) = files.order();
    let heading = |name: MsgId, sorts: Column, width: Option<u32>| {
        let mut items = vec![
            button(Text::id(name))
                .padding(3)
                .align(Align::Start)
                .flat()
                .color(Role::TextDim)
                .truncate()
                .on_press(Msg::Sort(sorts)),
        ];
        if order == sorts {
            let (mark, text) = match descending {
                false => (Icon::Ascending, ids::ASCENDING),
                true => (Icon::Descending, ids::DESCENDING),
            };
            items.push(
                Element::from(
                    icon(mark, Role::Accent).region(
                        region(0, 0.0, 0.0, 24.0, 24.0, Text::id(text))
                            .role(SemanticRole::Button)
                            .on_press(Msg::Sort(sorts)),
                    ),
                )
                .padding(2)
                .length(Length::Fixed(20)),
            );
        }
        let heading = row(items);
        match width {
            Some(width) => heading.length(Length::Fixed(width)),
            None => heading,
        }
    };
    let headings = row(vec![
        heading(ids::NAME, Column::Name, None),
        heading(
            if trash { ids::REMOVED } else { ids::MODIFIED },
            Column::Modified,
            Some(MODIFIED),
        ),
        heading(
            if trash { ids::WAS_IN } else { ids::KIND },
            Column::Kind,
            Some(KIND),
        ),
        heading(ids::SIZE, Column::Size, Some(SIZE + SCROLL_BAR)),
    ])
    .spacing(4);
    let count = if trash {
        files.thrown.len()
    } else {
        files.entries.len()
    };
    let entries = list(count, move |index| {
        let (entry, kind) = if trash {
            let thrown = &files.thrown[index];
            let was_in = match parent(&thrown.from) {
                b"" => Text::id(ids::PLACE_HOME),
                folder => Text::data(format::name(folder)),
            };
            (&thrown.entry, was_in)
        } else {
            let entry = &files.entries[index];
            let kind = match files.changed(&entry.name) {
                Some(true) => Text::id(ids::KIND_OWN),
                Some(false) => Text::id(ids::KIND_OWN_ASIDE),
                None => format::kind(entry),
            };
            (entry, kind)
        };
        let folder = entry.kind == EntryKind::Folder;
        let cell = |text: Text, width: u32, align: Align| {
            label(text)
                .align(align)
                .truncate()
                .length(Length::Fixed(width))
        };
        let size = if folder {
            Text::data("") // i18n: data (a folder has no size)
        } else {
            format::size(entry.size)
        };
        row(vec![
            Element::from(icon(
                Icon::Entry(entry.kind),
                if folder { Role::Accent } else { Role::Text },
            ))
            .padding(4)
            .length(Length::Fixed(ROW)),
            label(Text::data(format::name(&entry.name)))
                .align(Align::Start)
                .truncate(),
            cell(
                Text::data(format::time(entry.modified_ns)),
                MODIFIED,
                Align::Start,
            ),
            cell(kind, KIND, Align::Start),
            cell(size, SIZE, Align::End),
        ])
        .spacing(4)
    })
    .row_height(ROW)
    .name(Text::id(if trash {
        ids::TRASH_CONTENTS
    } else {
        ids::CONTENTS
    }))
    .selected(files.selected)
    .on_select(Msg::Select)
    .on_activate(Msg::Open);
    column(vec![headings, with_menus(files, entries)]).spacing(4)
}

/// What the system's changes can go back to.
fn states(files: &Files) -> Element<'_, Msg> {
    let states: Vec<(u64, u64)> = files.states().collect();
    let entries = list(states.len(), move |index| {
        let text = match states[index] {
            (0, _) => Text::id(ids::STATE_ORIGINAL),
            (_, at) => Text::id(ids::STATE_AT).with("time", format::time(at)),
        };
        label(text).align(Align::Start).padding(8).truncate()
    })
    .row_height(ROW)
    .name(Text::id(ids::STATES))
    .selected(files.selected)
    .on_select(Msg::Select)
    .on_activate(Msg::Open);
    column(vec![
        label(Text::id(ids::STATES))
            .align(Align::Start)
            .color(Role::TextDim)
            .truncate()
            .length(Length::Fixed(ROW)),
        with_menus(files, entries),
    ])
    .spacing(4)
}

/// What the user is asked, with the buttons that answer it.
fn question<'a>(asked: Element<'a, Msg>, yes: MsgId, on: bool) -> Element<'a, Msg> {
    let answer = |name: MsgId, on: bool, message: Msg| {
        enabled(button(Text::id(name)).truncate(), on, message).length(Length::Fixed(110))
    };
    row(vec![
        asked,
        answer(yes, on, Msg::Confirm),
        answer(ids::CANCEL, true, Msg::Cancel),
    ])
    .spacing(6)
}

/// The bottom line: the question that waits, the work that runs, the answer
/// to what the user did, or what is selected.
pub fn answer(files: &Files) -> Element<'_, Msg> {
    let line = |text: Text, role: Role| {
        label(text)
            .align(Align::Start)
            .color(role)
            .truncate()
            .status()
    };
    // A name that was refused says why above the field.
    let refused = match &files.notice {
        Some((text, true)) if files.ask.is_some() => Some(line(text.clone(), Role::Error)),
        _ => None,
    };
    let mut items: Vec<Element<'_, Msg>> = refused.into_iter().collect();
    items.push(match (&files.ask, &files.job, &files.notice) {
        (Some(Ask::Name { what, text }), ..) => {
            let (id, yes) = match what {
                Naming::Old(_) => (ids::RENAME_TO, ids::RENAME),
                Naming::NewFolder => (ids::NEW_FOLDER_NAME, ids::CREATE),
                Naming::NewDocument => (ids::NEW_DOCUMENT_NAME, ids::CREATE),
            };
            // The end is where the user types, so a long name loses its start.
            let shown = format::name(text.as_bytes());
            let skip = shown.chars().count().saturating_sub(44);
            let mut end: alloc::string::String = shown.chars().skip(skip).collect();
            if skip > 0 {
                end.insert(0, '…');
            }
            let field = line(Text::id(id).with("name", end), Role::TextBright);
            question(field, yes, !text.is_empty())
        }
        (Some(Ask::Remove { name, kind }), ..) => {
            let id = match kind {
                EntryKind::Folder => ids::REMOVE_FOLDER,
                _ => ids::REMOVE_FILE,
            };
            let text = Text::id(id).with("name", format::name(name));
            question(line(text, Role::Warning), ids::REMOVE_FOR_GOOD, true)
        }
        (Some(Ask::Purge { name, ids: purged }), ..) => {
            let text = match name {
                Some(name) => Text::id(ids::REMOVE_FILE).with("name", format::name(name)),
                None => Text::id(ids::EMPTY_QUESTION).with("n", purged.len() as i64),
            };
            question(line(text, Role::Warning), ids::REMOVE_FOR_GOOD, true)
        }
        (Some(Ask::Undo { state, later }), ..) => {
            let text = match state {
                (0, _) => Text::id(ids::UNDO_ALL_QUESTION),
                (_, at) => Text::id(match later {
                    true => ids::UNDO_LATER_QUESTION,
                    false => ids::UNDO_QUESTION,
                })
                .with("time", format::time(*at)),
            };
            question(line(text, Role::Warning), ids::GO_BACK, true)
        }
        (None, Some(job), _) => row(vec![
            line(
                Text::id(job.label).with("n", job.work.done as i64),
                Role::Text,
            ),
            button(Text::id(ids::STOP))
                .on_press(Msg::Cancel)
                .length(Length::Fixed(110)),
        ])
        .spacing(6),
        (None, None, Some((text, error))) => {
            line(text.clone(), if *error { Role::Error } else { Role::Text })
        }
        (None, None, None) if files.access == Access::Open && files.shown != Shown::Network => {
            let trash = files.shown == Shown::Trash;
            let count = if trash {
                files.thrown.len()
            } else {
                files.entries.len()
            };
            let text = match count {
                _ if files.shown == Shown::Saved => Text::id(ids::STATES_HELP),
                _ if files.saved.skipped && files.looking() && files.lock == SystemLock::Locked => {
                    Text::id(ids::SYSTEM_SKIPPED)
                }
                _ if files.closed() => match files.lock {
                    SystemLock::Waits(_) => Text::id(ids::SYSTEM_WAITS),
                    _ => Text::data(""), // i18n: data (the window says it)
                },
                0 if files.private() && files.folder == APPS => Text::id(ids::APPS_EMPTY),
                0 if trash => Text::id(ids::TRASH_IS_EMPTY),
                0 if files.looking() => Text::id(ids::SYSTEM_EMPTY),
                0 => Text::id(ids::EMPTY),
                _ if files.private() => {
                    let left = match files.lock {
                        SystemLock::Unlocked(seconds) => seconds,
                        _ => 0,
                    };
                    Text::id(ids::APPS_OPEN).with("n", i64::from(left.div_ceil(60)))
                }
                _ if files.looking() && files.lock != SystemLock::Locked => match files.lock {
                    SystemLock::Unlocked(seconds) => {
                        Text::id(ids::SYSTEM_OPEN).with("n", i64::from(seconds.div_ceil(60)))
                    }
                    _ => Text::id(ids::SYSTEM_WAITS),
                },
                count if files.looking() => Text::id(ids::SYSTEM_ITEMS).with("n", count as i64),
                count => Text::id(ids::ITEMS).with("n", count as i64),
            };
            line(text, Role::Text)
        }
        _ => line(Text::data(""), Role::TextDim), // i18n: data (nothing to say)
    });
    column(items).spacing(4).length(Length::Shrink)
}
