// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pages.

use crate::field::{Field, WORDS, field};
use crate::ids;
use crate::setup::{Act, Msg, Page, Setup, System, Way, asks_about_card};
use crate::shown;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Layout, Length, MsgId, Role, SCROLL_BAR, Text, TextSize, button, canvas,
    checkbox, column, grid, label, list, path, row,
};
use toren_settings::{Keymap, Language};
use toren_setup::plan::{Fate, Plan};
use toren_setup::{Card, Format, Phase, Use};

type View<'a> = Element<'a, Msg>;

/// One line, and two, of ordinary text.
const LINE: u32 = 24;
const TWO_LINES: u32 = 46;
const FIELD: u32 = 36;

fn left<'a>(text: Text) -> View<'a> {
    label(text).align(Align::Start)
}

fn line<'a>(id: MsgId) -> View<'a> {
    left(Text::id(id)).length(Length::Fixed(LINE))
}

fn hint<'a>(id: MsgId) -> View<'a> {
    left(Text::id(id))
        .color(Role::TextDim)
        .length(Length::Fixed(TWO_LINES))
}

fn room<'a>(height: u32) -> View<'a> {
    left(Text::data("")).length(Length::Fixed(height)) // i18n: data (empty)
}

fn rest<'a>() -> View<'a> {
    left(Text::data("")).fill() // i18n: data (empty)
}

/// A choice among others.
fn choice<'a>(id: MsgId, message: Msg, chosen: bool) -> View<'a> {
    button(Text::id(id)).on_press(message).selected(chosen)
}

/// `None`: a button that cannot be pressed now.
fn act<'a>(id: MsgId, message: Option<Msg>) -> View<'a> {
    match message {
        Some(message) => button(Text::id(id)).on_press(message),
        None => button(Text::id(id)),
    }
}

/// The mark at the edge of the chosen row needs some room.
fn edge<'a>() -> View<'a> {
    Element::from(canvas(1.0, 1.0)).length(Length::Fixed(4))
}

fn cell<'a>(text: Text, width: u32) -> View<'a> {
    left(text).truncate().length(Length::Fixed(width))
}

