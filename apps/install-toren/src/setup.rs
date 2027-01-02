// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the person has answered so far, and what follows from it. Nothing is written before the last page.

use crate::MANAGES;
use crate::devices::{Device, Works, devices};
use crate::field::{Field, Fields, WORDS};
use crate::ids;
use crate::network::Network;
use crate::places::{Place, fold, places};
use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::time::Duration;
use fat_format::Kind;
use toren_gui::app::{
    App, Element, Key, KeyEvent, Layout, Modifiers, MsgId, Named, Task, Text, Timer, WindowSpec,
    every,
};
use toren_settings::{Keymap, Language, logs};
use toren_setup::plan::{GIB, MIB, Plan, Refused, TOREN_MIN};
use toren_setup::{
    Card, Computer, DRIVERS, Disk, Format, NO_DRIVERS, Order, Phase, Range, Refusal, Request, Room,
    Secrets, State, Use,
};
use toren_time::Zone;
use zeroize::Zeroizing;

/// A shorter password has to be confirmed.
const STRONG: usize = 12;
/// So many questions without an answer mean that the installer is gone.
const SILENT: u8 = 5;
/// What a partition for sharing files is called at first.
const SHARED: &str = "SHARED";

pub enum Job {
    Installer(Request),
    Setting(logs::Request),
    /// To the driver VM: the operation of protocol 11, and what goes with it.
    Wifi(u32, Zeroizing<Vec<u8>>),
}

pub enum Answer {
    Computer(Computer),
    Disk(Disk),
    Secrets(Secrets),
    /// The installation has begun, or why it has not.
    Begun(Refusal),
    State(State),
    /// Whether the computer restarts now.
    Restarts(bool),
    /// Whether the language or the keyboard layout was changed.
    Setting(bool),
    /// The driver VM's. `None`: it does not answer.
    Wifi(Option<Vec<u8>>),
    /// There is no answer.
    None,
}

/// What the window needs of the system.
pub trait System {
    /// One job at a time.
    fn start(&mut self, job: Job);
    /// The answer to the last job, once.
    fn answer(&mut self) -> Option<Answer>;
    /// That this window uses now.
    fn language(&self) -> &'static str;
    fn keyboard(&self) -> Layout;
    /// What the kernel knows about the devices (`sys_info`, kind 9).
    fn devices(&self) -> Vec<u8>;
    /// For which words of the recovery key are asked for. Not secret.
    fn numbers(&self) -> [u8; WORDS];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page {
    /// The installer is asked about the computer.
    Looks,
    /// It does not answer, or there is no disk.
    NoWay,
    Place,
    /// The network. Everything works without.
    Network,
    /// What Toren can do with this computer.
    Devices,
    Disk,
    Size,
    /// Every partition by itself.
    Table,
    /// What the installed Toren fetches.
    Programs,
    Password,
    Words,
    /// Four of the words are typed back.
    Repeat,
    Check,
    Works,
    Done,
    Failed,
}

/// How Toren gets its part of the disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Way {
    Beside,
    Own,
    Whole,
    /// Only the last write of an installation that was cut off is missing.
    Finish,
    /// Toren gets none: the partitions are changed, and nothing is installed.
    Disk,
}

/// What is asked about one item of the table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Act {
    Toren,
    New,
    Format,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Poll,
    /// The language may have changed.
    Look,
    /// How far is it?
    Ask,
    /// Look at the network.
    Listen,
    Near(usize),
    Join,
    /// One of the bits of [`Order::programs`], or both about drivers, of which one is always set.
    Program(u8),
    Updates,
    Next,
    Back,
    Again,
    Restart,
    Language(Language),
    Keymap(Keymap),
    City(usize),
    Disk(usize),
    Way(Way),
    Share,
    /// An item of the table.
    Item(usize),
    Act(Act),
    Format(Format),
    Apply,
    Cancel,
    /// Not to be allowed behind Ctrl+Alt+Del after all.
    NotNow,
    Delete,
    Empty,
    UndoAll,
    Repair,
    Encrypted(bool),
    Suggest,
    Weak,
    Card,
    Field(Field),
    Type(char),
    Erase,
    Enter,
}

/// What the running job is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Computer,
    Disk,
    Secrets,
    Begin,
    State,
    Restart,
    Setting,
    Wifi(u32),
}

