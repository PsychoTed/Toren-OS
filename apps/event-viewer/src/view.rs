// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: what to show, the list, and all about the chosen entry.

use crate::entries::{Entry, Origin, Value, What, event, name};
use crate::ids;
use crate::viewer::{FROM, From, LIST, Msg, Source, Viewer};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;
use toren_gui::app::{
    Align, Element, Header, Length, MsgId, Role, SCROLL_BAR, Text, TextSize, button, checkbox,
    column, label, list, row, visible,
};

const TIME: u32 = 92;
const SOURCE: u32 = 170;

pub fn view<S: Source>(viewer: &Viewer<S>) -> Element<'_, Msg> {
    let Some(logs) = &viewer.logs else {
        return column(vec![
            label(Text::data("")).fill(), // i18n: data (empty)
            label(Text::id(ids::NO_ACCESS)).size(TextSize::Title),
            label(Text::id(ids::NO_ACCESS_HELP)).color(Role::TextDim),
            label(Text::data("")).fill(), // i18n: data (empty)
        ])
        .padding(12);
    };
    let body = if viewer.shown.is_empty() {
        let id = match (viewer.problems, viewer.from) {
            (true, Some(Origin::Hardware)) => ids::NO_HARDWARE_CRASHES,
            (true, _) => ids::NO_CRASHES,
            (false, Some(Origin::Program)) => ids::NO_PROGRAMS,
            _ => ids::NOTHING,
        };
        label(Text::id(id)).color(Role::TextDim).fill()
    } else {
        entries(viewer)
    };
    let (note, role) = match viewer.from {
        Some(Origin::Hardware) if !logs.hardware_on => (Text::id(ids::HARDWARE_OFF), Role::Warning),
        _ if logs.lost > 0 => (
            Text::id(ids::LOST).with("n", logs.lost as i64),
            Role::Warning,
        ),
        _ => (Text::id(ids::SINCE_START), Role::TextDim),
    };
    column(vec![
        sources(viewer),
        body,
        details(viewer).length(Length::Fixed(96)),
        row(vec![
            label(note)
                .align(Align::Start)
                .size(TextSize::Small)
                .color(role)
                .truncate()
                .fill(),
            checkbox(Text::id(ids::NEWEST_FIRST), viewer.newest_first)
                .truncate()
                .on_press(Msg::Turn)
                .length(Length::Fixed(200)),
        ])
        .spacing(8)
        .length(Length::Fixed(28)),
    ])
    .padding(12)
    .spacing(8)
}

/// The title bar: which entries, and those that came since. Without the right to read there is nothing to choose.
pub fn header<'a, S: Source>(viewer: &Viewer<S>) -> Header<'a, Msg> {
    if viewer.logs.is_none() {
        return Header::new();
    }
    let kind = |id: MsgId, problems: bool, width| {
        button(Text::id(id))
            .truncate()
            .selected(viewer.problems == problems)
            .on_press(Msg::Problems(problems))
            .length(Length::Fixed(width))
    };
    let new = match viewer.news() {
        0 => button(Text::id(ids::UP_TO_DATE)),
        n => button(Text::id(ids::SHOW_NEW).with("n", n as i64)).on_press(Msg::Read),
    };
    Header::new()
        .start(vec![
            kind(ids::EVERYTHING, false, 110),
            kind(ids::CRASHES, true, 190),
        ])
        .end(vec![new.truncate().id("new").length(Length::Fixed(160))])
}

fn origin(from: From) -> MsgId {
    match from {
        None => ids::FROM_ALL,
        Some(Origin::Service) => ids::FROM_SERVICES,
        Some(Origin::Program) => ids::FROM_PROGRAMS,
        Some(Origin::Kernel) => ids::FROM_KERNEL,
        Some(Origin::Hardware) => ids::FROM_HARDWARE,
    }
}

fn sources<'a, S: Source>(viewer: &Viewer<S>) -> Element<'a, Msg> {
    let tab = |from: From| {
        button(Text::id(origin(from)).with("n", viewer.count(from) as i64))
            .truncate()
            .selected(viewer.from == from)
            .on_press(Msg::From(from))
    };
    row(FROM.into_iter().map(tab).collect())
        .spacing(8)
        .length(Length::Fixed(36))
}

/// The date and the time in the user's time zone, or `None` while the clock is not set.
fn local(started_ns: Option<u64>, ms: u64) -> Option<String> {
    let ns = started_ns?.checked_add(ms.checked_mul(1_000_000)?)?;
    let time = toren_time::local().date_time((ns / 1_000_000_000) as i64);
    Some(format!("{time}"))
}

fn since_start(ms: u64) -> String {
    format!("+{}.{:03} s", ms / 1000, ms % 1000)
}

fn entries<S: Source>(viewer: &Viewer<S>) -> Element<'_, Msg> {
    let heading = |id| {
        label(Text::id(id))
            .align(Align::Start)
            .size(TextSize::Small)
            .color(Role::TextDim)
            .padding(4)
            .truncate()
    };
    let headings = row(vec![
        heading(ids::TIME).length(Length::Fixed(TIME)),
        heading(ids::SOURCE).length(Length::Fixed(SOURCE)),
        heading(ids::WHAT).fill(),
        label(Text::data("")).length(Length::Fixed(SCROLL_BAR)), // i18n: data (empty)
    ])
    .spacing(4)
    .length(Length::Fixed(24));
    let rows = list(viewer.shown.len(), move |row_at| {
        let Some(entry) = viewer.entry(row_at) else {
            return label(Text::data("")); // i18n: data (empty)
        };
        let time = local(viewer.started_ns, entry.ms);
        // Without the date.
        let time = time.and_then(|time| time.split(' ').nth(1).map(String::from));
        let cell = |text| label(text).align(Align::Start).padding(4).truncate();
        row(vec![
            cell(Text::data(time.unwrap_or_else(|| since_start(entry.ms))))
                .color(Role::TextDim)
                .length(Length::Fixed(TIME)),
            cell(source(entry)).length(Length::Fixed(SOURCE)),
            cell(message(entry)).color(role(entry)).fill(),
        ])
        .spacing(4)
    })
    .row_height(26)
    .name(Text::id(ids::ENTRIES))
    .selected(viewer.selected)
    .on_select(Msg::Select);
    column(vec![headings, Element::from(rows).id(LIST)])
}

