// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: three graphs, one small graph for each core, and the table of programs.

use crate::ids;
use crate::sample::{Kind, Program, Reading, WHOLE};
use crate::usage::{Column, History, Msg, POINTS, Source, Usage};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Canvas, Element, Fit, Length, MsgId, Paint, Role, SCROLL_BAR, SemanticRole, Text,
    TextSize, button, canvas, column, grid, label, list, path, region, row, visible,
};

/// The colour of the selected program's line.
const CHOSEN: Role = Role::Warning;
const KIND: u32 = 76;
const AMOUNT: u32 = 164;
const COUNT: u32 = 84;
const ROW: u32 = 28;
const CORES_IN_ROW: usize = 8;

pub fn view<S: Source>(usage: &Usage<S>) -> Element<'_, Msg> {
    let Some(now) = &usage.now else {
        return column(vec![
            empty().fill(),
            label(Text::id(ids::NO_ACCESS)).size(TextSize::Title),
            label(Text::id(ids::NO_ACCESS_HELP)).color(Role::TextDim),
            empty().fill(),
        ])
        .padding(12);
    };
    let rows = now.cores.len().div_ceil(CORES_IN_ROW) as u32;
    column(vec![
        graphs(usage, now).length(Length::Fixed(176)),
        cores(usage, now).length(Length::Fixed(rows * 60)),
        table(usage, now),
        bottom(usage),
    ])
    .padding(12)
    .spacing(10)
}

fn empty<'a>() -> Element<'a, Msg> {
    label(Text::data("")) // i18n: data (empty)
}

fn percent(share: u64) -> Text {
    match share {
        1..10 => Text::id(ids::UNDER_ONE),
        _ => Text::id(ids::PERCENT).with("n", ((share + 5) / 10) as i64),
    }
}

/// Whole units, rounded up.
fn amount(bytes: u64) -> Text {
    const MB: u64 = 1024 * 1024;
    let (id, unit) = match bytes {
        0..0xa0_0000 => (ids::KB, 1024),
        0xa0_0000..0x2_8000_0000 => (ids::MB, MB),
        _ => (ids::GB, 1024 * MB),
    };
    Text::id(id).with("n", bytes.div_ceil(unit) as i64)
}

/// Whole percent, for a message with `{ $n } %`.
fn whole_percent(share: u64) -> i64 {
    ((share + 5) / 10) as i64
}

/// The name to show. Programs choose some of them, so nothing in it may be invisible, and the type beside it says which
/// are Toren's own.
fn name(program: &Program) -> Text {
    let numbered = |id: MsgId, n: u64| Text::id(id).with("n", alloc::format!("{n}"));
    match (program.kind, program.number) {
        (Kind::Kernel, _) => Text::id(ids::KERNEL),
        (Kind::Linux, Some(n)) => numbered(ids::LINUX_PROGRAM, n),
        (_, Some(n)) => numbered(ids::STARTED_PROGRAM, n),
        _ => Text::data(visible(&program.name)),
    }
}

/// Lines across, and the last minute as an area with its edge. The newest value is at the right edge.
fn graph(history: &History, most: u64, role: Role, chosen: Option<&History>) -> Canvas<Msg> {
    // About the size that it has in the window as it opens, so that lines are as thick as they say.
    const WIDTH: f32 = 270.0;
    const HEIGHT: f32 = 96.0;
    let mut sheet = canvas(WIDTH, HEIGHT)
        .fit(Fit::Stretch)
        .background(Role::Surface);
    for quarter in 1..4 {
        let y = HEIGHT * quarter as f32 / 4.0;
        let line = Paint::role(Role::TextDim).alpha(50);
        sheet = sheet.line(0.0, y, WIDTH, y, 1.0, line);
    }
    let points = |history: &History| -> Vec<(f32, f32)> {
        let missing = POINTS - history.0.len().min(POINTS);
        let point = |(index, value): (usize, &u64)| {
            let part = (*value).min(most) as f32 / most.max(1) as f32;
            // Room for the thickness of the line.
            let y = 1.0 + (HEIGHT - 2.0) * (1.0 - part);
            ((missing + index) as f32 * WIDTH / (POINTS - 1) as f32, y)
        };
        history.0.iter().enumerate().map(point).collect()
    };
    let edge = |points: &[(f32, f32)]| {
        let start = path().move_to(points[0].0, points[0].1);
        points[1..]
            .iter()
            .fold(start, |path, (x, y)| path.line_to(*x, *y))
    };
    let own = points(history);
    if let (Some(first), Some(last)) = (own.first(), own.last()) {
        let area = edge(&own)
            .line_to(last.0, HEIGHT)
            .line_to(first.0, HEIGHT)
            .close();
        sheet = sheet.fill_path(area, Paint::role(role).alpha(70));
        sheet = sheet.stroke_path(edge(&own), 2.0, role);
    }
    let chosen = chosen.map(points).unwrap_or_default();
    if !chosen.is_empty() {
        sheet = sheet.stroke_path(edge(&chosen), 2.0, CHOSEN);
    }
    sheet
}

