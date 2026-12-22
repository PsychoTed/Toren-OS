// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: the bar with the path, the commands, the places beside the
//! folder, and the line that answers the user.

use crate::files::{Access, Ask, Files, Msg, PLACES, leaf};
use crate::format::{self, Column};
use crate::icons::{Icon, icon};
use crate::ids;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, EntryKind, Length, MsgId, Role, SCROLL_BAR, SemanticRole, Text, button, column,
    label, list, region, row,
};

const SIDEBAR: u32 = 176;
const ROW: u32 = 28;
const MODIFIED: u32 = 150;
const KIND: u32 = 120;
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
    let mut items = vec![bar(files), commands(files)];
    items.push(
        row(vec![sidebar(files).length(Length::Fixed(SIDEBAR)), body])
            .spacing(8)
            .fill(),
    );
    items.push(answer(files));
    column(items).padding(8).spacing(6)
}

fn enabled<'a>(element: Element<'a, Msg>, on: bool, message: Msg) -> Element<'a, Msg> {
    if on {
        element.on_press(message)
    } else {
        element
    }
}

/// A square button with a drawing.
fn tool<'a>(name: MsgId, drawing: Icon, on: bool, message: Msg) -> Element<'a, Msg> {
    let role = if on { Role::Text } else { Role::TextDim };
    let mut button = region(0, 0.0, 0.0, 24.0, 24.0, Text::id(name))
        .role(SemanticRole::Button)
        .disabled(!on);
    if on {
        button = button.on_press(message);
    }
    Element::from(icon(drawing, role).region(button))
        .padding(4)
        .length(Length::Fixed(36))
}

fn bar(files: &Files) -> Element<'_, Msg> {
    let open = files.access == Access::Open;
    let mut items = vec![
        tool(
            ids::BACK,
            Icon::Back,
            open && (files.network || !files.back.is_empty()),
            Msg::Back,
        ),
        tool(
            ids::FORWARD,
            Icon::Forward,
            open && !files.forward.is_empty(),
            Msg::Forward,
        ),
        tool(
            ids::UP,
            Icon::Up,
            open && !files.network && !files.folder.is_empty(),
            Msg::Up,
        ),
        tool(ids::REFRESH, Icon::Refresh, open, Msg::Refresh),
    ];
    // The path, one button per folder.
    let mut crumbs = vec![(Text::id(ids::PLACE_HOME), 4, Vec::new())];
    if files.network {
        crumbs = Vec::new();
    } else if !files.folder.is_empty() {
        let cuts = (0..files.folder.len()).filter(|&i| files.folder[i] == b'/');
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
    for (text, chars, path) in crumbs {
        let here = path == files.folder;
        items.push(
            button(text)
                .truncate()
                .selected(here)
                .on_press(Msg::Go(path))
                .length(Length::Fixed((28 + chars * 10).clamp(56, 170))),
        );
    }
    items.push(label(Text::data("")).fill()); // i18n: data (the empty rest)
    row(items).spacing(4).length(Length::Fixed(38))
}

fn commands(files: &Files) -> Element<'_, Msg> {
    let ready = files.ready();
    let chosen = files.chosen().is_some();
    row([
        (ids::NEW_FOLDER, ready, Msg::NewFolder),
        (ids::RENAME, ready && chosen, Msg::Rename),
        (ids::CUT, ready && chosen, Msg::Cut),
        (ids::COPY, files.job.is_none() && chosen, Msg::Copy),
        (ids::PASTE, ready && files.clip.is_some(), Msg::Paste),
        (ids::REMOVE, ready && chosen, Msg::Remove),
    ]
    .into_iter()
    .map(|(name, on, message)| enabled(button(Text::id(name)).truncate(), on, message))
    .collect())
    .spacing(4)
}