/// The kernel's name for every program that another program started, from the terminal for example.
const SPAWNED: &str = "spawned";

fn source(entry: &Entry) -> Text {
    match entry.program.as_str() {
        "" => Text::id(ids::KERNEL),
        SPAWNED => Text::id(ids::STARTED_PROGRAM).with("n", format!("{}", entry.pid)),
        name => Text::data(visible(name)),
    }
}

fn role(entry: &Entry) -> Role {
    match entry.what {
        What::Gone(_) => Role::TextDim,
        What::Event { severity, .. } if severity >= event::ERROR => Role::Error,
        What::Event { severity, .. } if severity == event::WARNING => Role::Warning,
        _ => Role::Text,
    }
}

fn message(entry: &Entry) -> Text {
    let id = match &entry.what {
        What::Line(text) => return Text::data(visible(text)),
        What::Gone(n) => return Text::id(ids::GONE).with("n", *n as i64),
        What::Event { id, .. } => name(&event::NAMES, *id),
    };
    let number = |key| entry.number(key).unwrap_or(0) as i64;
    match id {
        "BOOT_COMPLETE" => Text::id(ids::EVENT_BOOT)
            .with("version", String::from(entry.text("version").unwrap_or(""))),
        "CPU_EXCEPTION" => Text::id(ids::EVENT_CPU_EXCEPTION),
        "KERNEL_PANIC" => Text::id(ids::EVENT_KERNEL_PANIC),
        "MEMORY_ALLOCATION_FAILED" => Text::id(ids::EVENT_NO_MEMORY),
        "SELFTEST_FINISHED" => Text::id(ids::EVENT_SELFTEST)
            .with("passed", number("passed"))
            .with("total", number("total")),
        "WX_AUDIT_FAILED" => Text::id(ids::EVENT_WX),
        "SETTING_CHANGED" => Text::id(ids::EVENT_SETTING)
            .with("setting", visible(entry.text("setting").unwrap_or(""))),
        "MEMORY_RECLAIMED" => {
            Text::id(ids::EVENT_RECLAIMED).with("n", number("reclaimed_kib") / 1024)
        }
        "SMP_STARTED" => Text::id(ids::EVENT_CORES)
            .with("n", number("cpus"))
            .with("total", number("expected")),
        "USER_FAULT" => Text::id(match entry.text("reason") {
            Some("null" | "not_mapped" | "heap_guard" | "user_access") => ids::FAULT_MEMORY,
            Some("stack_guard") => ids::FAULT_STACK,
            Some("write_readonly") => ids::FAULT_WRITE,
            Some("exec_nx" | "user_exec" | "bad_return_address") => ids::FAULT_CODE,
            _ => ids::FAULT_OTHER,
        }),
        "MEMORY_REVOKED" => Text::id(ids::EVENT_REVOKED),
        "WALLPAPER_UNAVAILABLE" => Text::id(ids::EVENT_WALLPAPER),
        "PROGRAM_PANICKED" => match entry.text("file") {
            Some(file) => Text::id(ids::PANICKED_AT)
                .with("file", visible(file))
                .with("line", format!("{}", number("line"))),
            None => Text::id(ids::PANICKED),
        },
        _ => Text::id(ids::EVENT_UNKNOWN),
    }
}

/// The event as the kernel gives it, as `log` in the shell shows it: for a bug report, so it is not translated.
fn code(entry: &Entry) -> Option<String> {
    let What::Event { id, fields, .. } = &entry.what else {
        return None;
    };
    let mut code = String::from(name(&event::NAMES, *id));
    for (key, value) in fields {
        let key = name(&event::KEYS, u32::from(*key));
        let _ = match value {
            Value::Number(n) => write!(code, " {key}={n}"),
            Value::Address(address) => write!(code, " {key}={address:#x}"),
            Value::Text(text) => write!(code, " {key}={}", visible(text)),
        };
    }
    Some(code)
}

fn details<'a, S: Source>(viewer: &Viewer<S>) -> Element<'a, Msg> {
    let Some(entry) = viewer.selected.and_then(|row| viewer.entry(row)) else {
        return label(Text::id(ids::HINT)).color(Role::TextDim);
    };
    let small = |text| {
        label(text)
            .align(Align::Start)
            .size(TextSize::Small)
            .color(Role::TextDim)
    };
    let after = since_start(entry.ms);
    let when = match local(viewer.started_ns, entry.ms) {
        Some(time) => format!("{time} ({after})"),
        None => after,
    };
    let mut facts: Vec<Element<'a, Msg>> = vec![
        small(Text::data(when)).truncate(),
        small(source(entry)).truncate(),
    ];
    if entry.pid != 0 {
        let pid = Text::id(ids::PROCESS).with("n", format!("{}", entry.pid));
        facts.push(small(pid).truncate());
    }
    let mut lines = vec![
        row(facts).spacing(12).length(Length::Fixed(18)),
        label(message(entry))
            .align(Align::Start)
            .color(role(entry))
            .fill(),
    ];
    if let Some(code) = code(entry) {
        lines.push(small(Text::data(code)).length(Length::Fixed(36)));
    }
    column(lines).spacing(4)
}