pub struct Setup<S> {
    pub system: S,
    pub page: Page,
    asked: Option<Asked>,
    queue: VecDeque<(Asked, Job)>,
    pub computer: Computer,
    /// As many as have been looked at.
    pub disks: Vec<Disk>,
    /// Which of them.
    pub disk: usize,
    pub way: Option<Way>,
    pub plan: Option<Plan>,
    /// Make a partition of what Toren leaves.
    pub share: bool,
    /// Which of the plan's items is chosen.
    pub item: usize,
    pub act: Option<Act>,
    pub format: Format,
    pub places: Vec<Place>,
    /// The rows of the list, as indexes in `places`.
    pub found: Vec<usize>,
    pub city: Option<usize>,
    /// The zone that was chosen, whatever the search shows.
    pub zone: Zone,
    /// The language of `places`.
    language: &'static str,
    pub fields: Fields,
    pub typed: Option<Field>,
    pub encrypted: bool,
    pub suggests: bool,
    pub weak: bool,
    pub card: bool,
    pub network: Network,
    pub devices: Vec<Device>,
    pub programs: u8,
    /// Look for a newer version by itself.
    pub updates: bool,
    pub secrets: Option<Secrets>,
    /// Which words are asked for, from 0.
    pub asked_words: [usize; WORDS],
    pub state: State,
    /// How many times the installer has answered: what moves on the page moves with it.
    pub beats: u32,
    /// The computer was asked to restart.
    pub restarts: bool,
    /// How many times in a row there was no state.
    silent: u8,
    /// Why it does not go on.
    pub trouble: Option<MsgId>,
}

impl<S: System> Setup<S> {
    pub fn new(system: S) -> Self {
        let mut setup = Self {
            system,
            page: Page::Looks,
            asked: None,
            queue: VecDeque::new(),
            computer: Computer::default(),
            disks: Vec::new(),
            disk: 0,
            way: None,
            plan: None,
            share: false,
            item: 0,
            act: None,
            format: Format::ExFat,
            places: Vec::new(),
            found: Vec::new(),
            city: None,
            zone: Zone::UTC,
            language: "",
            fields: Fields::new(),
            typed: None,
            encrypted: true,
            suggests: false,
            weak: false,
            card: false,
            network: Network::default(),
            devices: Vec::new(),
            programs: 0,
            // Ticked from the start (John, 2027-01-01): who does not want it unticks it.
            updates: true,
            secrets: None,
            asked_words: [0; WORDS],
            state: State::default(),
            beats: 0,
            restarts: false,
            silent: 0,
            trouble: None,
        };
        // An installation that a closed window began goes on.
        setup.ask(Asked::State, Request::State);
        setup
    }

    fn ask(&mut self, asked: Asked, request: Request) {
        self.queue.push_back((asked, Job::Installer(request)));
        self.go_on();
    }

    fn go_on(&mut self) {
        if self.asked.is_none()
            && let Some((asked, job)) = self.queue.pop_front()
        {
            self.asked = Some(asked);
            self.system.start(job);
        }
    }

    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    fn poll(&mut self) {
        let Some(asked) = self.asked else { return };
        let Some(answer) = self.system.answer() else {
            return;
        };
        self.asked = None;
        self.take(asked, answer);
        self.go_on();
    }

    fn take(&mut self, asked: Asked, answer: Answer) {
        match answer {
            Answer::State(state) => {
                self.silent = 0;
                self.beats = self.beats.wrapping_add(1);
                let page = match state.phase {
                    Phase::Waits => None,
                    Phase::Done => Some(Page::Done),
                    Phase::Failed => Some(Page::Failed),
                    _ => Some(Page::Works),
                };
                self.state = state;
                match page {
                    Some(page) => {
                        // A window that is opened during it does not know the computer.
                        if self.page == Page::Looks {
                            self.ask(Asked::Computer, Request::Computer);
                        }
                        self.page = page;
                    }
                    // Nobody allowed it, or the person took it back.
                    None if MANAGES && self.page == Page::Works => {
                        self.go(Page::Check);
                        self.trouble = Some(ids::NOT_ALLOWED);
                    }
                    None if self.page == Page::Looks => {
                        self.ask(Asked::Computer, Request::Computer);
                    }
                    None => {}
                }
            }
            // An installation goes on, or has ended: its disk is not looked at.
            Answer::Computer(computer)
                if matches!(self.page, Page::Works | Page::Done | Page::Failed) =>
            {
                self.computer = computer;
            }
            Answer::Computer(computer) => {
                if computer.disks == 0 {
                    self.trouble = Some(match (computer.stick, computer.usb) {
                        _ if MANAGES => ids::NO_DISK_HERE,
                        (true, _) => ids::NO_DISK_STICK,
                        (_, true) => ids::NO_DISK_USB,
                        _ => ids::NO_DISK,
                    });
                    self.page = Page::NoWay;
                }
                self.computer = computer;
                self.look_at_the_next_disk();
            }
            Answer::Disk(disk) => {
                self.disks.push(disk);
                self.look_at_the_next_disk();
            }
            Answer::Secrets(secrets) => {
                self.choose_words(&secrets);
                self.secrets = Some(secrets);
            }
            Answer::Restarts(true) => {}
            Answer::Restarts(false) => {
                self.restarts = false;
                self.trouble = Some(ids::NOT_RESTARTED);
            }
            Answer::Begun(Refusal::None) => {
                self.forget();
                self.state = State::default();
                self.page = Page::Works;
                self.trouble = None;
            }
            Answer::Begun(refusal) => {
                self.trouble = Some(match refusal {
                    Refusal::Busy => ids::REFUSED_BUSY,
                    Refusal::Code => ids::REFUSED_CODE,
                    Refusal::Changed => ids::REFUSED_CHANGED,
                    Refusal::Memory => ids::REFUSED_MEMORY,
                    Refusal::Random => ids::REFUSED_RANDOM,
                    Refusal::Disk => ids::REFUSED_DISK,
                    Refusal::Image => ids::REFUSED_IMAGE,
                    Refusal::Runs => ids::RUNS_FROM,
                    Refusal::Order | Refusal::None => ids::REFUSED_ORDER,
                });
                self.fields.clear(Field::Code);
                if refusal == Refusal::Changed {
                    self.look_again();
                }
            }
            Answer::Wifi(answer) => {
                if let Asked::Wifi(op) = asked
                    && self.network.take(op, answer.as_deref())
                    && self.page == Page::Network
                    && self.network.needs_password()
                {
                    // To type it again.
                    self.typed = Some(Field::Wifi);
                }
            }
            Answer::Setting(true) => self.trouble = None,
            Answer::Setting(false) => self.trouble = Some(ids::NOT_CHANGED),
            Answer::None => match asked {
                Asked::Wifi(op) => {
                    self.network.take(op, None);
                }
                Asked::Setting => self.trouble = Some(ids::NOT_CHANGED),
                // Asked again in a while, but not for ever: it can have ended.
                Asked::State if self.page == Page::Works => {
                    self.silent += 1;
                    if self.silent == SILENT {
                        self.state.why = if MANAGES {
                            "the program that changes disks has ended"
                        } else {
                            "the installer has ended"
                        }
                        .into();
                        self.page = Page::Failed;
                    }
                }
                Asked::Begin | Asked::Secrets => self.trouble = Some(ids::REFUSED_DISK),
                // A disk that does not answer is not there; the numbers of the others stay as they are.
                Asked::Disk => {
                    self.disks.push(Disk {
                        sector_size: 512,
                        room: Room::Damaged,
                        ..Disk::default()
                    });
                    self.look_at_the_next_disk();
                }
                _ => {
                    self.trouble = Some(match MANAGES {
                        true => ids::NO_ANSWER_HERE,
                        false => ids::NO_ANSWER,
                    });
                    self.page = Page::NoWay;
                }
            },
        }
    }

