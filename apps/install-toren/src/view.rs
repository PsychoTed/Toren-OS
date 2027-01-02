// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pages.

use crate::MANAGES;
use crate::devices::Works;
use crate::field::{Field, WORDS, field};
use crate::ids;
use crate::setup::{Act, Msg, Page, Setup, System, Way, asks_about_card};
use crate::shown;
use crate::wifi;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    Align, Element, Layout, Length, MsgId, Role, SCROLL_BAR, Text, TextSize, button, canvas,
    checkbox, column, grid, label, list, path, row,
};
use toren_settings::{Keymap, Language};
use toren_setup::plan::{Fate, Plan};
use toren_setup::{BROWSER, Card, DRIVERS, Format, GAMES, NO_DRIVERS, Phase, Use};

type View<'a> = Element<'a, Msg>;

/// One line, and two, of ordinary text.
const LINE: u32 = 24;
const TWO_LINES: u32 = 46;
const THREE_LINES: u32 = 68;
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

fn room_beside<'a>(width: u32) -> View<'a> {
    left(Text::data("")).length(Length::Fixed(width)) // i18n: data (empty)
}

/// A network's name can be any bytes.
fn readable(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    name.chars().filter(|c| !c.is_control()).collect()
}

/// Four bars, as many of them bright as the network is strong.
fn strength<'a>(of: u8) -> View<'a> {
    let bars = (0..4u8).fold(canvas(26.0, 20.0), |canvas, bar| {
        let height = 5.0 + 4.0 * f32::from(bar);
        let role = if of > bar * 25 {
            Role::Accent
        } else {
            Role::SurfaceRaised
        };
        canvas.fill_rect(1.0 + 6.0 * f32::from(bar), 19.0 - height, 4.0, height, role)
    });
    Element::from(bars).length(Length::Fixed(26))
}

