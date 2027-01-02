// SPDX-License-Identifier: MIT OR Apache-2.0
//! The list of apps, the search in it, and what the package service is asked to do.

use crate::trouble::explain;
use crate::{exit, ids, page, picture};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::app::{
    Align, App, Element, Header, Image, Key, KeyEvent, Length, Modifiers, MsgId, Named, Role,
    SCROLL_BAR, Task, Text, TextSize, Timer, WindowSpec, button, canvas, column, every, label,
    list, row,
};
use toren_gui_proto::installed::{FIREFOX, PROTON, WINE};
use toren_gui_proto::library::{Request, State, Work};
use toren_shelf::{About, apps, at, find};

/// How often the service is asked how far it is. Only while it does something.
const POLL: Duration = Duration::from_millis(500);
/// While the service does nothing. It begins by itself with what was chosen when Toren was installed.
const POLL_IDLE: Duration = Duration::from_secs(3);
/// The names of the list of apps, for the focus. It has the other one when it shows something else: a new list begins at its
/// top.
const LISTS: [&str; 2] = ["list", "other-list"];
/// The name of the list with what is said about one app.
const PAGE: &str = "page";
/// Flathub's terms, for the user to read. The site chooses the language.
const TERMS: &str = "flathub.org/terms-and-conditions";
/// More than any name has.
const TYPED_LETTERS: usize = 40;
const ROW_HEIGHT: u32 = 46;
/// How many pictures are kept to be drawn again. More than are seen at once.
const PICTURES: usize = 128;

/// The words that Flathub sorts apps by, and what they are called here. Most apps have several.
const CATEGORIES: [(&[&str], MsgId); 10] = [
    (&["Game"], ids::GAMES),
    (&["Office"], ids::OFFICE),
    (&["Graphics"], ids::GRAPHICS),
    (&["AudioVideo", "Audio", "Video"], ids::SOUND_AND_VIDEO),
    (&["Network"], ids::INTERNET),
    (&["Education"], ids::EDUCATION),
    (&["Science"], ids::SCIENCE),
    (&["Development"], ids::DEVELOPMENT),
    (&["Utility"], ids::UTILITIES),
    (&["System", "Settings"], ids::SYSTEM),
];

/// What the service said about itself last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub shelf: u32,
    pub installed: u32,
    pub icons: u32,
    pub work: Work,
    pub trouble: u32,
    pub done: u64,
    pub of: u64,
    pub gives_way: bool,
    pub id: String,
}

impl From<State<'_>> for Now {
    fn from(state: State<'_>) -> Self {
        Now {
            shelf: state.shelf,
            installed: state.installed,
            icons: state.icons,
            work: state.work,
            trouble: state.trouble,
            done: state.done,
            of: state.of,
            gives_way: state.gives_way,
            id: state.id.into(),
        }
    }
}