    fn look_at_the_next_disk(&mut self) {
        if self.disks.len() < usize::from(self.computer.disks) {
            self.ask(Asked::Disk, Request::Disk(self.disks.len() as u8));
        } else if MANAGES {
            if self.page == Page::Looks {
                self.go(Page::Table);
                self.choose_disk(self.disk.min(self.disks.len().saturating_sub(1)));
            }
        } else if self.page == Page::Looks {
            self.page = Page::Place;
            self.typed = Some(Field::City);
            self.look_at_the_language();
            // With one disk there is nothing to choose.
            self.choose_disk(0);
        } else if self.page == Page::Disk {
            self.choose_disk(self.disk.min(self.disks.len().saturating_sub(1)));
        }
    }

    /// The disks are not as they were.
    fn look_again(&mut self) {
        self.disks.clear();
        self.plan = None;
        self.way = None;
        self.go(if MANAGES { Page::Looks } else { Page::Disk });
        // A window that was opened during an installation has not asked before.
        self.ask(Asked::Computer, Request::Computer);
    }

    /// Nothing secret is kept longer than it is of use.
    fn forget(&mut self) {
        self.secrets = None;
        // The network is for the Toren that may still be installed.
        if !self.only_disk() {
            self.network.forget();
        }
        let words = (0..WORDS).map(Field::Word);
        for field in words.chain([Field::Password, Field::Again, Field::Code, Field::Wifi]) {
            self.fields.clear(field);
        }
    }

    fn choose_words(&mut self, secrets: &Secrets) {
        let count = secrets.words.split(' ').count().max(WORDS);
        let mut all: Vec<usize> = (0..count).collect();
        for (at, number) in self.system.numbers().iter().enumerate() {
            let other = at + usize::from(*number) % (count - at);
            all.swap(at, other);
        }
        for (at, place) in self.asked_words.iter_mut().zip(all) {
            *at = place;
        }
        self.asked_words.sort_unstable();
    }

    pub fn word(&self, at: usize) -> &str {
        let words = self.secrets.as_ref().map(|secrets| &secrets.words);
        words
            .and_then(|words| words.split(' ').nth(at))
            .unwrap_or_default()
    }

    /// The whole word, or its first four letters: no two words of the list have the same.
    pub fn word_is_right(&self, at: usize) -> bool {
        let typed = self.fields.get(Field::Word(at));
        let Some(place) = self.asked_words.get(at) else {
            return false;
        };
        let word = self.word(*place);
        let same = |part: &str| part.eq_ignore_ascii_case(typed);
        !typed.is_empty() && (same(word) || word.get(..4).is_some_and(same))
    }

    /// Follows the window's language, which the settings service changes.
    fn look_at_the_language(&mut self) {
        let language = self.system.language();
        if language == self.language {
            return;
        }
        // A first guess, until the person chooses.
        let guess = |language| match language {
            "sv" => Zone::from_name("Europe/Stockholm").unwrap_or(Zone::UTC),
            "de" => Zone::from_name("Europe/Berlin").unwrap_or(Zone::UTC),
            "fr" => Zone::from_name("Europe/Paris").unwrap_or(Zone::UTC),
            _ => Zone::UTC,
        };
        if self.zone == guess(self.language) {
            self.zone = guess(language);
        }
        self.language = language;
        self.places = places(language);
        self.search();
    }