/// A graph with its name and the newest value above it, and a line of text below.
fn tile<'a>(
    title: MsgId,
    value: Text,
    graph: Canvas<Msg>,
    below: Element<'a, Msg>,
) -> Element<'a, Msg> {
    column(vec![
        row(vec![
            label(Text::id(title)).align(Align::Start).truncate(),
            label(value)
                .align(Align::End)
                .size(TextSize::Title)
                .truncate(),
        ])
        .length(Length::Fixed(32)),
        Element::from(graph).fill(),
        below
            .size(TextSize::Small)
            .align(Align::Start)
            .truncate()
            .length(Length::Fixed(18)),
    ])
    .spacing(4)
}

fn graphs<'a, S: Source>(usage: &Usage<S>, now: &Reading) -> Element<'a, Msg> {
    let chosen = usage.chosen();
    let lines = chosen.as_ref().and_then(|(_, lines)| *lines);
    // Its share, in the colour of its line.
    let below = |text: Text, share: Option<u64>| match (&chosen, share) {
        (Some(_), Some(share)) => {
            label(Text::id(ids::SHARE).with("n", whole_percent(share))).color(CHOSEN)
        }
        _ => label(text).color(Role::TextDim),
    };
    let program = chosen.as_ref().map(|(program, _)| *program);
    let named = |id: MsgId, n: i64| Text::id(id).with("n", n);

    let processor = tile(
        ids::PROCESSOR,
        percent(now.cpu),
        graph(&usage.cpu, WHOLE, Role::Accent, lines.map(|(cpu, _)| cpu))
            .name(named(ids::PROCESSOR_GRAPH, whole_percent(now.cpu))),
        below(
            named(ids::CORES, now.cores.len() as i64),
            program.map(|p| p.cpu),
        ),
    );

    let used = now.of_memory(now.used);
    const GB: u64 = 1024 * 1024 * 1024;
    let (id, unit) = match now.total {
        0..0x2_8000_0000 => (ids::MEMORY_MB, GB / 1024),
        _ => (ids::MEMORY_GB, GB),
    };
    let of = Text::id(id)
        .with("used", now.used.div_ceil(unit) as i64)
        .with("total", now.total.div_ceil(unit) as i64);
    let memory = tile(
        ids::MEMORY,
        percent(used),
        graph(
            &usage.memory,
            WHOLE,
            Role::Ok,
            lines.map(|(_, memory)| memory),
        )
        .name(named(ids::MEMORY_GRAPH, whole_percent(used))),
        below(of, program.map(|p| now.of_memory(p.memory))),
    );

    // There is no whole to compare with, so the most of the last minute is three quarters of the height.
    let most = usage.threads.0.iter().max().copied().unwrap_or(0);
    let threads = now.threads as i64;
    let programs = tile(
        ids::PROGRAMS,
        Text::data(alloc::format!("{}", now.processes())),
        graph(&usage.threads, (most * 4).div_ceil(3), Role::Text, None)
            .name(named(ids::THREADS_GRAPH, threads)),
        label(named(ids::THREADS_RUNNING, threads)).color(Role::TextDim),
    );
    row(vec![processor, memory, programs]).spacing(16)
}

fn cores<'a, S: Source>(usage: &Usage<S>, now: &Reading) -> Element<'a, Msg> {
    let core = |(index, share): (usize, &u64)| {
        let none = History::default();
        let history = usage.cores.get(index).unwrap_or(&none);
        let said = Text::id(ids::CORE)
            .with("core", index as i64)
            .with("n", whole_percent(*share));
        column(vec![
            Element::from(graph(history, WHOLE, Role::Accent, None).name(said)).fill(),
            row(vec![
                label(Text::data(alloc::format!("{index}")))
                    .align(Align::Start)
                    .size(TextSize::Small)
                    .color(Role::TextDim)
                    .length(Length::Fixed(20)),
                label(Text::id(ids::PERCENT).with("n", whole_percent(*share)))
                    .align(Align::End)
                    .size(TextSize::Small)
                    .truncate(),
            ])
            .length(Length::Fixed(16)),
        ])
    };
    let columns = now.cores.len().clamp(1, CORES_IN_ROW) as u32;
    grid(columns, now.cores.iter().enumerate().map(core).collect()).spacing(8)
}