impl<S: System> Setup<S> {
    pub fn show(&self) -> View<'_> {
        let mut page = vec![];
        let heading = match self.page {
            Page::Looks => ids::LOOKS,
            Page::NoWay if MANAGES => ids::NO_WAY_HERE,
            Page::NoWay => ids::NO_WAY,
            Page::Place => ids::PLACE,
            Page::Network => ids::NETWORK,
            Page::Disk => ids::DISK,
            Page::Size => ids::SIZE,
            Page::Table if MANAGES => ids::DISKS_TITLE,
            Page::Table => ids::TABLE,
            Page::Devices => ids::DEVICES,
            Page::Programs => ids::PROGRAMS,
            Page::Password => ids::PASSWORD_PAGE,
            Page::Words | Page::Repeat => ids::WORDS_PAGE,
            Page::Check => ids::CHECK,
            Page::Works if self.state.phase == Phase::Asks => ids::ASKS,
            Page::Works if self.only_disk() => ids::CHANGES_DISK,
            Page::Works => ids::WORKS,
            Page::Done if self.only_disk() => ids::DONE_DISK,
            Page::Done => ids::DONE,
            Page::Failed if self.only_disk() => ids::FAILED_DISK,
            Page::Failed => ids::FAILED,
        };
        let mut top = vec![left(Text::id(heading)).size(TextSize::Title).fill()];
        let (at, of) = self.step();
        let walks = !matches!(
            self.page,
            Page::Looks | Page::NoWay | Page::Works | Page::Done | Page::Failed
        );
        if walks && !MANAGES {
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
            Page::Network => self.network_page(&mut page),
            Page::Devices => self.devices_page(&mut page),
            Page::Disk => self.disk_page(&mut page),
            Page::Size => self.size(&mut page),
            Page::Table => self.table(&mut page),
            Page::Programs => self.programs_page(&mut page),
            Page::Password => self.password(&mut page),
            Page::Words => self.words(&mut page),
            Page::Repeat => self.repeat(&mut page),
            Page::Check => self.check(&mut page),
            Page::Works if self.state.phase == Phase::Asks => self.asks(&mut page),
            Page::Works => self.works(&mut page),
            Page::Done => {
                let hint = match (self.only_disk(), &self.computer) {
                    _ if MANAGES => ids::DONE_DISKS_HINT,
                    (true, _) => ids::DONE_DISK_HINT,
                    (_, computer) if computer.stick => ids::DONE_STICK_HINT,
                    (_, computer) if computer.usb => ids::DONE_USB_HINT,
                    _ => ids::DONE_HINT,
                };
                page.push(left(Text::id(hint)).length(Length::Fixed(TWO_LINES)));
                let button = |name, message| act(name, message).length(Length::Fixed(200));
                let mut buttons = Vec::new();
                if self.only_disk() {
                    let again = (!self.restarts).then_some(Msg::Again);
                    buttons.push(button(ids::MORE_DISKS, again));
                }
                // In a running Toren it is in the menu, as always.
                if !MANAGES {
                    buttons.push(match self.restarts {
                        true => button(ids::RESTARTS, None),
                        false => button(ids::RESTART, Some(Msg::Restart)),
                    });
                }
                buttons.push(rest());
                page.push(row(buttons).length(Length::Fixed(38)));
                if !self.only_disk() && self.programs != 0 {
                    let coming = left(Text::id(ids::DONE_PROGRAMS));
                    page.push(coming.length(Length::Fixed(THREE_LINES)));
                }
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
                let hint = match self.only_disk() {
                    true => ids::FAILED_DISK_HINT,
                    false => ids::FAILED_HINT,
                };
                page.push(left(Text::id(hint)).length(Length::Fixed(100)));
                // i18n: data (the installer's own words, for who helps)
                let why = left(Text::data(self.state.why.as_str()));
                page.push(why.color(Role::Error).length(Length::Fixed(TWO_LINES)));
                page.push(act(ids::AGAIN, Some(Msg::Again)).length(Length::Fixed(FIELD)));
            }
        }
        // A list takes the room that is left.
        if !matches!(
            self.page,
            Page::Place | Page::Network | Page::Devices | Page::Size | Page::Table | Page::Check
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
        let item = self.chosen_item().filter(|_| self.page == Page::Table);
        let part = item.and_then(|item| item.part);
        let runs = part.is_some_and(|(part, _)| part.runs);
        let runs = runs.then_some(ids::RUNS_FROM);
        let (said, role) = match self.trouble.or(runs).or(self.missing()) {
            Some(why) => (why, Role::Warning),
            None => (ids::NOTHING_WRITTEN, Role::TextDim),
        };
        let said = left(Text::id(said)).status().color(role);
        let is_first = self.page == if MANAGES { Page::Table } else { Page::Place };
        let back = (!is_first).then_some(Msg::Back);
        let next = self.can_go_on().then_some(Msg::Next);
        let on = match self.page {
            Page::Check if self.only_disk() => ids::CHANGE_DISK,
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

    fn network_page<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let network = &self.network;
        page.push(hint(ids::NETWORK_HINT));
        let named = |id| Text::id(id).with("name", readable(&network.about));
        let (said, role) = match network.status {
            None => (Text::id(ids::NETWORK_SILENT), Role::TextDim),
            Some(wifi::JOINED) => (named(ids::NETWORK_JOINED), Role::Ok),
            Some(wifi::JOINING) => (named(ids::NETWORK_JOINING), Role::Text),
            Some(wifi::WRONG_PASSWORD) => (Text::id(ids::NETWORK_WRONG_PASSWORD), Role::Warning),
            Some(wifi::NOT_FOUND) => (Text::id(ids::NETWORK_NOT_FOUND), Role::Warning),
            _ if network.cable => (Text::id(ids::NETWORK_CABLE), Role::Ok),
            Some(wifi::WAITING) => (Text::id(ids::NETWORK_STARTS), Role::TextDim),
            Some(wifi::NO_CARD) => (Text::id(ids::NETWORK_NO_CARD), Role::TextDim),
            _ => (Text::id(ids::NETWORK_CHOOSE), Role::Text),
        };
        page.push(left(said).color(role).length(Length::Fixed(TWO_LINES)));
        if asks_about_card(&self.computer) {
            page.push(hint(ids::NETWORK_CARD));
        }
        let near = list(network.near.len(), |at| {
            let near = &network.near[at];
            let login = match near.login {
                wifi::NO_LOGIN => ids::LOGIN_OPEN,
                wifi::PASSWORD_LOGIN => ids::LOGIN_PASSWORD,
                _ => ids::LOGIN_OTHER,
            };
            row(vec![
                edge(),
                // i18n: data (the network's own name)
                left(Text::data(readable(&near.name))).truncate().fill(),
                cell(Text::id(login), 220).color(Role::TextDim),
                strength(near.strength),
                room_beside(SCROLL_BAR),
            ])
            .spacing(8)
        })
        .name(Text::id(ids::NETWORKS))
        .selected(network.chosen)
        .on_select(Msg::Near);
        page.push(Element::from(near).id("networks"));
        let join = (network.request(self.fields.get(Field::Wifi))).map(|_| Msg::Join);
        let join = act(ids::JOIN, join).length(Length::Fixed(200));
        let field = match network.needs_password() {
            true => self.field(Field::Wifi, ids::WIFI_PASSWORD).fill(),
            false => rest(),
        };
        page.push(
            row(vec![field, join])
                .spacing(8)
                .length(Length::Fixed(FIELD)),
        );
    }

    /// The computer's disks. At most three at a time, and the others by scrolling.
    fn disks_list<'a>(&'a self, page: &mut Vec<View<'a>>) {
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
                .length(Length::Fixed((rows * ROW).max(56))),
        );
    }

    fn disk_page<'a>(&'a self, page: &mut Vec<View<'a>>) {
        self.disks_list(page);
        if let Some(plan) = &self.plan {
            let now = Plan::new(plan.disk.clone());
            page.push(self.bar(&now, None, ids::BAR_NOW));
        }
        let whole = match self.computer.stick {
            true => ids::WAY_WHOLE_STICK,
            false => ids::WAY_WHOLE_HINT,
        };
        let ways = [
            (Way::Finish, ids::WAY_FINISH, ids::WAY_FINISH_HINT),
            (Way::Beside, ids::WAY_BESIDE, ids::WAY_BESIDE_HINT),
            (Way::Own, ids::WAY_OWN, ids::WAY_OWN_HINT),
            (Way::Whole, ids::WAY_WHOLE, whole),
            (Way::Disk, ids::WAY_DISK, ids::WAY_DISK_HINT),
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

    fn devices_page<'a>(&'a self, page: &mut Vec<View<'a>>) {
        page.push(hint(ids::DEVICES_HINT));
        let all = list(self.devices.len(), |at| {
            let device = &self.devices[at];
            let role = match device.works {
                Works::Yes | Works::HasDriver => Role::Ok,
                Works::No => Role::Warning,
                _ => Role::Text,
            };
            row(vec![
                edge(),
                cell(Text::id(device.kind.said()), 150),
                // i18n: data (the maker's own name)
                left(Text::data(device.name.as_str()))
                    .color(Role::TextDim)
                    .truncate()
                    .fill(),
                cell(Text::id(device.works.said()), 300).color(role),
                room_beside(SCROLL_BAR),
            ])
            .spacing(8)
        })
        .name(Text::id(ids::DEVICES));
        page.push(Element::from(all).id("devices"));
        page.push(hint(ids::DEVICES_MORE));
    }

    fn programs_page<'a>(&'a self, page: &mut Vec<View<'a>>) {
        page.push(hint(ids::PROGRAMS_HINT));
        let drivers = (DRIVERS, ids::PROGRAM_DRIVERS, ids::PROGRAM_DRIVERS_HINT);
        let all = [
            (GAMES, ids::PROGRAM_GAMES, ids::PROGRAM_GAMES_HINT),
            (BROWSER, ids::PROGRAM_BROWSER, ids::PROGRAM_BROWSER_HINT),
        ];
        let drivers = self.fetches_drivers().then_some(drivers);
        for (which, name, about) in drivers.into_iter().chain(all) {
            let chosen = checkbox(Text::id(name), self.programs & which != 0);
            let change = if which == DRIVERS {
                DRIVERS | NO_DRIVERS
            } else {
                which
            };
            let chosen = chosen.on_press(Msg::Program(change));
            page.push(chosen.length(Length::Fixed(FIELD)));
            // These two say so little that one line is enough, and the page needs the room.
            let lines = if which == DRIVERS { TWO_LINES } else { LINE };
            page.push(hint(about).length(Length::Fixed(lines)));
        }
        let updates = checkbox(Text::id(ids::UPDATES), self.updates).on_press(Msg::Updates);
        page.push(updates.length(Length::Fixed(FIELD)));
        page.push(hint(ids::UPDATES_HINT));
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
                    match part.runs {
                        true => (Text::id(ids::RUNS), Role::TextDim),
                        false => shown::fate(*fate),
                    },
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
        if MANAGES {
            self.disks_list(page);
            if let Some(why) = self.closed(Way::Disk) {
                page.push(hint(why));
                page.push(rest());
                return;
            }
        }
        let Some(plan) = &self.plan else { return };
        let damaged = MANAGES && plan.damaged();
        page.push(match damaged {
            true => left(Text::id(ids::DAMAGED_HINT)).length(Length::Fixed(TWO_LINES)),
            false if MANAGES => line(ids::DISKS_HINT),
            false => line(ids::TABLE_HINT),
        });
        page.push(self.bar(plan, Some(self.item), ids::BAR_AFTER));
        page.push(self.items(plan, true));
        if let Some(doing) = self.act {
            return self.act_on_item(doing, page);
        }
        let item = self.chosen_item();
        let part = item.as_ref().and_then(|item| item.part.as_ref());
        let runs = part.is_some_and(|(part, _)| part.runs);
        let can = plan.editable() && !runs;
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
        let mut buttons = vec![
            act(ids::ACT_NEW, is_free.then_some(Msg::Act(Act::New))),
            act(ids::ACT_FORMAT, formats.then_some(Msg::Act(Act::Format))),
            act(delete, (can && part.is_some()).then_some(Msg::Delete)),
        ];
        if !self.only_disk() {
            let toren = is_free.then_some(Msg::Act(Act::Toren));
            buttons.insert(0, act(ids::ACT_TOREN, toren));
        }
        page.push(row(buttons).spacing(8).length(Length::Fixed(FIELD)));
        let mut all = vec![
            act(
                ids::EMPTY,
                (!plan.emptied() && !plan.runs()).then_some(Msg::Empty),
            ),
            act(ids::UNDO_ALL, plan.changed().then_some(Msg::UndoAll)),
        ];
        if damaged {
            let repair = (!plan.repaired()).then_some(Msg::Repair);
            all.insert(0, act(ids::REPAIR, repair));
        }
        page.push(row(all).spacing(8).length(Length::Fixed(FIELD)));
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
            let swaps = self.plan.as_ref().is_some_and(Plan::may_swap);
            let formats = formats.iter().filter(|f| **f != Format::Swap || swaps);
            let formats = formats.map(|format| {
                let choice = button(shown::format_name(*format))
                    .on_press(Msg::Format(*format))
                    .selected(self.format == *format);
                // The rest of the row is for the longer ones.
                match format {
                    Format::ExFat | Format::Fat32 => choice.length(Length::Fixed(90)),
                    _ => choice,
                }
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
                Format::Swap => ids::ABOUT_SWAP,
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
            if plan.repaired() {
                let nothing = Text::data(""); // i18n: data (empty)
                lines.push((ids::REPAIR, Role::Ok, nothing, String::new()));
            }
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
        let about = match self.way {
            Some(Way::Finish) => ids::CHECK_FINISH,
            Some(Way::Disk) if MANAGES => ids::CHECK_DISKS,
            Some(Way::Disk) => ids::CHECK_DISK,
            _ => ids::CHECK_HINT,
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
        if !finish && !self.only_disk() {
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
        if MANAGES {
            return page.push(hint(ids::CHECK_KEYS));
        }
        let code = Text::id(ids::CODE_HINT).with("code", self.computer.code.clone());
        page.push(left(code).length(Length::Fixed(LINE)));
        page.push(self.field(Field::Code, ids::CODE));
    }

    /// Nothing is written yet: the person has to allow it where no program can.
    fn asks<'a>(&'a self, page: &mut Vec<View<'a>>) {
        let keys = left(Text::id(ids::ASKS_KEYS)).color(Role::TextBright);
        page.push(keys.size(TextSize::Title).length(Length::Fixed(38)));
        page.push(left(Text::id(ids::ASKS_HINT)).length(Length::Fixed(130)));
        let not_now = act(ids::CANCEL, Some(Msg::NotNow)).length(Length::Fixed(200));
        page.push(row(vec![not_now, rest()]).length(Length::Fixed(FIELD)));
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
        page.push(hint(match self.only_disk() {
            true => ids::WORKS_DISK,
            false => ids::WORKS_HINT,
        }));
        let now = self.state.phase as u8;
        let phases = match self.only_disk() {
            true => &PHASES[..1],
            false => &PHASES[..],
        };
        for &(phase, name) in phases {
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