    fn search(&mut self) {
        let text = fold(self.fields.get(Field::City));
        let text = text.trim();
        let places = self.places.iter().enumerate();
        self.found = places
            .filter(|(_, place)| place.matches(text))
            .map(|(at, _)| at)
            .collect();
        self.city = if text.is_empty() {
            let mut rows = self.found.iter();
            rows.position(|at| self.places[*at].zone == self.zone)
        } else {
            (!self.found.is_empty()).then_some(0)
        };
        self.use_city();
    }

    fn use_city(&mut self) {
        let place = self.city.and_then(|row| self.found.get(row));
        if let Some(place) = place.and_then(|at| self.places.get(*at)) {
            self.zone = place.zone;
        }
    }

    pub fn zone_city(&self) -> &'static str {
        let place = self.places.iter().find(|place| place.zone == self.zone);
        place.map_or(self.zone.name(), |place| place.city)
    }

    pub fn chosen(&self) -> Option<&Disk> {
        self.disks.get(self.disk)
    }

    fn choose_disk(&mut self, at: usize) {
        self.disk = at;
        let plan = if MANAGES { Plan::asked } else { Plan::new };
        self.plan = self.chosen().cloned().map(plan);
        let is_open = |way: &Way| self.closed(*way).is_none();
        // What takes nothing away is chosen at once, and nothing that does.
        let mut ways = [Way::Finish, Way::Beside].into_iter();
        self.way = if MANAGES {
            Some(Way::Disk)
        } else {
            ways.find(is_open)
        };
        self.begin_way();
    }

    /// Why this way is not open on the chosen disk.
    pub fn closed(&self, way: Way) -> Option<MsgId> {
        let Some(disk) = self.chosen() else {
            return Some(ids::REFUSED_DISK);
        };
        if self.computer.stick && way != Way::Whole {
            return Some(ids::CLOSED_STICK);
        }
        match way {
            Way::Whole if disk.size() < TOREN_MIN => Some(ids::CLOSED_SMALL),
            Way::Whole => None,
            Way::Own if disk.size() < TOREN_MIN => Some(ids::CLOSED_SMALL),
            Way::Own if disk.room == Room::Damaged => Some(ids::CLOSED_DAMAGED),
            Way::Own => None,
            // There it can be repaired.
            Way::Disk => (disk.room == Room::Damaged && !MANAGES).then_some(ids::CLOSED_DAMAGED),
            Way::Finish => (disk.room != Room::CutOff).then_some(ids::CLOSED_NOT_CUT_OFF),
            Way::Beside => match disk.room {
                Room::Free if disk.editable => None,
                Room::Free | Room::NoTable => Some(ids::CLOSED_NO_TABLE),
                Room::Empty => Some(ids::CLOSED_EMPTY),
                Room::Damaged => Some(ids::CLOSED_DAMAGED),
                Room::Installed => Some(ids::CLOSED_INSTALLED),
                Room::Full => Some(ids::CLOSED_FULL),
                Room::Small if disk.windows => Some(ids::CLOSED_NO_SPACE_WINDOWS),
                Room::Small => Some(ids::CLOSED_NO_SPACE),
                Room::CutOff => Some(ids::CLOSED_CUT_OFF),
            },
        }
    }

    fn begin_way(&mut self) {
        self.fields.clear(Field::Size);
        self.share = false;
        self.act = None;
        self.item = 0;
        self.trouble = None;
        if let Some(plan) = &mut self.plan {
            plan.undo_all();
        }
        self.place_toren();
    }

    /// The bytes that Toren can have at most, on the page about its size.
    pub fn most(&self) -> u64 {
        let Some(plan) = &self.plan else { return 0 };
        let mut empty = plan.clone();
        match self.way {
            Some(Way::Beside) => empty.undo_all(),
            _ => empty.empty().unwrap_or_default(),
        }
        empty.largest().map_or(0, |area| empty.disk.bytes(area))
    }

    /// Plans what the page about the size says.
    fn place_toren(&mut self) {
        let whole = self.way == Some(Way::Whole);
        if !whole && self.way != Some(Way::Beside) {
            return;
        }
        let bytes = gib(self.fields.get(Field::Size));
        let most = self.most();
        let Some(plan) = &mut self.plan else { return };
        if whole {
            // Nothing runs from a disk in the boot that installs.
            plan.empty().unwrap_or_default();
        } else {
            plan.undo_all();
        }
        self.trouble = None;
        let space = plan.largest();
        let placed = match (space, bytes) {
            (Some(_), Some(bytes)) if bytes > most => Err(Refused::Item),
            (Some(space), bytes) => plan.place(space, bytes),
            (None, _) => Err(Refused::Small),
        };
        if let Err(refused) = placed {
            self.trouble = Some(match refused {
                Refused::Item => ids::SIZE_TOO_LARGE,
                _ => ids::SIZE_TOO_SMALL,
            });
            return;
        }
        let after = plan.toren().map(|area| area.1);
        // What is left of the same space.
        let rest = plan.items().into_iter().find(|item| {
            item.part.is_none() && after.is_some_and(|after| item.area.0 == after + 1)
        });
        if self.share
            && let Some(rest) = rest
        {
            let _ = plan.create(rest.area, None, Format::ExFat, SHARED);
        }
    }

    /// There is something left of the space, for a partition of its own.
    pub fn can_share(&self) -> bool {
        let used = gib(self.fields.get(Field::Size));
        let least = toren_setup::plan::DATA_MIN;
        used.is_some_and(|used| {
            self.most()
                .checked_sub(used)
                .is_some_and(|rest| rest >= least)
        })
    }

    /// The chosen item of the table: where it is, and the partition in it.
    pub fn chosen_item(&self) -> Option<toren_setup::plan::Item> {
        self.plan.as_ref()?.items().into_iter().nth(self.item)
    }

    fn begin_act(&mut self, act: Act) {
        self.trouble = None;
        self.act = Some(act);
        self.format = Format::ExFat;
        self.fields.clear(Field::Part);
        self.fields.clear(Field::Name);
        if act == Act::Format
            && let Some((part, _)) = self.chosen_item().and_then(|item| item.part)
            && fat_format::name_fits(Kind::ExFat, &part.name)
        {
            self.fields.set(Field::Name, &part.name);
        }
        self.typed = Some(match act {
            Act::Format => Field::Name,
            Act::Toren | Act::New => Field::Part,
        });
    }

    /// The size that suits the computer's memory, if the person typed none and there is more room than that.
    fn suggest_size(&mut self, format: Format) {
        let Some(item) = self.chosen_item() else {
            return;
        };
        let Some(plan) = &self.plan else { return };
        let size = u64::from(plan.disk.swap).div_ceil(GIB / MIB);
        let suggested = size.to_string();
        let typed = self.fields.get(Field::Part);
        if format == Format::Swap && typed.is_empty() && size * GIB < plan.disk.bytes(item.area) {
            self.fields.set(Field::Part, &suggested);
        } else if format != Format::Swap && self.format == Format::Swap && typed == suggested {
            self.fields.clear(Field::Part);
        }
    }

    fn apply(&mut self) {
        let (Some(act), Some(item)) = (self.act, self.chosen_item()) else {
            return;
        };
        let mut bytes = gib(self.fields.get(Field::Part));
        let name = self.fields.get(Field::Name).trim().to_string();
        let Some(plan) = &mut self.plan else { return };
        if act == Act::New && self.format == Format::Swap && bytes.is_none() {
            // More would seldom be of use.
            let suits = (u64::from(plan.disk.swap) * MIB).next_multiple_of(GIB);
            bytes = Some(suits.min(plan.disk.bytes(item.area)));
        }
        let area = item.area;
        if act != Act::Format && bytes.is_some_and(|bytes| bytes > plan.disk.bytes(area)) {
            self.trouble = Some(ids::SIZE_TOO_LARGE);
            return;
        }
        if act != Act::Toren
            && let Some(why) = unfit(&plan.disk, area, bytes, self.format, &name)
        {
            self.trouble = Some(why);
            return;
        }
        let done = match act {
            Act::Toren => plan.place(area, bytes),
            Act::New => plan.create(area, bytes, self.format, &name).map(|_| ()),
            Act::Format => plan.format(area, self.format, &name),
        };
        self.after_change(done);
    }

    fn after_change(&mut self, done: Result<(), Refused>) {
        self.trouble = done.err().map(|refused| match refused {
            Refused::Table => ids::CLOSED_NO_TABLE,
            Refused::Item => ids::NOT_THIS_ONE,
            Refused::Small => ids::SIZE_TOO_SMALL,
            Refused::Many => ids::TOO_MANY,
            Refused::Runs => ids::RUNS_FROM,
        });
        if self.trouble.is_none() {
            self.act = None;
            self.typed = None;
            let count = self.plan.as_ref().map_or(0, |plan| plan.items().len());
            self.item = self.item.min(count.saturating_sub(1));
        }
    }

    /// Another system stays on the disk, and what starts it goes.
    pub fn loses_its_start(&self) -> bool {
        let Some(plan) = &self.plan else { return false };
        let starts = |usage: Use| usage == Use::Start;
        let system = |usage: Use| matches!(usage, Use::Data | Use::Linux | Use::Recovery);
        let items = plan.items();
        let stays = items.iter().any(|item| {
            let part = item.part.as_ref();
            part.is_some_and(|(part, _)| part.number != 0 && system(part.usage))
        });
        stays && plan.removed().any(|part| starts(part.usage))
    }

    pub fn password_is_weak(&self) -> bool {
        self.fields.get(Field::Password).chars().count() < STRONG
    }

    /// Why the page cannot be left yet, if there is something to say about it.
    pub fn missing(&self) -> Option<MsgId> {
        let password = self.fields.get(Field::Password);
        let again = self.fields.get(Field::Again);
        match self.page {
            Page::Disk if self.way.is_none() => Some(ids::CHOOSE_WAY),
            Page::Table if self.act.is_some() => None,
            Page::Table if self.only_disk() => {
                let is_changed = self.plan.as_ref().is_some_and(Plan::changed);
                (!is_changed).then_some(ids::CHOOSE_CHANGE)
            }
            Page::Table if self.toren().is_none() => Some(ids::CHOOSE_TOREN),
            Page::Password if !self.encrypted => None,
            Page::Password if password.is_empty() => Some(ids::PASSWORD_EMPTY),
            Page::Password if password != again => Some(ids::PASSWORD_DIFFERS),
            Page::Password if self.password_is_weak() && !self.weak => Some(ids::PASSWORD_WEAK),
            Page::Repeat if !(0..WORDS).all(|at| self.word_is_right(at)) => Some(ids::WORDS_WRONG),
            // The desktop asks for it, where no program can see it.
            Page::Check if !MANAGES && !self.code_is_right() => Some(ids::CODE_MISSING),
            _ => None,
        }
    }

    /// The partitions are changed, and Toren is not installed. When it is under way the installer knows: the window can be a new one.
    pub fn only_disk(&self) -> bool {
        match self.page {
            Page::Works | Page::Done | Page::Failed => self.state.only_disk,
            _ => self.way == Some(Way::Disk),
        }
    }

    fn code_is_right(&self) -> bool {
        fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
            let letters = text.chars().filter(|letter| !letter.is_whitespace());
            letters.map(|letter| letter.to_ascii_lowercase())
        }
        let code = &self.computer.code;
        !code.is_empty() && letters(self.fields.get(Field::Code)).eq(letters(code))
    }

    fn toren(&self) -> Option<Range> {
        self.plan.as_ref()?.toren()
    }

    pub fn can_go_on(&self) -> bool {
        let ready = match self.page {
            Page::Place => self.disks.len() == usize::from(self.computer.disks),
            Page::Disk => self.disks.len() == usize::from(self.computer.disks),
            Page::Size => self.toren().is_some() && self.trouble.is_none(),
            Page::Table => self.act.is_none() && !(MANAGES && self.disks.is_empty()),
            Page::Password => !self.encrypted || self.secrets.is_some(),
            Page::Check => self.asked.is_none(),
            Page::Network | Page::Devices | Page::Programs | Page::Words | Page::Repeat => true,
            _ => false,
        };
        ready && self.missing().is_none()
    }

    /// Does a device here need a driver that the installed Toren fetches?
    pub fn fetches_drivers(&self) -> bool {
        self.devices
            .iter()
            .any(|device| device.works == Works::ToFetch)
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.act = None;
        if page == Page::Devices {
            self.devices = devices(&self.system.devices(), &self.network);
            match self.fetches_drivers() {
                true if self.programs & (DRIVERS | NO_DRIVERS) == 0 => self.programs |= DRIVERS,
                true => {}
                false => self.programs &= !(DRIVERS | NO_DRIVERS),
            }
        }
        self.typed = match page {
            Page::Place => Some(Field::City),
            Page::Size => Some(Field::Size),
            Page::Password if self.encrypted => Some(Field::Password),
            Page::Repeat => Some(Field::Word(0)),
            Page::Check if !MANAGES => Some(Field::Code),
            _ => None,
        };
    }

    /// The page after this one, or before it.
    fn beside(&self, forward: bool) -> Option<Page> {
        let finish = self.way == Some(Way::Finish);
        let space = match self.way {
            Some(Way::Own) => Page::Table,
            _ => Page::Size,
        };
        let pages: &[Page] = match (finish, self.encrypted) {
            (true, _) => &[
                Page::Place,
                Page::Network,
                Page::Devices,
                Page::Disk,
                Page::Check,
            ],
            _ if MANAGES => &[Page::Table, Page::Check],
            _ if self.only_disk() => &[
                Page::Place,
                Page::Network,
                Page::Devices,
                Page::Disk,
                Page::Table,
                Page::Check,
            ],
            (_, true) => &[
                Page::Place,
                Page::Network,
                Page::Devices,
                Page::Disk,
                space,
                Page::Programs,
                Page::Password,
                Page::Words,
                Page::Repeat,
                Page::Check,
            ],
            (_, false) => &[
                Page::Place,
                Page::Network,
                Page::Devices,
                Page::Disk,
                space,
                Page::Programs,
                Page::Password,
                Page::Check,
            ],
        };
        let at = pages.iter().position(|page| *page == self.page)?;
        let next = if forward {
            at.checked_add(1)
        } else {
            at.checked_sub(1)
        };
        pages.get(next?).copied()
    }

    /// Which step this is, and of how many.
    pub fn step(&self) -> (usize, usize) {
        let place = match self.page {
            Page::Place => 1,
            Page::Network => 2,
            Page::Devices => 3,
            Page::Disk => 4,
            Page::Size | Page::Table => 5,
            Page::Programs => 6,
            Page::Password => 7,
            Page::Words | Page::Repeat => 8,
            _ => 9,
        };
        (place, 9)
    }

    fn next(&mut self) {
        if !self.can_go_on() {
            return;
        }
        self.trouble = None;
        if self.page == Page::Check {
            self.begin();
        } else if let Some(page) = self.beside(true) {
            self.go(page);
            match page {
                Page::Password if self.secrets.is_none() => {
                    self.ask(Asked::Secrets, Request::Secrets);
                }
                Page::Check => self.fields.clear(Field::Code),
                _ => {}
            }
        }
    }

    fn begin(&mut self) {
        let code = String::from(self.fields.get(Field::Code));
        let disk = self.disk as u8;
        if self.way == Some(Way::Finish) {
            self.ask(Asked::Begin, Request::Finish { disk, code });
            return;
        }
        let Some(plan) = &self.plan else { return };
        let area = self.toren();
        let password = (self.encrypted && area.is_some()).then(|| {
            let typed = self.fields.get(Field::Password);
            let mut password = Zeroizing::new(String::with_capacity(typed.len()));
            password.push_str(typed);
            password
        });
        let order = Order {
            disk,
            table: plan.disk.table,
            sectors: plan.disk.sectors,
            changes: plan.order(),
            area,
            password,
            card: self.card,
            language: self.system.language().into(),
            keyboard: match self.system.keyboard() {
                Layout::Swedish => "se".into(),
                _ => "us".into(),
            },
            zone: self.zone.name().into(),
            network: self.network.kept(),
            programs: self.programs,
            updates: self.updates,
            code,
        };
        self.ask(Asked::Begin, Request::Start(order));
    }

    fn type_in(&mut self, change: impl FnOnce(&mut Fields, Field) -> bool) {
        let Some(field) = self.typed else { return };
        if !change(&mut self.fields, field) {
            return;
        }
        match field {
            Field::City => self.search(),
            Field::Size => {
                self.share &= self.can_share();
                self.place_toren();
            }
            Field::Password | Field::Again => self.weak = false,
            _ => self.trouble = None,
        }
    }

    fn join(&mut self) {
        if let Some((op, request)) = self.network.join(self.fields.get(Field::Wifi)) {
            self.fields.clear(Field::Wifi);
            self.typed = None;
            self.queue
                .push_back((Asked::Wifi(op), Job::Wifi(op, request)));
            self.go_on();
        }
    }

    /// Enter goes to the next field that is empty, and then on.
    fn enter(&mut self) {
        let next = match (self.page, self.typed) {
            (Page::Password, Some(Field::Password)) => Some(Field::Again),
            (Page::Repeat, Some(Field::Word(at))) if at + 1 < WORDS => Some(Field::Word(at + 1)),
            _ => None,
        };
        if self.act.is_some() {
            self.apply();
        } else if self.page == Page::Network && self.typed.is_some() {
            self.join();
        } else if next.is_some() {
            self.typed = next;
        } else if self.page != Page::Check {
            // To write on a disk takes a press on the button.
            self.next();
        }
    }
}

