// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files as the desktop itself (ADR-0081): what is in the folder Desktop, as icons over the background, with the same
//! menus as in a window. Questions and answers come in a strip at the bottom.

use crate::files::{Access, Files, Msg, Seen, without_ending};
use crate::format;
use crate::ids;
use crate::view;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::Size;
use toren_gui::app::{
    Align, Button, Canvas, Element, EntryKind, Length, Paint, Path, Pointer, Role, SemanticRole,
    Text, TextStyle, canvas, column, label, menu, path, region, row,
};

/// The folder on the disk, below the home.
pub const FOLDER: &[u8] = b"Desktop";
/// The room of an icon with its name, and around all of them.
const CELL: (f32, f32) = (104.0, 96.0);
const EDGE: f32 = 8.0;
const LINE: f32 = 17.0;
/// How wide a line of a name may be.
const WIDEST: u32 = 98;
const STRIP: usize = 64;
const STRIP_WIDTH: u32 = 640;
/// The region after the last entry that fits: the rest of them, in a window.
const MORE: u32 = u32::MAX;

/// How many columns and rows fit.
fn grid(size: Size) -> (usize, usize) {
    let fit = |length: usize, cell: f32| ((length as f32 - 2.0 * EDGE) / cell) as usize;
    (
        fit(size.width, CELL.0).max(1),
        fit(size.height, CELL.1).max(1),
    )
}

pub fn view(files: &Files, size: Size) -> Element<'_, Msg> {
    let asks = files.ask.is_some() || files.job.is_some() || files.notice.is_some();
    let strip = if asks { STRIP } else { 0 };
    let room = Size {
        height: size.height.saturating_sub(strip).max(1),
        ..size
    };
    let mut items = vec![icons(files, room)];
    if asks {
        let side = || label(Text::data("")).fill(); // i18n: data (the background beside it)
        let strip = column(vec![view::answer(files)]).padding(6).panel();
        let strip = row(vec![
            side(),
            strip.length(Length::Fixed(
                STRIP_WIDTH.min(u32::try_from(size.width).unwrap_or(STRIP_WIDTH)),
            )),
            side(),
        ]);
        items.push(strip.length(Length::Fixed(STRIP as u32)));
    }
    column(items)
}

fn icons(files: &Files, size: Size) -> Element<'_, Msg> {
    let mut drawing =
        canvas(size.width as f32, size.height as f32).name(Text::id(ids::DESKTOP_CONTENTS));
    if files.access != Access::Open {
        return drawing.into();
    }
    let (columns, rows) = grid(size);
    let room = columns * rows;
    let shown = match files.entries.len() {
        all if all <= room => all,
        _ => room - 1,
    };
    // Down first, as people know it from other systems.
    let corner = |at: usize| {
        (
            EDGE + (at / rows) as f32 * CELL.0,
            EDGE + (at % rows) as f32 * CELL.1,
        )
    };
    for (at, entry) in files.entries[..shown].iter().enumerate() {
        let chosen = files.selected == Some(at);
        let seen = files.shortcuts.get(&entry.name);
        let name = match seen {
            Some(_) => without_ending(&entry.name).unwrap_or(&entry.name),
            None => &entry.name,
        };
        let name = format::name(name);
        drawing = cell(drawing, corner(at), (entry.kind, seen), &name, chosen);
        let (x, y) = corner(at);
        let entry = region(at as u32, x, y, CELL.0, CELL.1, Text::data(name))
            .role(SemanticRole::Button)
            .selected(chosen)
            .on_activate(Msg::Open(at));
        drawing = drawing.region(entry);
    }
    let rest = files.entries.len() - shown;
    if rest > 0 {
        let (x, y) = corner(shown);
        let text = Text::id(ids::MORE_ENTRIES).with("n", rest as i64);
        drawing = plate(drawing, x, y + CELL.1 / 2.0 - LINE, 1);
        drawing = drawing
            .text(
                x,
                y + CELL.1 / 2.0 - LINE,
                CELL.0,
                LINE,
                text.clone(),
                TextStyle::new(13.0, Role::TextBright).align(Align::Center),
            )
            .region(
                region(MORE, x, y, CELL.0, CELL.1, text)
                    .role(SemanticRole::Button)
                    .on_activate(Msg::ShowInFiles),
            );
    }
    let pressed = |region: Option<u32>| match region {
        Some(MORE) | None => Msg::Unselect,
        Some(at) => Msg::Select(at as usize),
    };
    drawing = drawing
        .on_pointer(move |pointer| match pointer.event {
            Pointer::Press(Button::Primary | Button::Secondary) => Some(pressed(pointer.region)),
            _ => None,
        })
        .on_focus(move |region| pressed(Some(region)));
    let (entry, mut place) = view::menus(files);
    place.extend(view::desktop_items(files));
    let chosen = files.chosen().is_some();
    Element::from(drawing)
        .context_menu(menu(if chosen { entry } else { place }))
        .id("files")
        .fill()
}