fn sidebar(files: &Files) -> Element<'_, Msg> {
    list(PLACES.len(), |index| {
        let place = &PLACES[index];
        let role = match place.folder {
            Some(_) => Role::Accent,
            None => Role::TextDim,
        };
        row(vec![
            Element::from(icon(place.icon, role))
                .padding(4)
                .length(Length::Fixed(28)),
            label(Text::id(place.label))
                .align(Align::Start)
                .color(if place.folder.is_some() {
                    Role::Text
                } else {
                    Role::TextDim
                })
                .truncate(),
        ])
        .spacing(4)
    })
    .row_height(ROW + 4)
    .name(Text::id(ids::PLACES))
    .selected(files.place())
    .on_select(Msg::Place)
    .into()
}

fn message<'a>(text: MsgId, help: Option<MsgId>) -> Element<'a, Msg> {
    let mut items = vec![
        label(Text::data("")).fill(), // i18n: data (space above)
        label(Text::id(text)).size(toren_gui::app::TextSize::Title),
    ];
    if let Some(help) = help {
        items.push(label(Text::id(help)).color(Role::TextDim));
    }
    if text != ids::OPENING && text != ids::NETWORK_LATER {
        items.push(button(Text::id(ids::TRY_AGAIN)).on_press(Msg::Retry));
    }
    items.push(label(Text::data("")).fill()); // i18n: data (space below)
    column(items).spacing(8)
}

fn folder(files: &Files) -> Element<'_, Msg> {
    if files.network {
        return message(ids::NETWORK_LATER, Some(ids::NETWORK_LATER_HELP));
    }
    let heading = |name: MsgId, sorts: Column, width: Option<u32>| {
        let mut items = vec![
            button(Text::id(name))
                .padding(3)
                .align(Align::Start)
                .truncate()
                .on_press(Msg::Sort(sorts)),
        ];
        if files.column == sorts {
            let (mark, text) = match files.descending {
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
        heading(ids::MODIFIED, Column::Modified, Some(MODIFIED)),
        heading(ids::KIND, Column::Kind, Some(KIND)),
        heading(ids::SIZE, Column::Size, Some(SIZE + SCROLL_BAR)),
    ])
    .spacing(4);
    let entries = list(files.entries.len(), |index| {
        let entry = &files.entries[index];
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
            cell(format::kind(entry), KIND, Align::Start),
            cell(size, SIZE, Align::End),
        ])
        .spacing(4)
    })
    .row_height(ROW)
    .name(Text::id(ids::CONTENTS))
    .selected(files.selected)
    .on_select(Msg::Select)
    .on_activate(Msg::Open);
    column(vec![headings, Element::from(entries).id("files")]).spacing(4)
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
fn answer(files: &Files) -> Element<'_, Msg> {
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
        (Some(Ask::Name { old, text }), ..) => {
            let id = match old {
                Some(_) => ids::RENAME_TO,
                None => ids::NEW_FOLDER_NAME,
            };
            // The end is where the user types, so a long name loses its start.
            let shown = format::name(text.as_bytes());
            let skip = shown.chars().count().saturating_sub(44);
            let mut end: alloc::string::String = shown.chars().skip(skip).collect();
            if skip > 0 {
                end.insert(0, '…');
            }
            let yes = if old.is_some() {
                ids::RENAME
            } else {
                ids::CREATE
            };
            let field = line(Text::id(id).with("name", end), Role::TextBright);
            question(field, yes, !text.is_empty())
        }
        (Some(Ask::Remove { name, kind }), ..) => {
            let id = match kind {
                EntryKind::Folder => ids::REMOVE_FOLDER,
                _ => ids::REMOVE_FILE,
            };
            let text = Text::id(id).with("name", format::name(name));
            question(line(text, Role::Warning), ids::REMOVE, true)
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
        (None, None, None) if files.access == Access::Open && !files.network => {
            let text = match files.entries.len() {
                0 => Text::id(ids::EMPTY),
                count => Text::id(ids::ITEMS).with("n", count as i64),
            };
            line(text, Role::Text)
        }
        _ => line(Text::data(""), Role::TextDim), // i18n: data (nothing to say)
    });
    column(items).spacing(4).length(Length::Shrink)
}