/// The bytes of a whole number of GiB. `None`: nothing is typed.
fn gib(typed: &str) -> Option<u64> {
    let number: u64 = typed.parse().ok()?;
    Some(number.saturating_mul(GIB))
}

/// Why this file system cannot be made with this name, in this many bytes of the space.
fn unfit(
    disk: &Disk,
    area: Range,
    bytes: Option<u64>,
    format: Format,
    name: &str,
) -> Option<MsgId> {
    let kind = match format {
        Format::ExFat => Kind::ExFat,
        Format::Fat32 => Kind::Fat32,
        Format::Windows | Format::Linux | Format::Swap => return None,
    };
    if !fat_format::name_fits(kind, name) {
        return Some(match kind {
            Kind::ExFat => ids::NAME_EXFAT,
            Kind::Fat32 => ids::NAME_FAT32,
        });
    }
    let bytes = bytes.unwrap_or(disk.bytes(area)) / MIB * MIB;
    let sectors = bytes / u64::from(disk.sector_size.max(512));
    match fat_format::size_fits(kind, sectors, disk.sector_size) {
        Ok(()) => None,
        Err(fat_format::Error::TooSmall) => Some(ids::SIZE_TOO_SMALL),
        Err(_) => Some(ids::FAT32_TOO_LARGE),
    }
}