/// What the text lies on, so that it can be read on any background.
fn plate(c: Canvas<Msg>, x: f32, y: f32, lines: usize) -> Canvas<Msg> {
    let height = lines as f32 * LINE;
    let paint = Paint::role(Role::Background).alpha(176);
    c.rounded_rect(x + 2.0, y, CELL.0 - 4.0, height + 2.0, 6.0, paint)
}

fn cell(
    mut c: Canvas<Msg>,
    (x, y): (f32, f32),
    (kind, seen): (EntryKind, Option<&Seen>),
    name: &str,
    chosen: bool,
) -> Canvas<Msg> {
    if chosen {
        let paint = Paint::role(Role::Accent).alpha(96);
        c = c.rounded_rect(x, y, CELL.0, CELL.1, 8.0, paint);
    }
    let (left, top) = (x + (CELL.0 - 48.0) / 2.0, y + 2.0);
    c = match seen.map(|seen| &seen.picture) {
        Some(Some(image)) => c.image(left, top, 48.0, 48.0, image),
        _ => picture(c, left, top, kind),
    };
    if seen.is_some() {
        c = arrow(c, left, top + 32.0);
    }
    let lines = lines(name);
    let top = y + 52.0;
    c = plate(c, x, top, lines.len());
    for (at, line) in lines.into_iter().enumerate() {
        let style = TextStyle::new(13.0, Role::TextBright).align(Align::Center);
        let y = top + at as f32 * LINE;
        c = c.text(x, y, CELL.0, LINE, Text::data(line), style);
    }
    c
}

/// 48 units square. Filled, unlike the small ones in a window: there is a picture behind them.
fn picture(c: Canvas<Msg>, x: f32, y: f32, kind: EntryKind) -> Canvas<Msg> {
    let shape = |points: &[(f32, f32)]| -> Path {
        let mut points = points.iter().map(|(px, py)| (x + px * 2.0, y + py * 2.0));
        let first = points.next().unwrap_or((x, y));
        let start = path().move_to(first.0, first.1);
        points
            .fold(start, |path, (x, y)| path.line_to(x, y))
            .close()
    };
    let rim = Paint::role(Role::Background).alpha(160);
    if kind == EntryKind::Folder {
        let folder = shape(&[
            (2.5, 5.0),
            (9.0, 5.0),
            (11.5, 7.5),
            (21.5, 7.5),
            (21.5, 19.5),
            (2.5, 19.5),
        ]);
        let front = shape(&[(2.5, 10.0), (21.5, 10.0), (21.5, 10.7), (2.5, 10.7)]);
        return c
            .fill_path(folder.clone(), Role::Accent)
            .fill_path(front, Role::Background)
            .stroke_path(folder, 1.2, rim);
    }
    let sheet = shape(&[
        (5.0, 2.5),
        (14.5, 2.5),
        (19.0, 7.0),
        (19.0, 21.5),
        (5.0, 21.5),
    ]);
    let fold = shape(&[(14.5, 2.5), (14.5, 7.0), (19.0, 7.0)]);
    let mut c = c
        .fill_path(sheet.clone(), Role::TextBright)
        .stroke_path(sheet, 1.2, rim)
        .fill_path(fold, Role::TextDim);
    for (line, end) in [(11.0, 16.0), (14.0, 16.0), (17.0, 13.0)] {
        let (y, end) = (y + line * 2.0, x + end * 2.0);
        c = c.line(x + 16.0, y, end, y, 2.0, Role::TextDim);
    }
    c
}