impl<S: System> Setup<S> {
    pub fn show(&self) -> View<'_> {
        let mut page = vec![];
        let heading = match self.page {
            Page::Looks => ids::LOOKS,
            Page::NoWay => ids::NO_WAY,
            Page::Place => ids::PLACE,
            Page::Disk => ids::DISK,
            Page::Size => ids::SIZE,
            Page::Table => ids::TABLE,
            Page::Password => ids::PASSWORD_PAGE,
            Page::Words | Page::Repeat => ids::WORDS_PAGE,
            Page::Check => ids::CHECK,
            Page::Works => ids::WORKS,
            Page::Done => ids::DONE,
            Page::Failed => ids::FAILED,
        };
        let mut top = vec![left(Text::id(heading)).size(TextSize::Title).fill()];
        let (at, of) = self.step();
        let walks = !matches!(
            self.page,
            Page::Looks | Page::NoWay | Page::Works | Page::Done | Page::Failed
        );
        if walks {
            let step = Text::id(ids::STEP).with("at", at as i64);
            let step = label(step.with("of", of as i64)).color(Role::TextDim);
            top.push(step.align(Align::End).length(Length::Fixed(160)));
        }
        page.push(row(top).length(Length::Fixed(34)));
        match self.page {
            Page::Looks => page.push(line(ids::LOOKS_HINT)),
            Page::NoWay => {
                let why = self.trouble.unwrap_or(ids::NO_ANSWER);
                page.push(left(Text::id(why)).length(Length::Fixed(100)));
            }
            Page::Place => self.place(&mut page),
            Page::Disk => self.disk_page(&mut page),
            Page::Size => self.size(&mut page),
            Page::Table => self.table(&mut page),
            Page::Password => self.password(&mut page),
            Page::Words => self.words(&mut page),
            Page::Repeat => self.repeat(&mut page),
            Page::Check => self.check(&mut page),
            Page::Works => self.works(&mut page),
            Page::Done => {
                page.push(line(ids::DONE_HINT));
                let (name, message) = match self.restarts {
                    true => (ids::RESTARTS, None),
                    false => (ids::RESTART, Some(Msg::Restart)),
                };
                let button = act(name, message).length(Length::Fixed(200));
                page.push(row(vec![button, rest()]).length(Length::Fixed(38)));
                if let Some(why) = self.trouble {
                    let why = left(Text::id(why)).status().color(Role::Warning);
                    page.push(why.length(Length::Fixed(TWO_LINES)));
                }
                if !self.state.why.is_empty() {
                    // i18n: data (the installer's own words, for who helps)
                    let why = left(Text::data(self.state.why.as_str()));
                    page.push(why.color(Role::Warning).length(Length::Fixed(TWO_LINES)));
                }
            }
            Page::Failed => {
                page.push(left(Text::id(ids::FAILED_HINT)).length(Length::Fixed(100)));
                // i18n: data (the installer's own words, for who helps)
                let why = left(Text::data(self.state.why.as_str()));
                page.push(why.color(Role::Error).length(Length::Fixed(TWO_LINES)));
                page.push(act(ids::AGAIN, Some(Msg::Again)).length(Length::Fixed(FIELD)));
            }
        }
        // A list takes the room that is left.
        if !matches!(
            self.page,
            Page::Place | Page::Size | Page::Table | Page::Check
        ) {
            page.push(rest());
        }
        if walks {
            page.extend(self.foot());
        }
        column(page).padding(16).spacing(8)
    }

    /// What stops the page, that nothing is written yet, and the way on.
    fn foot(&self) -> [View<'_>; 2] {
        let (said, role) = match self.trouble.or(self.missing()) {
            Some(why) => (why, Role::Warning),
            None => (ids::NOTHING_WRITTEN, Role::TextDim),
        };
        let said = left(Text::id(said)).status().color(role);
        let back = (self.page != Page::Place).then_some(Msg::Back);
        let next = self.can_go_on().then_some(Msg::Next);
        let on = match self.page {
            Page::Check => ids::INSTALL,
            _ => ids::NEXT,
        };
        let buttons = row(vec![
            act(ids::BACK, back).length(Length::Fixed(140)),
            rest(),
            act(on, next).length(Length::Fixed(200)),
        ]);
        [
            said.length(Length::Fixed(TWO_LINES)),
            buttons.spacing(8).length(Length::Fixed(38)),
        ]
    }

    fn field(&self, which: Field, question: MsgId) -> View<'_> {
        field(&self.fields, which, self.typed, Text::id(question)).length(Length::Fixed(FIELD))
    }

    fn place<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let language = self.system.language();
        // Each language by its own name, for who cannot read the one in use.
        let languages = [
            ("English", "en", Language::English), // i18n: data (its own name)
            ("Svenska", "sv", Language::Swedish), // i18n: data (its own name)
        ]
        .map(|(name, tag, choice)| {
            button(Text::data(name)) // i18n: data (its own name)
                .on_press(Msg::Language(choice))
                .selected(language == tag)
        });
        let keyboards = [
            (ids::KEYBOARD_US, Layout::Us, Keymap::Us),
            (ids::KEYBOARD_SWEDISH, Layout::Swedish, Keymap::Swedish),
        ]
        .map(|(id, layout, keymap)| {
            choice(id, Msg::Keymap(keymap), self.system.keyboard() == layout)
        });
        let named = |id, buttons: Vec<View<'a>>| {
            let mut all = vec![left(Text::id(id)).length(Length::Fixed(150))];
            all.extend(buttons);
            row(all).spacing(8).length(Length::Fixed(FIELD))
        };
        page.push(named(ids::LANGUAGE, languages.into()));
        page.push(named(ids::KEYBOARD, keyboards.into()));
        page.push(line(ids::CITY_HINT));
        page.push(self.field(Field::City, ids::CITY));
        let cities = list(self.found.len(), |at| {
            let place = &self.places[self.found[at]];
            // i18n: data (names from CLDR in the user's language)
            let cell = |text: &'static str| left(Text::data(text)).truncate().fill();
            row(vec![edge(), cell(place.city), cell(place.country)]).spacing(8)
        })
        .name(Text::id(ids::CITIES))
        .selected(self.city)
        .on_select(Msg::City)
        .on_activate(|_| Msg::Next);
        page.push(Element::from(cities).id("cities"));
        // i18n: data (a name from CLDR in the user's language)
        let zone = Text::id(ids::ZONE).with("city", String::from(self.zone_city()));
        page.push(left(zone).length(Length::Fixed(LINE)));
    }

    fn disk_page<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let language = self.system.language();
        const ROW: u32 = 48;
        let disks = list(self.disks.len(), move |at| {
            let disk = &self.disks[at];
            let volumes = shown::volumes(disk);
            let about = if disk.sectors == 0 {
                Text::id(ids::DISK_SILENT)
            } else if disk.partitions == 0 {
                Text::id(ids::DISK_EMPTY)
            } else if volumes.is_empty() {
                Text::id(ids::DISK_PARTITIONS).with("count", i64::from(disk.partitions))
            } else {
                Text::id(ids::DISK_VOLUMES)
                    .with("count", i64::from(disk.partitions))
                    .with("names", volumes)
            };
            let texts = column(vec![
                // i18n: data (the maker's name for it)
                left(Text::data(disk.model.as_str()))
                    .truncate()
                    .length(Length::Fixed(23)),
                left(about)
                    .size(TextSize::Small)
                    .color(Role::TextDim)
                    .truncate()
                    .length(Length::Fixed(18)),
            ]);
            let windows = match disk.windows {
                true => Text::data("Windows"), // i18n: data (its name)
                false => Text::data(""),       // i18n: data (empty)
            };
            row(vec![
                edge(),
                texts.fill(),
                cell(windows, 90).color(Role::Accent),
                // i18n: data (a number and a unit)
                cell(
                    Text::data(shown::size(disk.size(), language)),
                    100 + SCROLL_BAR,
                ),
            ])
            .spacing(8)
        })
        .row_height(ROW)
        .name(Text::id(ids::DISK))
        .selected(Some(self.disk))
        .on_select(Msg::Disk);
        let rows = self.disks.len().clamp(1, 3) as u32;
        page.push(
            Element::from(disks)
                .id("disks")
                .length(Length::Fixed(rows * ROW)),
        );
        if let Some(plan) = &self.plan {
            let now = Plan::new(plan.disk.clone());
            page.push(self.bar(&now, None, ids::BAR_NOW));
        }
        let ways = [
            (Way::Finish, ids::WAY_FINISH, ids::WAY_FINISH_HINT),
            (Way::Beside, ids::WAY_BESIDE, ids::WAY_BESIDE_HINT),
            (Way::Own, ids::WAY_OWN, ids::WAY_OWN_HINT),
            (Way::Whole, ids::WAY_WHOLE, ids::WAY_WHOLE_HINT),
        ];
        for (way, name, about) in ways {
            let closed = self.closed(way);
            if way == Way::Finish && closed.is_some() {
                continue;
            }
            let press = closed.is_none().then_some(Msg::Way(way));
            let press = act(name, press)
                .align(Align::Start)
                .selected(self.way == Some(way));
            let about = left(Text::id(closed.unwrap_or(about)))
                .size(TextSize::Small)
                .color(Role::TextDim);
            let both = vec![press.length(Length::Fixed(270)), about.fill()];
            page.push(row(both).spacing(12).length(Length::Fixed(40)));
        }
    }

    fn bar<'a>(&self, plan: &Plan, chosen: Option<usize>, said: MsgId) -> View<'a> {
        let bar = shown::bar(&plan.disk, &plan.items(), chosen, Text::id(said));
        Element::from(bar).length(Length::Fixed(26))
    }

    fn size<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let language = self.system.language();
        let Some(plan) = &self.plan else { return };
        let most = shown::size(self.most(), language);
        let about = Text::id(ids::SIZE_HINT).with("most", most);
        page.push(left(about).length(Length::Fixed(TWO_LINES)));
        page.push(self.field(Field::Size, ids::SIZE_FIELD));
        let share = checkbox(Text::id(ids::SHARE), self.share);
        let share = match self.can_share() {
            true => share.on_press(Msg::Share),
            false => share,
        };
        page.push(share.length(Length::Fixed(FIELD)));
        page.push(line(ids::BAR_NOW));
        page.push(self.bar(&Plan::new(plan.disk.clone()), None, ids::BAR_NOW));
        page.push(line(ids::BAR_AFTER));
        page.push(self.bar(plan, None, ids::BAR_AFTER));
        page.push(self.items(plan, false));
    }

    /// What will be on the disk, one line for each. `choose`: a press chooses a line.
    fn items<'a>(&'a self, plan: &Plan, choose: bool) -> View<'a> {
        let language = self.system.language();
        let items = plan.items();
        let sizes: Vec<u64> = (items.iter())
            .map(|item| plan.disk.bytes(item.area))
            .collect();
        let rows = list(items.len(), move |at| {
            let (item, bytes) = (&items[at], sizes[at]);
            let (name, system, (fate, role)) = match &item.part {
                None => (
                    Text::id(ids::FREE),
                    Text::data(""),                  // i18n: data (empty)
                    (Text::data(""), Role::TextDim), // i18n: data (empty)
                ),
                Some((part, fate)) => (
                    shown::name(part),
                    shown::system(part, *fate),
                    shown::fate(*fate),
                ),
            };
            row(vec![
                edge(),
                left(name).truncate().fill(),
                cell(system, 190),
                // i18n: data (a number and a unit)
                cell(Text::data(shown::size(bytes, language)), 90),
                cell(fate, 200 + SCROLL_BAR).color(role),
            ])
            .spacing(8)
        })
        .name(Text::id(ids::TABLE_LIST));
        let rows = match choose {
            true => rows.selected(Some(self.item)).on_select(Msg::Item),
            false => rows,
        };
        Element::from(rows).id("items")
    }

    fn table<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let Some(plan) = &self.plan else { return };
        page.push(line(ids::TABLE_HINT));
        page.push(self.bar(plan, Some(self.item), ids::BAR_AFTER));
        page.push(self.items(plan, true));
        if let Some(doing) = self.act {
            return self.act_on_item(doing, page);
        }
        let item = self.chosen_item();
        let part = item.as_ref().and_then(|item| item.part.as_ref());
        let can = plan.editable();
        let is_free = can && item.is_some() && part.is_none();
        let formats = can
            && part.is_some_and(|(part, fate)| match fate {
                Fate::Kept | Fate::Formatted(_) => part.usage == Use::Data,
                Fate::Created(_) => true,
                Fate::Toren => false,
            });
        // What is only planned is taken back.
        let planned = part.is_some_and(|(_, fate)| matches!(fate, Fate::Created(_) | Fate::Toren));
        let delete = if planned { ids::TAKE_BACK } else { ids::DELETE };
        let buttons = row(vec![
            act(ids::ACT_TOREN, is_free.then_some(Msg::Act(Act::Toren))),
            act(ids::ACT_NEW, is_free.then_some(Msg::Act(Act::New))),
            act(ids::ACT_FORMAT, formats.then_some(Msg::Act(Act::Format))),
            act(delete, (can && part.is_some()).then_some(Msg::Delete)),
        ]);
        page.push(buttons.spacing(8).length(Length::Fixed(FIELD)));
        let all = row(vec![
            act(ids::EMPTY, (!plan.emptied()).then_some(Msg::Empty)),
            act(ids::UNDO_ALL, plan.changed().then_some(Msg::UndoAll)),
        ]);
        page.push(all.spacing(8).length(Length::Fixed(FIELD)));
        if self.loses_its_start() {
            let warning = left(Text::id(ids::LOSES_START)).color(Role::Error);
            page.push(warning.length(Length::Fixed(TWO_LINES)));
        }
    }

    /// The questions about the chosen item, in place of the buttons.
    fn act_on_item<'a>(&'a self, doing: Act, page: &mut Vec<View<'a>>) {
        let mut fields = vec![];
        if doing != Act::Format {
            fields.push(self.field(Field::Part, ids::PART_SIZE).fill());
        }
        let makes = matches!(self.format, Format::ExFat | Format::Fat32);
        if doing != Act::Toren && makes {
            fields.push(self.field(Field::Name, ids::PART_NAME).fill());
        }
        if doing != Act::Toren {
            let formats: &[Format] = match doing {
                Act::Format => &[Format::ExFat, Format::Fat32],
                _ => Format::ALL,
            };
            let formats = formats.iter().map(|format| {
                button(shown::format_name(*format))
                    .on_press(Msg::Format(*format))
                    .selected(self.format == *format)
            });
            let formats = row(formats.collect()).spacing(8);
            page.push(formats.length(Length::Fixed(FIELD)));
        }
        fields.push(act(ids::APPLY, Some(Msg::Apply)).length(Length::Fixed(110)));
        fields.push(act(ids::CANCEL, Some(Msg::Cancel)).length(Length::Fixed(110)));
        page.push(row(fields).spacing(8).length(Length::Fixed(FIELD)));
        if doing != Act::Toren {
            let about = match self.format {
                Format::ExFat => ids::ABOUT_EXFAT,
                Format::Fat32 => ids::ABOUT_FAT32,
                Format::Windows => ids::ABOUT_WINDOWS,
                Format::Linux => ids::ABOUT_LINUX,
            };
            page.push(hint(about));
        }
    }

    fn password<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let ways = row(vec![
            choice(ids::ENCRYPTED, Msg::Encrypted(true), self.encrypted),
            choice(ids::NOT_ENCRYPTED, Msg::Encrypted(false), !self.encrypted),
        ]);
        page.push(ways.spacing(8).length(Length::Fixed(FIELD)));
        if !self.encrypted {
            let warning = left(Text::id(ids::NOT_ENCRYPTED_HINT)).color(Role::Warning);
            page.push(warning.length(Length::Fixed(90)));
            return;
        }
        page.push(left(Text::id(ids::PASSWORD_HINT)).length(Length::Fixed(70)));
        page.push(self.field(Field::Password, ids::PASSWORD));
        page.push(self.field(Field::Again, ids::PASSWORD_AGAIN));
        if self.password_is_weak() && !self.fields.get(Field::Password).is_empty() {
            let weak = checkbox(Text::id(ids::PASSWORD_WEAK_OK), self.weak);
            page.push(weak.on_press(Msg::Weak).length(Length::Fixed(FIELD)));
        }
        let suggest = button(Text::id(ids::SUGGEST)).selected(self.suggests);
        let suggest = match self.secrets {
            Some(_) => suggest.on_press(Msg::Suggest),
            None => suggest,
        };
        page.push(suggest.length(Length::Fixed(FIELD)));
        if let Some(secrets) = self.secrets.as_ref().filter(|_| self.suggests) {
            // i18n: data (words that the installer drew)
            let words = left(Text::data(secrets.password.as_str())).color(Role::TextBright);
            page.push(words.size(TextSize::Title).length(Length::Fixed(34)));
            page.push(hint(ids::SUGGEST_HINT));
        }
    }

    fn words<'a>(&'a self, page: &mut Vec<View<'a>>) {
        page.push(left(Text::id(ids::WORDS_HINT)).length(Length::Fixed(94)));
        let Some(secrets) = &self.secrets else { return };
        let words = secrets.words.split(' ').enumerate().map(|(at, word)| {
            let word = Text::id(ids::WORD)
                .with("at", at as i64 + 1)
                .with("word", String::from(word));
            left(word).color(Role::TextBright)
        });
        let words = grid(4, words.collect()).padding(8);
        page.push(words.panel().length(Length::Fixed(220)));
    }

    fn repeat<'a>(&'a self, page: &mut Vec<View<'a>>) {
        page.push(hint(ids::REPEAT_HINT));
        for (at, place) in self.asked_words.iter().enumerate().take(WORDS) {
            let number = Text::id(ids::WORD_FIELD).with("at", *place as i64 + 1);
            let typed = field(&self.fields, Field::Word(at), self.typed, number);
            let is_right = match self.word_is_right(at) {
                true => Text::id(ids::RIGHT),
                false => Text::data(""), // i18n: data (empty)
            };
            page.push(
                row(vec![
                    typed.fill(),
                    left(is_right).color(Role::Ok).length(Length::Fixed(160)),
                ])
                .spacing(8)
                .length(Length::Fixed(FIELD)),
            );
        }
    }

    /// Everything that will happen, in the order of how much it matters.
    fn summary(&self) -> Vec<(MsgId, Role, Text, String)> {
        let language = self.system.language();
        let mut lines = vec![];
        let size = |plan: &Plan, area| shown::size(plan.disk.bytes(area), language);
        if let Some(plan) = self.plan.as_ref().filter(|_| self.way != Some(Way::Finish)) {
            for part in plan.removed() {
                let name = shown::name(part);
                lines.push((ids::ERASED, Role::Error, name, size(plan, part.area)));
            }
            if plan.emptied() && !plan.disk.listed() {
                let count = i64::from(plan.disk.partitions);
                let all = Text::id(ids::ALL_PARTITIONS).with("count", count);
                lines.push((ids::ERASED, Role::Error, all, String::new()));
            }
            let items = plan.items();
            let parts = || {
                let parts = items.iter().filter_map(|item| item.part.as_ref());
                parts.map(|(part, fate)| (part, *fate))
            };
            for (part, fate) in parts() {
                let (id, role) = match fate {
                    Fate::Formatted(_) => (ids::FORMATTED, Role::Error),
                    _ => continue,
                };
                lines.push((id, role, shown::name(part), size(plan, part.area)));
            }
            for (part, fate) in parts() {
                if matches!(fate, Fate::Created(_) | Fate::Toren) {
                    let name = match part.name.is_empty() {
                        true => shown::system(part, fate),
                        false => shown::name(part),
                    };
                    lines.push((ids::CREATED, Role::Ok, name, size(plan, part.area)));
                }
            }
            for (part, fate) in parts() {
                if fate == Fate::Kept {
                    let name = shown::name(part);
                    lines.push((ids::KEPT, Role::TextDim, name, size(plan, part.area)));
                }
            }
        }
        let others = self.disks.iter().enumerate();
        for (_, disk) in others.filter(|(at, disk)| *at != self.disk && disk.sectors > 0) {
            let name = Text::data(disk.model.as_str());
            let size = shown::size(disk.size(), language);
            lines.push((ids::KEPT_DISK, Role::TextDim, name, size));
        }
        lines
    }

    fn check<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let model = self.chosen().map_or("", |disk| disk.model.as_str());
        let finish = self.way == Some(Way::Finish);
        let about = if finish {
            ids::CHECK_FINISH
        } else {
            ids::CHECK_HINT
        };
        let about = Text::id(about).with("disk", String::from(model));
        page.push(left(about).length(Length::Fixed(TWO_LINES)));
        let lines = self.summary();
        let count = lines.len();
        let rows = list(count, move |at| {
            let Some((what, role, name, size)) = lines.get(at) else {
                return rest();
            };
            row(vec![
                edge(),
                cell(Text::id(*what), 240).color(*role),
                left(name.clone()).truncate().fill(),
                // i18n: data (a number and a unit)
                cell(Text::data(size.as_str()), 90 + SCROLL_BAR),
            ])
            .spacing(8)
        })
        .name(Text::id(ids::CHECK));
        page.push(Element::from(rows).id("summary"));
        if self.loses_its_start() {
            let warning = left(Text::id(ids::LOSES_START)).color(Role::Error);
            page.push(warning.length(Length::Fixed(TWO_LINES)));
        }
        if !finish {
            let kept = if self.encrypted {
                ids::CHECK_ENCRYPTED
            } else {
                ids::CHECK_NOT_ENCRYPTED
            };
            page.push(line(kept));
            if asks_about_card(&self.computer) {
                let card = checkbox(Text::id(ids::CARD), self.card).on_press(Msg::Card);
                page.push(card.length(Length::Fixed(FIELD)));
                page.push(hint(match self.computer.card {
                    Card::All => ids::CARD_ALL,
                    _ => ids::CARD_PART,
                }));
            }
        }
        let code = Text::id(ids::CODE_HINT).with("code", self.computer.code.clone());
        page.push(left(code).length(Length::Fixed(LINE)));
        page.push(self.field(Field::Code, ids::CODE));
    }

    fn works<'a>(&'a self, page: &mut Vec<View<'a>>) {
        const PHASES: [(Phase, MsgId); 6] = [
            (Phase::Partitions, ids::PHASE_PARTITIONS),
            (Phase::WritesSystem, ids::PHASE_SYSTEM),
            (Phase::Formats, ids::PHASE_FORMATS),
            (Phase::Apps, ids::PHASE_APPS),
            (Phase::WritesTable, ids::PHASE_TABLE),
            (Phase::Checks, ids::PHASE_CHECKS),
        ];
        page.push(hint(ids::WORKS_HINT));
        let now = self.state.phase as u8;
        for (phase, name) in PHASES {
            let mark = canvas(28.0, 28.0);
            let (mark, role) = match (phase as u8).cmp(&now) {
                core::cmp::Ordering::Less => {
                    let tick = path().move_to(7.0, 14.0).line_to(12.0, 19.0);
                    let tick = tick.line_to(21.0, 8.0);
                    (mark.stroke_path(tick, 2.5, Role::Ok), Role::Ok)
                }
                core::cmp::Ordering::Equal => {
                    // It beats as long as the installer answers.
                    let radius = [4.0, 6.0, 8.0, 6.0][self.beats as usize % 4];
                    (mark.circle(14.0, 14.0, radius, Role::Accent), Role::Accent)
                }
                core::cmp::Ordering::Greater => (
                    mark.stroke_circle(14.0, 14.0, 5.0, 1.5, Role::TextDim),
                    Role::TextDim,
                ),
            };
            let is_now = phase as u8 == now;
            let percent = match self.state.percent {
                percent @ 0..=100 if is_now => {
                    Text::id(ids::PERCENT).with("percent", i64::from(percent))
                }
                _ => Text::data(""), // i18n: data (empty)
            };
            let name = left(Text::id(name)).color(if is_now { Role::Text } else { role });
            page.push(
                row(vec![
                    Element::from(mark).length(Length::Fixed(28)),
                    name.fill(),
                    left(percent).length(Length::Fixed(90)),
                ])
                .spacing(8)
                .length(Length::Fixed(30)),
            );
        }
        page.push(room(8));
        // How long some parts take is not known. Then a piece of the bar goes to and fro.
        let (from, width) = match self.state.percent {
            percent @ 0..=100 => (0.0, f32::from(percent) * 8.0),
            _ => {
                let at = self.beats % 16;
                (at.min(16 - at) as f32 * 80.0, 160.0)
            }
        };
        let bar = canvas(800.0, 8.0)
            .fit(toren_gui::app::Fit::Stretch)
            .fill_rect(0.0, 0.0, 800.0, 8.0, Role::SurfaceRaised)
            .fill_rect(from, 0.0, width, 8.0, Role::Accent);
        page.push(Element::from(bar).length(Length::Fixed(8)));
    }
}