impl<S: System> App for Setup<S> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(if MANAGES {
            ids::DISKS_TITLE
        } else {
            ids::SETUP_TITLE
        })
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(860, 640).min(780, 600)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Poll => {
                let page = self.page;
                self.poll();
                if self.page == page {
                    return Task::None;
                }
            }
            Msg::Look => {
                self.look_at_the_language();
                return Task::None;
            }
            Msg::Ask => {
                if !self.busy() {
                    self.ask(Asked::State, Request::State);
                }
                return Task::None;
            }
            Msg::Listen => {
                if !self.busy() {
                    let op = self.network.question();
                    let job = Job::Wifi(op, Zeroizing::default());
                    self.queue.push_back((Asked::Wifi(op), job));
                    self.go_on();
                }
                return Task::None;
            }
            Msg::Near(at) => {
                if self.network.chosen != Some(at) {
                    self.fields.clear(Field::Wifi);
                }
                self.network.chosen = Some(at);
                self.typed = self.network.needs_password().then_some(Field::Wifi);
            }
            Msg::Join => self.join(),
            Msg::Program(which) => {
                self.programs ^= which;
                return Task::None;
            }
            Msg::Updates => {
                self.updates = !self.updates;
                return Task::None;
            }
            Msg::Next => self.next(),
            Msg::Back => {
                self.trouble = None;
                if let Some(page) = self.beside(false) {
                    self.go(page);
                }
            }
            Msg::Again => {
                // Everything is looked at anew: the disk is not as it was.
                self.forget();
                self.look_again();
            }
            Msg::Restart => {
                if !self.restarts {
                    self.restarts = true;
                    self.trouble = None;
                    self.ask(Asked::Restart, Request::Restart);
                }
            }
            Msg::Language(language) => {
                let request = logs::Request::Language(language);
                self.queue
                    .push_back((Asked::Setting, Job::Setting(request)));
                self.go_on();
            }
            Msg::Keymap(keymap) => {
                let request = logs::Request::Keymap(keymap);
                self.queue
                    .push_back((Asked::Setting, Job::Setting(request)));
                self.go_on();
            }
            Msg::City(row) => {
                self.city = Some(row);
                self.use_city();
                return Task::None;
            }
            Msg::Disk(at) => {
                if at != self.disk {
                    self.choose_disk(at);
                }
                return Task::None;
            }
            Msg::Way(way) => {
                if self.closed(way).is_none() && self.way != Some(way) {
                    self.way = Some(way);
                    self.begin_way();
                }
            }
            Msg::Share => {
                self.share = !self.share;
                self.place_toren();
            }
            Msg::Item(at) => {
                if at != self.item {
                    self.act = None;
                    self.trouble = None;
                    self.typed = None;
                }
                self.item = at;
                return Task::None;
            }
            Msg::Act(act) => self.begin_act(act),
            Msg::Format(format) => {
                self.suggest_size(format);
                self.format = format;
                self.trouble = None;
            }
            Msg::Apply => self.apply(),
            Msg::Cancel => {
                self.act = None;
                self.typed = None;
                self.trouble = None;
            }
            Msg::NotNow => self.ask(Asked::State, Request::Cancel),
            Msg::Delete => {
                if let (Some(item), Some(plan)) = (self.chosen_item(), &mut self.plan) {
                    let done = plan.delete(item.area);
                    self.after_change(done);
                }
            }
            Msg::Empty => {
                if let Some(plan) = &mut self.plan {
                    let done = plan.empty();
                    self.after_change(done);
                }
            }
            Msg::Repair => {
                if let Some(plan) = &mut self.plan {
                    let done = plan.repair();
                    self.after_change(done);
                }
            }
            Msg::UndoAll => {
                if let Some(plan) = &mut self.plan {
                    plan.undo_all();
                }
                self.after_change(Ok(()));
            }
            Msg::Encrypted(encrypted) => {
                self.encrypted = encrypted;
                self.typed = encrypted.then_some(Field::Password);
            }
            Msg::Suggest => self.suggests = !self.suggests,
            Msg::Weak => self.weak = !self.weak,
            Msg::Card => self.card = !self.card,
            Msg::Field(field) => self.typed = Some(field),
            Msg::Type(letter) => self.type_in(|fields, field| fields.push(field, letter)),
            Msg::Erase => self.type_in(Fields::pop),
            Msg::Enter => self.enter(),
        }
        // So that what is typed comes to the field, also a space and Enter.
        Task::Unfocus
    }

    fn view(&self) -> Element<'_, Msg> {
        self.show()
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let held = |modifier| event.modifiers.contains(modifier);
        match event.key {
            Key::Named(Named::Enter) => Some(Msg::Enter),
            Key::Named(Named::Backspace) => Some(Msg::Erase),
            Key::Named(Named::Escape) if self.act.is_some() => Some(Msg::Cancel),
            _ if held(Modifiers::CONTROL) || held(Modifiers::ALT) => None,
            _ => {
                let text = event.text.filter(|letter| !letter.is_control());
                text.filter(|_| self.typed.is_some()).map(Msg::Type)
            }
        }
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let mut timers = vec![];
        if self.busy() {
            timers.push(every("answer", Duration::from_millis(60), Msg::Poll));
        }
        match self.page {
            Page::Place => {
                timers.push(every("language", Duration::from_millis(250), Msg::Look));
            }
            Page::Network => {
                timers.push(every("network", Duration::from_millis(500), Msg::Listen));
            }
            Page::Works => timers.push(every("state", Duration::from_millis(400), Msg::Ask)),
            _ => {}
        }
        timers
    }
}

/// Whether to ask about the network card.
pub fn asks_about_card(computer: &Computer) -> bool {
    computer.card != Card::Shielded
}