/// What tells a shortcut from a file, whatever its picture is. 16 units square.
fn arrow(c: Canvas<Msg>, x: f32, y: f32) -> Canvas<Msg> {
    let line = path().move_to(x + 4.5, y + 11.5).line_to(x + 11.0, y + 5.0);
    let head = path()
        .move_to(x + 6.0, y + 4.5)
        .line_to(x + 11.5, y + 4.5)
        .line_to(x + 11.5, y + 10.0);
    c.rounded_rect(x, y, 16.0, 16.0, 4.0, Role::TextBright)
        .stroke_path(line, 1.8, Role::Background)
        .stroke_path(head, 1.8, Role::Background)
}

/// About how wide a character is in the system's font at the size of the names. Only to choose where a line ends.
fn width(ch: char) -> u32 {
    match ch {
        'i' | 'j' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '|' | ' ' | '!' => 4,
        'f' | 'r' | 't' | '(' | ')' | '-' => 5,
        'm' | 'w' | 'M' | 'W' | '@' | '…' => 12,
        'A'..='Z' | '_' => 9,
        ch if u32::from(ch) < 0x0500 => 8,
        _ => 14,
    }
}

/// The name in at most two lines: the first ends at a space or the like if there is one, and the end of what does not fit
/// is left out.
fn lines(name: &str) -> Vec<String> {
    let fits = |text: &str, room: u32| {
        let mut used = 0;
        let over = text.char_indices().find(|&(_, ch)| {
            used += width(ch);
            used > room
        });
        over.map_or(text.len(), |(at, _)| at)
    };
    let end = fits(name, WIDEST);
    if end == name.len() {
        return vec![name.into()];
    }
    let good = name[..end].rfind([' ', '-', '_', '.']);
    // Not far into the line, a break would only waste room.
    let good = good.filter(|&at| at * 2 >= end);
    let cut = match good {
        Some(at) if name[at..].starts_with('.') => at,
        Some(at) => at + 1,
        None => end.max(name.chars().next().map_or(0, char::len_utf8)),
    };
    let (first, rest) = name.split_at(cut);
    let rest = rest.trim_start();
    let end = fits(rest, WIDEST);
    let mut second = String::from(rest);
    if end < rest.len() {
        second.truncate(fits(rest, WIDEST - width('…')));
        second.push('…');
    }
    vec![first.trim_end().into(), second]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_at_most_two_lines() {
        assert_eq!(lines("notes.txt"), ["notes.txt"]);
        assert_eq!(
            lines("My long letter home.txt"),
            ["My long letter", "home.txt"]
        );
        let long = lines(&"x".repeat(200));
        assert!(long.len() == 2 && long[1].ends_with('…'));
        for odd in [
            "",
            " ",
            "…",
            "漢字漢字漢字漢字漢字漢字漢字漢字漢字",
            "                                        x",
        ] {
            assert!((1..=2).contains(&lines(odd).len()), "{odd:?}");
        }
    }

    #[test]
    fn there_is_always_room_for_one() {
        let size = |width, height| Size { width, height };
        assert_eq!(grid(size(1, 1)), (1, 1));
        assert_eq!(grid(size(1280, 700)), (12, 7));
    }
}