/// What the window needs from the system.
pub trait System {
    /// `None` if the service does not answer.
    fn now(&mut self) -> Option<Now>;
    /// The answer to `Request::Shelf` or `Request::Installed`.
    fn text(&mut self, request: Request<'_>) -> Option<String>;
    /// Takes the pictures that the service has now. `false` if there are none to be had.
    fn take_icons(&mut self) -> bool;
    /// An app's picture among them, a PNG file.
    fn icon(&self, id: &str) -> Option<Vec<u8>>;
    /// Whether the service does it.
    fn order(&mut self, request: Request<'_>) -> bool;
    /// The user's, as a tag.
    fn language(&self) -> &'static str;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Confirmed = 0,
    NotConfirmed = 1,
    Installed = 2,
}

/// An app, by its place in one of the two texts.
#[derive(Clone, Copy)]
struct Found {
    place: usize,
    /// In the list of apps. Else it is installed, and the list does not have it.
    is_listed: bool,
}

/// What the user last asked for from here.
#[derive(Clone)]
enum Ordered {
    /// To install or remove the app.
    App(String),
    Update(String),
    UpdateAll,
}

pub struct Library<S> {
    system: S,
    /// `None` until the service has answered, and when it does not.
    now: Option<Now>,
    is_asked: bool,
    /// The apps there are, and those that are installed (`toren_shelf`).
    shelf: String,
    installed: String,
    /// All of them, by name.
    all: Vec<Found>,
    /// Those that fit what is typed and the category, for each tab.
    found: [Vec<Found>; 3],
    tab: Tab,
    category: usize,
    typed: String,
    selected: Option<usize>,
    /// Which of [`LISTS`] is shown.
    is_other_list: bool,
    /// The id of the app whose page is shown.
    page: Option<String>,
    /// Until the user goes on.
    ordered: Option<Ordered>,
    /// Those that were drawn lately. `None`: there is none, or it is damaged.
    pictures: RefCell<BTreeMap<String, Option<Image>>>,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Start,
    Poll,
    Look,
    Show(Tab),
    /// 0 is all.
    Category(usize),
    Type(char),
    Erase,
    Select(usize),
    Open(usize),
    OpenProton,
    Back,
    Install,
    UpdateAll,
    Remove,
    Stop,
}

impl<S: System> Library<S> {
    pub fn new(system: S) -> Self {
        Self {
            system,
            now: None,
            is_asked: false,
            shelf: String::new(),
            installed: String::new(),
            all: Vec::new(),
            found: [const { Vec::new() }; 3],
            tab: Tab::Confirmed,
            category: 0,
            typed: String::new(),
            selected: None,
            is_other_list: false,
            page: None,
            ordered: None,
            pictures: RefCell::default(),
        }
    }

    fn work(&self) -> Work {
        self.now.as_ref().map_or(Work::Nothing, |now| now.work)
    }

    /// Whether the service would do something now. It leaves the pictures for that.
    fn is_free(&self) -> bool {
        self.now.is_some() && matches!(self.work(), Work::Nothing | Work::FetchesIcons)
    }

    /// Whether it would install or remove an app now. What was chosen when Toren was installed waits for that.
    fn can_change(&self) -> bool {
        self.is_free() || self.now.as_ref().is_some_and(|now| now.gives_way)
    }

    /// An app's picture, or its first letter.
    fn picture<'a>(&self, id: &str, name: &str, size: u32) -> Element<'a, Msg> {
        let mut pictures = self.pictures.borrow_mut();
        if pictures.len() >= PICTURES && !pictures.contains_key(id) {
            pictures.clear();
        }
        let image = pictures
            .entry(id.into())
            .or_insert_with(|| picture::decode(&self.system.icon(id)?));
        picture::draw(image.as_ref(), name).length(Length::Fixed(size))
    }

    /// Asks the service how it is, and for the texts that are new.
    fn poll(&mut self) {
        let old = self.now.take().unwrap_or_default();
        self.now = self.system.now();
        let Some(now) = self.now.as_mut() else {
            return;
        };
        if now.icons != old.icons {
            if self.system.take_icons() {
                self.pictures.borrow_mut().clear();
            } else {
                now.icons = old.icons;
            }
        }
        let mut is_new = false;
        for (then, number, request, text) in [
            (old.shelf, &mut now.shelf, Request::Shelf, &mut self.shelf),
            (
                old.installed,
                &mut now.installed,
                Request::Installed,
                &mut self.installed,
            ),
        ] {
            if *number != then {
                match self.system.text(request) {
                    Some(new) => (*text, is_new) = (new, true),
                    // Asked for again the next time.
                    None => *number = then,
                }
            }
        }
        if is_new {
            self.sort();
            self.refresh();
        }
    }

    fn order(&mut self, request: Request<'_>) {
        self.system.order(request);
        self.poll();
    }

    /// Has the service look for apps that are new, in the list from the server too if that is old or `now`.
    fn look(&mut self, now: bool) {
        let language = self.system.language();
        self.order(Request::Look { now, language });
    }

    fn sort(&mut self) {
        let language = self.system.language();
        let listed = apps(&self.shelf).filter_map(|app| Some((app, true, app.place(&self.shelf)?)));
        let others = apps(&self.installed)
            .filter(|app| self.listed(app.id).is_none())
            .filter_map(|app| Some((app, false, app.place(&self.installed)?)));
        let mut all: Vec<_> = listed
            .chain(others)
            .map(|(app, is_listed, place)| {
                let name = app.name(language).map(str::to_lowercase);
                // Those without a name come last.
                let order = (name.is_none(), name.unwrap_or_else(|| app.id.into()));
                (order, Found { place, is_listed })
            })
            .collect();
        all.sort_by(|(a, _), (b, _)| a.cmp(b));
        self.all = all.into_iter().map(|(_, found)| found).collect();
    }

    /// Finds what fits the typed words and the category, and shows it from the top.
    fn search(&mut self) {
        self.find();
        self.show_from_top();
    }

    /// The same when there is something new about the apps: the user stays where they were.
    fn refresh(&mut self) {
        let selected = self.selected.and_then(|at| self.id_of(at));
        self.find();
        let mut shown = 0..self.shown().len();
        let is_it = |at: &usize| selected.is_some() && self.id_of(*at) == selected;
        self.selected = shown
            .find(is_it)
            .or((!self.shown().is_empty()).then_some(0));
    }

    fn show_from_top(&mut self) {
        self.selected = (!self.shown().is_empty()).then_some(0);
        self.is_other_list = !self.is_other_list;
    }

    /// The app in this row.
    fn id_of(&self, row: usize) -> Option<String> {
        let app = self.about(*self.shown().get(row)?)?;
        Some(app.id.into())
    }

    fn list_name(&self) -> &'static str {
        LISTS[usize::from(self.is_other_list)]
    }

    fn find(&mut self) {
        let words = match self.category.checked_sub(1) {
            Some(one) => CATEGORIES.get(one).map_or(&[][..], |(words, _)| words),
            None => &[],
        };
        let fits = |app: &About<'_>| {
            words.is_empty() || app.categories().any(|category| words.contains(&category))
        };
        let apps = self.all.iter().filter_map(|found| self.about(*found));
        let apps = find(apps.filter(fits), &self.typed, self.system.language());
        let mut found = [const { Vec::new() }; 3];
        for app in apps {
            // An app is in one of the texts, and the addresses in the other do not fit.
            let listed = app
                .place(&self.shelf)
                .filter(|p| at(&self.shelf, *p) == Some(app));
            let one = match listed {
                Some(place) => Some(Found {
                    place,
                    is_listed: true,
                }),
                None => app.place(&self.installed).map(|place| Found {
                    place,
                    is_listed: false,
                }),
            };
            let Some(one) = one else { continue };
            if self.installed(app.id).is_some() || self.waits(app.id).is_some() {
                found[Tab::Installed as usize].push(one);
            }
            if one.is_listed {
                let tab = match app.is_verified() {
                    true => Tab::Confirmed,
                    false => Tab::NotConfirmed,
                };
                found[tab as usize].push(one);
            }
        }
        self.found = found;
    }