/// A level from the left, for a cell of the table.
fn bar(share: u64, role: Role) -> Canvas<Msg> {
    let part = 80.0 * share.min(WHOLE) as f32 / WHOLE as f32;
    let sheet = canvas(80.0, 12.0).fit(Fit::Stretch);
    let sheet = sheet.fill_rect(0.0, 0.0, 80.0, 12.0, Paint::role(Role::TextDim).alpha(50));
    match share {
        0 => sheet,
        // Always something to see.
        _ => sheet.fill_rect(0.0, 0.0, part.max(1.0), 12.0, role),
    }
}

fn table<'a, S: Source>(usage: &Usage<S>, now: &'a Reading) -> Element<'a, Msg> {
    let heading = |id: MsgId, sorts: Column, width: Option<u32>| {
        let mut items = vec![
            button(Text::id(id))
                .padding(3)
                .align(Align::Start)
                .truncate()
                .on_press(Msg::Sort(sorts)),
        ];
        if usage.order == sorts {
            let (said, point, base) = match usage.descending {
                true => (ids::DESCENDING, 17.0, 8.0),
                false => (ids::ASCENDING, 7.0, 16.0),
            };
            let mark = path()
                .move_to(5.0, base)
                .line_to(19.0, base)
                .line_to(12.0, point)
                .close();
            let mark = canvas(24.0, 24.0).fill_path(mark, Role::Accent).region(
                region(0, 0.0, 0.0, 24.0, 24.0, Text::id(said))
                    .role(SemanticRole::Button)
                    .on_press(Msg::Sort(sorts)),
            );
            items.push(Element::from(mark).padding(2).length(Length::Fixed(20)));
        }
        match width {
            Some(width) => row(items).length(Length::Fixed(width)),
            None => row(items),
        }
    };
    let headings = row(vec![
        heading(ids::NAME, Column::Name, None),
        heading(ids::TYPE, Column::Kind, Some(KIND)),
        heading(ids::PROCESSOR, Column::Cpu, Some(AMOUNT)),
        heading(ids::MEMORY, Column::Memory, Some(AMOUNT)),
        heading(ids::THREADS, Column::Threads, Some(COUNT)),
        heading(ids::INSTANCES, Column::Copies, Some(COUNT + SCROLL_BAR)),
    ])
    .spacing(4);
    let rows = list(now.programs.len(), move |index| {
        let program = &now.programs[index];
        let kind = match program.kind {
            Kind::Kernel => ids::TYPE_KERNEL,
            Kind::Toren => ids::TYPE_TOREN,
            Kind::Other => ids::TYPE_OTHER,
            Kind::Linux => ids::TYPE_LINUX,
        };
        let count = |n: u64| {
            label(Text::data(alloc::format!("{n}")))
                .align(Align::End)
                .padding(4)
                .length(Length::Fixed(COUNT))
        };
        let level = |share: u64, role: Role, text: Text| {
            row(vec![
                Element::from(bar(share, role)).padding(8).fill(),
                label(text).align(Align::End).length(Length::Fixed(80)),
            ])
            .length(Length::Fixed(AMOUNT))
        };
        let memory = now.of_memory(program.memory);
        row(vec![
            label(name(program))
                .align(Align::Start)
                .padding(4)
                .truncate(),
            label(Text::id(kind))
                .align(Align::Start)
                .color(Role::TextDim)
                .length(Length::Fixed(KIND)),
            level(program.cpu, Role::Accent, percent(program.cpu)),
            level(memory, Role::Ok, amount(program.memory)),
            count(program.threads),
            count(program.copies),
        ])
        .spacing(4)
    })
    .row_height(ROW)
    .name(Text::id(ids::RUNNING))
    .selected(usage.selected())
    .on_select(Msg::Select);
    column(vec![headings, Element::from(rows).id("programs")]).spacing(4)
}

fn bottom<'a, S: Source>(usage: &Usage<S>) -> Element<'a, Msg> {
    let (text, role) = match usage.chosen() {
        _ if usage.cut => (Text::id(ids::NOT_ALL), Role::Warning),
        Some(_) => (Text::id(ids::CHOSEN), CHOSEN),
        _ => (Text::id(ids::HINT), Role::TextDim),
    };
    label(text)
        .align(Align::Start)
        .size(TextSize::Small)
        .color(role)
        .truncate()
        .length(Length::Fixed(18))
}