    fn shown(&self) -> &[Found] {
        &self.found[self.tab as usize]
    }

    fn about(&self, found: Found) -> Option<About<'_>> {
        let text = match found.is_listed {
            true => &self.shelf,
            false => &self.installed,
        };
        at(text, found.place)
    }

    fn listed(&self, id: &str) -> Option<About<'_>> {
        apps(&self.shelf).find(|app| app.id == id)
    }

    /// What is known of the app that is installed.
    fn installed(&self, id: &str) -> Option<About<'_>> {
        apps(&self.installed).find(|app| app.id == id && app.waits().is_none())
    }

    /// Why an app that comes by itself did not do so yet, or 0. `None` if it is no such app.
    fn waits(&self, id: &str) -> Option<u32> {
        apps(&self.installed)
            .find(|app| app.id == id)
            .and_then(|app| app.waits())
    }

    /// The app that the service works with.
    fn is_coming(&self, id: &str) -> bool {
        let is_work = !matches!(
            self.work(),
            Work::Nothing | Work::Looks | Work::FetchesIcons
        );
        is_work && self.now.as_ref().is_some_and(|now| now.id == id)
    }

    fn is_outdated(&self, id: &str) -> bool {
        self.installed(id)
            .is_some_and(|app| app.outdated().is_some())
    }

    /// Whether all that there is to fetch for the app is the user's language.
    fn is_untranslated(&self, id: &str) -> bool {
        self.installed(id)
            .is_some_and(|app| app.lacks_only_language())
    }

    /// How many apps have a newer version, or a translation that is not here.
    fn outdated(&self) -> usize {
        let old = apps(&self.installed).filter(|app| app.outdated().is_some());
        old.count()
    }

    /// What the user calls the app with this id.
    fn name(&self, id: &str) -> String {
        let name = self
            .listed(id)
            .and_then(|app| app.name(self.system.language()));
        name.unwrap_or(plain_name(id)).into()
    }

    /// What the service does, why it failed, or what is there now, for the line at the bottom.
    fn status(&self) -> Element<'_, Msg> {
        let mb = |bytes: u64| i64::try_from(bytes.div_ceil(1_000_000)).unwrap_or(i64::MAX);
        let app = |id| {
            let now = self.now.as_ref();
            // What the user asked for is done, and the service has done something else since.
            let about = match &self.ordered {
                Some(Ordered::App(id) | Ordered::Update(id))
                    if matches!(self.work(), Work::Nothing | Work::FetchesIcons) =>
                {
                    Some(id)
                }
                _ => now.map(|now| &now.id),
            };
            let name = about.map_or(String::new(), |id| self.name(id));
            let text = Text::id(id).with("app", name);
            match now {
                Some(now) => text.with("done", mb(now.done)).with("of", mb(now.of)),
                None => text,
            }
        };
        let mut can_stop = !matches!(self.work(), Work::Nothing | Work::Removes | Work::CleansUp);
        let (text, role) = match &self.now {
            None if self.is_asked => (Text::id(ids::NO_SERVICE), Role::Warning),
            None => (Text::data(""), Role::Text), // i18n: data (not asked yet)
            Some(now) => match now.work {
                Work::Looks => (Text::id(ids::FETCHING_LIST), Role::Text),
                Work::FetchesRuntime => (app(ids::FETCHING_RUNTIME), Role::Text),
                Work::FetchesApp => (app(ids::FETCHING_APP), Role::Text),
                Work::Installs => (app(ids::INSTALLING), Role::Text),
                Work::Removes => (app(ids::REMOVING), Role::Text),
                Work::CleansUp => (app(ids::CLEANING_UP), Role::Text),
                Work::FetchesIcons if now.trouble == 0 && self.ordered.is_none() => match now.of {
                    0 => (Text::id(ids::FETCHING_NEW_ICONS), Role::TextDim),
                    _ => (app(ids::FETCHING_ICONS), Role::TextDim),
                },
                Work::Nothing | Work::FetchesIcons => {
                    // What happened to the app is more to the user than the pictures.
                    can_stop = false;
                    match &self.ordered {
                        _ if now.trouble != 0 => (explain(now.trouble), Role::Warning),
                        Some(Ordered::App(id)) if self.installed(id).is_some() => {
                            // The menu does not have these two, since they start nothing by themselves.
                            let done = match id.as_str() {
                                PROTON => ids::DONE_PROTON,
                                WINE => ids::DONE_WINE,
                                _ => ids::DONE,
                            };
                            (app(done), Role::Ok)
                        }
                        Some(Ordered::App(_)) => (app(ids::GONE), Role::Text),
                        Some(Ordered::Update(id)) if !self.is_outdated(id) => {
                            (app(ids::UPDATED), Role::Ok)
                        }
                        Some(Ordered::UpdateAll) if self.outdated() == 0 => {
                            (Text::id(ids::ALL_UPDATED), Role::Ok)
                        }
                        // The user stopped it.
                        Some(_) => (Text::data(""), Role::Text), // i18n: data (nothing to say)
                        None => (Text::data(""), Role::Text),    // i18n: data (nothing to say)
                    }
                }
            },
        };
        let text = label(text).align(Align::Start).color(role).status().fill();
        let mut items = vec![text];
        if can_stop {
            items.push(
                button(Text::id(ids::STOP))
                    .on_press(Msg::Stop)
                    .length(Length::Fixed(130)),
            );
        }
        row(items).spacing(8).length(Length::Fixed(44))
    }

    /// The title bar over all apps: what is searched for is in the place of the title.
    fn tools(&self) -> Header<'_, Msg> {
        let typed = Text::id(ids::SEARCH).with("text", self.typed.clone());
        let glass = canvas(24.0, 24.0)
            .stroke_circle(10.5, 10.5, 6.0, 1.8, Role::Accent)
            .line(15.0, 15.0, 20.0, 20.0, 1.8, Role::Accent);
        let search = row(vec![
            Element::from(glass).padding(9).length(Length::Fixed(34)),
            label(typed).align(Align::Start).truncate().fill(),
        ]);
        let mut look = button(Text::id(ids::REFRESH));
        if self.is_free() {
            look = look.on_press(Msg::Look);
        }
        let mut show = button(Text::id(ids::SHOW));
        if let Some(at) = self.selected {
            show = show.on_press(Msg::Open(at));
        }
        Header::new()
            .start(vec![search.panel().fill()])
            .end(vec![
                look.length(Length::Fixed(170)),
                show.length(Length::Fixed(100)),
            ])
            .without_title()
    }

    fn all_apps(&self) -> Element<'_, Msg> {
        let tab = |tab: Tab, id| {
            let count = i64::try_from(self.found[tab as usize].len()).unwrap_or(i64::MAX);
            button(Text::id(id).with("n", count))
                .selected(self.tab == tab)
                .on_press(Msg::Show(tab))
                .fill()
        };
        let categories = list(CATEGORIES.len().saturating_add(1), |at| {
            let one = at.checked_sub(1).and_then(|at| CATEGORIES.get(at));
            let name = one.map_or(ids::ALL_APPS, |(_, name)| *name);
            row(vec![
                room(2),
                label(Text::id(name)).align(Align::Start).truncate().fill(),
            ])
            .spacing(8)
        });
        let categories = categories
            .name(Text::id(ids::CATEGORIES))
            .selected(Some(self.category))
            .on_select(Msg::Category);
        let mut right = Vec::new();
        if self.tab == Tab::NotConfirmed {
            right.push(hint(Text::id(ids::NOT_CONFIRMED_WARNING), Role::Warning));
        }
        let outdated = self.outdated();
        if self.tab == Tab::Installed && outdated > 0 {
            let count = i64::try_from(outdated).unwrap_or(i64::MAX);
            let mut update = button(Text::id(ids::UPDATE_ALL));
            if self.can_change() {
                update = update.on_press(Msg::UpdateAll);
            }
            let mut old = apps(&self.installed).filter(|app| app.outdated().is_some());
            let what = match old.all(|app| app.lacks_only_language()) {
                true => ids::UNTRANSLATED,
                false => ids::OUTDATED,
            };
            let text = label(Text::id(what).with("n", count)).align(Align::Start);
            right.push(
                row(vec![text.fill(), update.length(Length::Fixed(160))])
                    .spacing(8)
                    .length(Length::Fixed(36)),
            );
        }
        right.push(if self.shown().is_empty() {
            // Wine comes with Toren, so what is installed says nothing about the list.
            let has_list =
                !self.shelf.is_empty() || self.tab == Tab::Installed && !self.all.is_empty();
            let id = match self.tab {
                _ if !has_list && self.work() == Work::Looks => ids::FIRST_TIME,
                _ if !has_list => ids::NO_LIST,
                Tab::Installed if self.typed.is_empty() && self.category == 0 => {
                    ids::NONE_INSTALLED
                }
                _ => ids::NOTHING_FOUND,
            };
            // That nothing is installed is not said before it is known. Why it is not known is at the bottom.
            let is_known = self.now.as_ref().is_some_and(|now| now.installed != 0);
            label(match id {
                ids::NONE_INSTALLED if !is_known => Text::data(""), // i18n: data (not known yet)
                id => Text::id(id),
            })
            .color(Role::TextDim)
            .fill()
        } else {
            let rows = list(self.shown().len(), |at| self.line(at))
                .row_height(ROW_HEIGHT)
                .name(Text::id(ids::APPS))
                .selected(self.selected)
                .on_select(Msg::Select)
                .on_activate(Msg::Open);
            Element::from(rows).id(self.list_name())
        });
        column(vec![
            row(vec![
                tab(Tab::Confirmed, ids::CONFIRMED),
                tab(Tab::NotConfirmed, ids::NOT_CONFIRMED),
                tab(Tab::Installed, ids::INSTALLED),
            ])
            .spacing(8),
            row(vec![
                Element::from(categories).length(Length::Fixed(180)),
                column(right).spacing(6).fill(),
            ])
            .spacing(12)
            .fill(),
            self.status(),
            hint(
                Text::id(ids::SOURCE).with("address", String::from(TERMS)),
                Role::TextDim,
            ),
            hint(Text::id(ids::PRIVACY), Role::TextDim),
        ])
    }

    /// One app in the list: its name, what it is, and what sets it apart.
    fn line(&self, at: usize) -> Element<'_, Msg> {
        let app = self.shown().get(at).and_then(|found| self.about(*found));
        let Some(app) = app else {
            return label(Text::data("")); // i18n: data (cannot happen)
        };
        let language = self.system.language();
        let mark = if self.is_untranslated(app.id) {
            Some((ids::IS_UNTRANSLATED, Role::Accent))
        } else if self.is_outdated(app.id) {
            Some((ids::IS_OUTDATED, Role::Accent))
        } else if self.installed(app.id).is_some() {
            Some((ids::IS_INSTALLED, Role::Ok))
        } else if self.is_coming(app.id) {
            Some((ids::IS_COMING, Role::Accent))
        } else if let Some(why) = self.waits(app.id) {
            match why {
                0 => Some((ids::IS_WAITING, Role::TextDim)),
                exit::UNKNOWN | exit::INCOMPLETE => Some((ids::NOT_POSSIBLE, Role::Warning)),
                _ => Some((ids::IS_TRIED_AGAIN, Role::Warning)),
            }
        } else if app.is_incomplete() {
            Some((ids::NOT_POSSIBLE, Role::TextDim))
        } else {
            app.over().map(|_| (ids::IS_OVER, Role::TextDim))
        };
        let name = app.name(language).unwrap_or(plain_name(app.id));
        let picture = self.picture(app.id, name, 32);
        let name = label(Text::data(name)); // i18n: data (the app's own words)
        let about = label(match self.waits(app.id) {
            Some(why) if why != 0 && !self.is_coming(app.id) => explain(why),
            _ => Text::data(app.summary(language).unwrap_or("")), // i18n: data (the app's own words)
        });
        let texts = column(vec![
            name.align(Align::Start)
                .truncate()
                .length(Length::Fixed(22)),
            about
                .align(Align::Start)
                .size(TextSize::Small)
                .color(Role::TextDim)
                .truncate()
                .length(Length::Fixed(16)),
        ]);
        let mut cells = vec![room(2), picture, texts.fill()];
        if let Some((id, role)) = mark {
            let mark = label(Text::id(id)).size(TextSize::Small).color(role);
            cells.push(mark.align(Align::End).truncate().length(Length::Fixed(150)));
        }
        cells.push(room(SCROLL_BAR));
        row(cells).spacing(8)
    }

    fn one_app(&self, id: &str) -> Element<'_, Msg> {
        let language = self.system.language();
        let installed = self.installed(id);
        let listed = self.listed(id);
        let id: &str = self.page.as_deref().unwrap_or_default();
        let is_known = listed.is_some() || installed.is_some();
        let app = listed.or(installed).unwrap_or(About::nothing(id));
        let name = app.name(language).unwrap_or(plain_name(app.id));
        let picture = self.picture(app.id, name, 40);
        let name = label(Text::data(name)); // i18n: data (the app's own words)
        let can_change = self.can_change();
        let act = if installed.is_some() {
            let remove = button(Text::id(ids::REMOVE));
            if can_change {
                remove.on_press(Msg::Remove)
            } else {
                remove
            }
        } else {
            let install = button(Text::id(ids::INSTALL));
            let can = can_change && listed.is_some_and(|app| !app.is_incomplete());
            if can {
                install.on_press(Msg::Install)
            } else {
                install
            }
        };
        let is_there = app.runtime().is_some_and(|(runtime, ..)| {
            let mut others = apps(&self.installed).filter_map(|app| app.runtime());
            others.any(|(other, ..)| other == runtime)
        });
        let mut lines = page::lines(&app, installed.as_ref(), is_there, language);
        if !is_known {
            // The desktop opened the page, and the shelf is not there yet.
            lines.clear();
        }
        let rows = list(lines.len(), move |at| match lines.get(at) {
            Some(line) => line.element(),
            None => label(Text::data("")), // i18n: data (cannot happen)
        });
        let rows = rows.row_height(24).name(Text::id(ids::ABOUT));
        let name = name.size(TextSize::Title).align(Align::Start).truncate();
        let mut top = vec![picture, name.fill()];
        if self.is_outdated(id) {
            let mut update = button(Text::id(ids::UPDATE));
            if can_change {
                update = update.on_press(Msg::Install);
            }
            top.push(update.length(Length::Fixed(130)));
        }
        top.push(act.length(Length::Fixed(130)));
        let mut items = vec![row(top).spacing(8).length(Length::Fixed(40))];
        if listed.is_some() {
            let (text, role) = page::publisher(&app);
            items.push(hint(text, role));
        }
        match self.waits(app.id) {
            _ if self.is_coming(app.id) => {}
            Some(0) => items.push(hint(Text::id(ids::IS_WAITING), Role::TextDim)),
            Some(why) => items.push(hint(explain(why), Role::Warning)),
            None => {}
        }
        items.push(Element::from(rows).id(PAGE));
        items.push(self.status());
        column(items)
    }
}

/// Room without anything in it.
pub fn room<'a>(width: u32) -> Element<'a, Msg> {
    label(Text::data("")).length(Length::Fixed(width)) // i18n: data (empty)
}

/// The page of the desktop's that asks for [`PROTON`].
const PROTON_PAGE: &str = "proton";

/// What an app is called when nothing is known about it.
fn plain_name(id: &str) -> &str {
    match id {
        PROTON => "Proton",
        FIREFOX => "Firefox",
        WINE => "Wine",
        id => id,
    }
}

/// Small text of up to two lines.
fn hint<'a>(text: Text, role: Role) -> Element<'a, Msg> {
    label(text)
        .size(TextSize::Small)
        .color(role)
        .align(Align::Start)
        .length(Length::Fixed(32))
}

impl<S: System> App for Library<S> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::LIBRARY_TITLE)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(880, 660).min(780, 520).uses_escape()
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Start => {
                self.is_asked = true;
                self.look(false);
            }
            Msg::Poll => {
                let (was_free, had_apps) = (self.is_free(), !self.shown().is_empty());
                let was = self.work();
                self.poll();
                // It went on with an app since the window was last open, and can look now.
                let is_free = !was_free && self.is_free();
                if is_free && self.shelf.is_empty() && was != Work::Looks {
                    self.look(false);
                }
                // Else the focus stays where it is.
                if had_apps || self.page.is_some() {
                    return Task::None;
                }
            }
            Msg::Look => {
                self.ordered = None;
                self.look(true);
            }
            Msg::Show(tab) => {
                self.tab = tab;
                self.show_from_top();
            }
            Msg::Category(category) => {
                self.category = category;
                self.search();
                return Task::None;
            }
            Msg::Type(letter) => {
                if self.typed.chars().count() < TYPED_LETTERS {
                    self.typed.push(letter);
                    self.search();
                }
            }
            Msg::Erase => {
                if self.typed.pop().is_some() {
                    self.search();
                }
            }
            Msg::Select(at) => {
                self.selected = Some(at);
                return Task::None;
            }
            Msg::Open(row) => {
                if let Some(id) = self.id_of(row) {
                    self.selected = Some(row);
                    self.page = Some(id);
                    self.ordered = None;
                }
            }
            Msg::OpenProton => {
                self.page = Some(PROTON.into());
                self.ordered = None;
            }
            Msg::Back => {
                self.ordered = None;
                if self.page.take().is_none() && !self.typed.is_empty() {
                    self.typed.clear();
                    self.search();
                }
            }
            Msg::Install => {
                if let Some(id) = self.page.clone() {
                    let is_update = self.installed(&id).is_some();
                    self.order(Request::Install(&id));
                    self.ordered = Some(match is_update {
                        true => Ordered::Update(id),
                        false => Ordered::App(id),
                    });
                }
            }
            Msg::UpdateAll => {
                self.order(Request::Update);
                self.ordered = Some(Ordered::UpdateAll);
            }
            Msg::Remove => {
                if let Some(id) = self.page.clone() {
                    self.order(Request::Remove(&id));
                    self.ordered = Some(Ordered::App(id));
                }
            }
            Msg::Stop => self.order(Request::Stop),
        }
        // So that the arrows and Enter work in the list.
        Task::Focus(match self.page {
            Some(_) => PAGE,
            None => self.list_name(),
        })
    }

    fn header(&self) -> Option<Header<'_, Msg>> {
        if self.page.is_none() {
            return Some(self.tools());
        }
        let back = button(Text::id(ids::BACK)).on_press(Msg::Back);
        Some(Header::new().start(vec![back.length(Length::Fixed(100))]))
    }

    fn view(&self) -> Element<'_, Msg> {
        let shown = match &self.page {
            Some(id) => self.one_app(id),
            None => self.all_apps(),
        };
        shown.padding(12).spacing(8)
    }

    fn timers(&self) -> Vec<Timer<Msg>> {
        let period = match self.work() {
            Work::Nothing => POLL_IDLE,
            _ => POLL,
        };
        vec![every("service", period, Msg::Poll)]
    }

    /// Typing searches, whatever has the focus.
    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        let held = |modifier| event.modifiers.contains(modifier);
        match event.key {
            Key::Named(Named::Escape) => Some(Msg::Back),
            _ if self.page.is_some() => None,
            Key::Named(Named::Backspace) => Some(Msg::Erase),
            _ if held(Modifiers::CONTROL) || held(Modifiers::ALT) => None,
            _ => event.text.filter(|ch| !ch.is_control()).map(Msg::Type),
        }
    }

    /// The desktop has a program that needs it.
    fn page_opened(&self, page: &str) -> Option<Msg> {
        (page == PROTON_PAGE).then_some(Msg::OpenProton)
    }

    fn data_ready(&self, _: bool) -> Option<Msg> {
        Some(Msg::Start)
    }
}
