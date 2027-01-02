// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with a package service of the test's own.

use crate::exit;
use crate::library::{Library, Now, System};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_gui_proto::library::{Request, Work};
use toren_shelf::icons::{self, FRONT};

const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];
const ENTER: u16 = 0x1c;
const ESCAPE: u16 = 0x01;
const DOWN: u16 = 0x150;

const SHELF: &str = "\
app org.example.Mailer
verified
size 9000000
download 2500000
runtime org.example.Platform/x86_64/1
runtime-size 900000000
runtime-download 300000000
asks network
asks files
name Mailer
name.sv Brevbäraren
summary Read and write letters
summary.sv Läs och skriv brev
developer The Mailer People
licence GPL-3.0-or-later
site example.org
category Office
category Network
keyword email
paragraph Mailer is for letters.
item Letters
item Postcards
app org.example.Abacus
verified
size 1
download 1
name Abacus
summary Counts
login somebody
provider gitlab
category Education
app com.example.Chess
size 1000001
download 1
asks x11
name Chess
summary Plays chess
category Game
app com.example.Gone
over The maker has left.
name Gone
category Game
app com.example.Installer
incomplete
name Zinstaller
app com.example.nameless
";
/// A red PNG of 64 x 64 points.
const ICON: &[u8] = include_bytes!("../tests/icon.png");
const MAILER: &str = "\
app org.example.Mailer
version 0123456789abcdef
runtime org.example.Platform/x86_64/1
";

#[derive(Default)]
struct Inside {
    language: &'static str,
    now: Option<Now>,
    shelf: &'static str,
    installed: String,
    orders: Vec<String>,
    /// The ids of the apps whose pictures were read.
    read: RefCell<Vec<String>>,
}

#[derive(Clone, Default)]
struct World(Rc<RefCell<Inside>>);

impl System for World {
    fn now(&mut self) -> Option<Now> {
        self.0.borrow().now.clone()
    }
    fn text(&mut self, request: Request<'_>) -> Option<String> {
        let inside = self.0.borrow();
        Some(match request {
            Request::Shelf => inside.shelf.into(),
            _ => inside.installed.clone(),
        })
    }
    fn take_icons(&mut self) -> bool {
        true
    }
    fn icon(&self, id: &str) -> Option<Vec<u8>> {
        let inside = self.0.borrow();
        inside.read.borrow_mut().push(id.into());
        if let Ok(all) = std::env::var("ICONS_FILE") {
            let all = std::fs::read(all).unwrap();
            let end = FRONT + icons::head(&all)?;
            let icons = icons::icons(&all[FRONT..end], all.len())?;
            return Some(all[icons::icon(&icons, id)?.place.clone()].into());
        }
        (inside.now.as_ref()?.icons > 0).then(|| ICON.into())
    }
    fn order(&mut self, request: Request<'_>) -> bool {
        self.0.borrow_mut().orders.push(format!("{request:?}"));
        true
    }
    fn language(&self) -> &'static str {
        self.0.borrow().language
    }
}

struct Test {
    ui: Ui<Library<World>>,
    world: World,
    time: Duration,
}

impl Test {
    /// The window as it opens, with this state of the service.
    fn new(language: &'static str, shelf: &'static str, now: Option<Now>) -> Self {
        let world = World::default();
        {
            let mut inside = world.0.borrow_mut();
            (inside.language, inside.shelf, inside.now) = (language, shelf, now);
        }
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let size = Size {
            width: 880,
            height: 660,
        };
        let mut ui = Ui::new(Library::new(world.clone()), environment, size).unwrap();
        ui.tick(Duration::ZERO);
        ui.set_data_ready(true);
        let time = Duration::ZERO;
        Self { ui, world, time }
    }

    fn with_list(language: &'static str) -> Self {
        let test = Self::new(language, SHELF, Some(ready()));
        assert_eq!(
            test.orders(),
            [format!("Look {{ now: false, language: {language:?} }}")]
        );
        test
    }

    /// The service comes this far, and the window asks.
    fn goes_on(&mut self, now: Now) {
        self.world.0.borrow_mut().now = Some(now);
        self.time += Duration::from_millis(600);
        self.ui.tick(self.time);
    }

    fn orders(&self) -> Vec<String> {
        core::mem::take(&mut self.world.0.borrow_mut().orders)
    }

    fn click(&mut self, name: &str) {
        let nodes = self.ui.semantics();
        let node = nodes.iter().find(|n| n.name.starts_with(name));
        let bounds = node.unwrap_or_else(|| panic!("no {name:?}")).bounds;
        let (x, y) = bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn press(&mut self, key: u16) {
        self.ui.key(key, true);
        self.ui.key(key, false);
    }

    fn write(&mut self, text: &str) {
        const ROWS: [(&str, u16); 3] =
            [("qwertyuiop", 0x10), ("asdfghjkl", 0x1e), ("zxcvbnm", 0x2c)];
        for letter in text.chars() {
            let mut rows = ROWS.iter();
            let key = rows.find_map(|(row, first)| Some(first + row.find(letter)? as u16));
            self.press(key.unwrap());
        }
    }

    /// The rows of the list `name`.
    fn rows(&self, name: &str) -> Vec<String> {
        let nodes = self.ui.semantics();
        let list = nodes
            .iter()
            .position(|n| n.role == SemanticRole::List && n.name == name);
        let Some(list) = list else { return Vec::new() };
        let rows = nodes[list + 1..]
            .iter()
            .take_while(|n| n.role == SemanticRole::ListItem);
        rows.map(|n| n.name.clone()).collect()
    }

    fn shows(&self, name: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name == name)
    }

    fn status(&self) -> String {
        let nodes = self.ui.semantics();
        let status = nodes.into_iter().find(|n| n.role == SemanticRole::Status);
        status.expect("a status line").name
    }
}

fn ready() -> Now {
    Now {
        shelf: 1,
        ..Now::default()
    }
}

fn works(work: Work, id: &str) -> Now {
    let (work, id) = (work, id.into());
    Now {
        work,
        id,
        ..ready()
    }
}

#[test]
fn it_says_that_the_apps_come_from_flathub_and_where_the_terms_are() {
    let mut test = Test::with_list("en");
    let source = "The apps come from Flathub. Toren is not a part of Flathub, nor approved by it. \
                  Flathub's terms: flathub.org/terms-and-conditions";
    for tab in [
        "Confirmed publisher (2)",
        "Not confirmed (4)",
        "Installed (0)",
    ] {
        test.click(tab);
        assert!(test.shows(source), "{tab}");
    }
}

#[test]
fn the_apps_are_told_apart_by_whether_the_publisher_is_confirmed_and_none_is_hidden() {
    let mut test = Test::with_list("en");
    assert_eq!(
        test.rows("Apps"),
        ["Abacus, Counts", "Mailer, Read and write letters"]
    );
    let warning =
        "Flathub has not confirmed who publishes these apps. Install those that you trust.";
    assert!(!test.shows(warning));
    test.click("Not confirmed (4)");
    assert!(test.shows(warning));
    let rows = [
        "Chess, Plays chess",
        "Gone, No longer maintained",
        "Zinstaller, Cannot be installed",
        "com.example.nameless",
    ];
    assert_eq!(test.rows("Apps"), rows);
    test.click("Installed (0)");
    // Not before the service has looked.
    assert!(!test.shows("No apps are installed yet."));
    test.time += Duration::from_secs(3);
    test.goes_on(Now {
        installed: 1,
        ..ready()
    });
    assert!(test.shows("No apps are installed yet."));
    assert_eq!(test.orders(), [""; 0]);
}

#[test]
fn a_search_and_a_category_go_through_all_tabs() {
    let mut test = Test::with_list("en");
    test.write("email");
    assert_eq!(test.rows("Apps"), ["Mailer, Read and write letters"]);
    assert!(test.shows("Not confirmed (0)"));
    test.press(ESCAPE);
    assert!(test.shows("Type to search: |") && test.shows("Not confirmed (4)"));
    test.click("Games");
    assert!(test.shows("Confirmed publisher (0)") && test.shows("Not confirmed (2)"));
    test.write("chess");
    test.click("Not confirmed (1)");
    assert_eq!(test.rows("Apps"), ["Chess, Plays chess"]);
    // Nothing of this leaves the window.
    assert_eq!(test.orders(), [""; 0]);
}

#[test]
fn an_app_is_installed_and_removed_from_its_page() {
    let mut test = Test::with_list("en");
    test.press(DOWN);
    test.press(ENTER);
    for text in [
        "Mailer",
        "Flathub has confirmed that example.org publishes this app. That says who made it, not that it is safe.",
        "Read and write letters",
        "Mailer is for letters.",
        "•  Postcards",
        "The internet. It gets that.",
        "Your files. It does not get them, only a folder of its own.",
        "Fetches 3 MB and takes 9 MB on the disk.",
        "Also fetches what it runs on: 300 MB, 900 MB on the disk. Apps share that.",
        "Made by: The Mailer People",
        "Licence: GPL-3.0-or-later",
    ] {
        assert!(test.shows(text), "{text}");
    }
    let mut now = works(Work::Installs, "org.example.Mailer");
    test.world.0.borrow_mut().now = Some(now.clone());
    test.click("Install");
    assert_eq!(test.orders(), ["Install(\"org.example.Mailer\")"]);
    assert_eq!(test.status(), "Mailer: installing…");
    now = Now {
        work: Work::FetchesRuntime,
        done: 40_000_000,
        of: 300_000_000,
        ..now
    };
    test.goes_on(now.clone());
    assert_eq!(
        test.status(),
        "Mailer: fetching and saving what it runs on, 40 of 300 MB"
    );
    // The rest of the window works meanwhile, and says what is going on.
    test.click("Back");
    assert_eq!(
        test.status(),
        "Mailer: fetching and saving what it runs on, 40 of 300 MB"
    );
    test.press(ENTER);
    test.click("Install");
    assert_eq!(test.orders(), [""; 0], "one thing at a time");
    // What was chosen when Toren was installed makes way.
    test.goes_on(Now {
        gives_way: true,
        ..works(Work::FetchesApp, "org.example.Abacus")
    });
    test.click("Install");
    assert_eq!(test.orders(), ["Install(\"org.example.Mailer\")"]);
    test.world.0.borrow_mut().installed = MAILER.into();
    test.goes_on(Now {
        installed: 2,
        ..ready()
    });
    assert!(test.shows("What it runs on is there already."));
    assert!(test.shows("Installed version: 0123456789ab"));
    test.click("Back");
    assert_eq!(
        test.rows("Apps")[1],
        "Mailer, Read and write letters, Installed"
    );
    test.click("Installed (1)");
    test.press(ENTER);
    test.click("Remove");
    assert_eq!(test.orders(), ["Remove(\"org.example.Mailer\")"]);
}

#[test]
fn an_old_app_is_updated_alone_or_with_the_others() {
    let old = format!("{MAILER}outdated 12000000\n");
    let id = || String::from("org.example.Mailer");
    let open = || {
        let mut test = Test::with_list("en");
        test.world.0.borrow_mut().installed = old.clone();
        test.world.0.borrow_mut().now = Some(works(Work::Looks, ""));
        test.click("Update the list");
        test.goes_on(Now {
            installed: 1,
            ..ready()
        });
        test.click("Installed (1)");
        test.orders();
        test
    };
    let new = Now {
        installed: 2,
        id: id(),
        ..ready()
    };

    let mut test = open();
    assert_eq!(
        test.rows("Apps"),
        ["Mailer, Read and write letters, Newer version"]
    );
    assert!(test.shows("Newer versions: 1"));
    test.press(ENTER);
    assert!(test.shows("There is a newer version: 12 MB to fetch. The app keeps its files."));
    test.world.0.borrow_mut().now = Some(works(Work::Installs, &id()));
    test.click("Update");
    assert_eq!(test.orders(), ["Install(\"org.example.Mailer\")"]);
    // Stopped: there is nothing to say.
    test.goes_on(Now {
        id: id(),
        ..ready()
    });
    assert_eq!(test.status(), "");
    test.world.0.borrow_mut().now = Some(works(Work::Installs, &id()));
    test.click("Update");
    test.world.0.borrow_mut().installed = MAILER.into();
    test.goes_on(new.clone());
    assert_eq!(
        test.status(),
        "Mailer is updated. If it is open, start it again."
    );
    assert!(!test.shows("Update"));

    let mut test = open();
    test.world.0.borrow_mut().now = Some(works(Work::Installs, &id()));
    test.click("Update all");
    assert_eq!(test.orders(), ["Update"]);
    test.world.0.borrow_mut().installed = MAILER.into();
    test.goes_on(new);
    assert_eq!(test.status(), "All apps have their newest version.");
    assert!(!test.shows("Update all"));
}

#[test]
fn a_translation_that_is_missing_is_no_newer_version() {
    let mut test = Test::with_list("en");
    let old = format!("{MAILER}outdated 3000000\nonly-language\n");
    test.world.0.borrow_mut().installed = old;
    test.world.0.borrow_mut().now = Some(works(Work::Looks, ""));
    test.click("Update the list");
    test.goes_on(Now {
        installed: 1,
        ..ready()
    });
    test.click("Installed (1)");
    assert_eq!(
        test.rows("Apps"),
        ["Mailer, Read and write letters, Translation to fetch"]
    );
    assert!(test.shows("Translations to fetch: 1"));
    test.press(ENTER);
    assert!(test.shows("The translation to your language is not here yet: 3 MB to fetch."));
    assert!(test.shows("Update"));
}

#[test]
fn what_happened_is_said_until_the_user_goes_on() {
    let mut test = Test::with_list("en");
    test.press(ENTER);
    test.world.0.borrow_mut().now = Some(works(Work::Installs, "org.example.Abacus"));
    test.click("Install");
    let mut failed = works(Work::Nothing, "org.example.Abacus");
    failed.trouble = exit::NO_SPACE | 700;
    test.goes_on(failed);
    assert_eq!(test.status(), "The disk is full: 700 MB are missing.");
    test.world.0.borrow_mut().now = Some(works(Work::FetchesApp, "org.example.Abacus"));
    test.click("Install");
    let mut failed = works(Work::Nothing, "org.example.Abacus");
    failed.trouble = exit::NO_MEMORY;
    test.goes_on(failed);
    let text = "There is not enough memory. Close a few programs and try again.";
    assert_eq!(test.status(), text);
    test.world.0.borrow_mut().now = Some(works(Work::FetchesApp, "org.example.Abacus"));
    test.click("Install");
    test.orders();
    test.click("Stop");
    assert_eq!(test.orders(), ["Stop"]);
    test.goes_on(works(Work::CleansUp, "org.example.Abacus"));
    assert_eq!(test.status(), "Abacus: removing what was fetched…");
    assert!(!test.shows("Stop"));
    test.goes_on(works(Work::Nothing, "org.example.Abacus"));
    assert_eq!(test.status(), "Abacus is not installed.");
    test.world.0.borrow_mut().now = Some(works(Work::Installs, "org.example.Abacus"));
    test.click("Install");
    test.world.0.borrow_mut().installed = "app org.example.Abacus\nversion 1\n".into();
    test.goes_on(Now {
        installed: 1,
        ..works(Work::Nothing, "org.example.Abacus")
    });
    assert_eq!(
        test.status(),
        "Abacus is installed. You find it in the menu, under Installed."
    );
    test.press(ESCAPE);
    assert_eq!(test.status(), "");
}

#[test]
fn what_cannot_be_installed_says_why() {
    let mut test = Test::with_list("en");
    test.click("Not confirmed (4)");
    test.press(DOWN);
    test.press(ENTER);
    assert!(test.shows("Nobody maintains this app any longer:"));
    assert!(test.shows("The maker has left."));
    assert!(
        test.shows("Flathub has not confirmed who publishes this app. Install it if you trust it.")
    );
    test.click("Back");
    test.press(DOWN);
    test.press(ENTER);
    test.click("Install");
    assert_eq!(test.orders(), [""; 0]);
}

#[test]
fn the_first_time_and_a_service_that_does_not_answer() {
    let look = Now {
        work: Work::Looks,
        ..Now::default()
    };
    let mut test = Test::new("en", SHELF, Some(look));
    assert!(test.shows("The list of apps is being fetched for the first time."));
    assert_eq!(test.status(), "Fetching the list of apps…");
    test.goes_on(ready());
    // The keys work in the list as soon as it is there.
    test.press(DOWN);
    test.press(ENTER);
    assert!(test.shows("Mailer is for letters."));

    let look = Now {
        work: Work::Looks,
        ..Now::default()
    };
    let mut test = Test::new("en", SHELF, Some(look));
    test.goes_on(Now {
        trouble: exit::SERVER | 2,
        ..Now::default()
    });
    assert!(test.shows("There is no list of apps yet. Choose Update the list."));
    assert!(test.status().starts_with("This computer has no network."));
    test.orders();
    test.world.0.borrow_mut().now = Some(ready());
    test.click("Update the list");
    assert_eq!(test.orders(), ["Look { now: true, language: \"en\" }"]);
    assert_eq!(test.rows("Apps").len(), 2);

    // Wine came with Toren, and the service begins by itself while the window does nothing.
    let installed = Now {
        installed: 1,
        ..Now::default()
    };
    let mut test = Test::new("en", "", Some(installed.clone()));
    test.world.0.borrow_mut().installed = MAILER.into();
    test.goes_on(Now {
        installed: 2,
        ..works(Work::Looks, "")
    });
    test.time += Duration::from_secs(3);
    test.goes_on(Now {
        installed: 2,
        shelf: 0,
        ..works(Work::Looks, "")
    });
    assert_eq!(test.status(), "Fetching the list of apps…");
    assert!(
        test.shows("The list of apps is being fetched for the first time."),
        "{:?}",
        test.ui.semantics()
    );

    let test = Test::new("en", "", None);
    assert_eq!(
        test.status(),
        "The service that installs apps does not answer."
    );
}

#[test]
fn an_installed_app_that_flathub_no_longer_has_can_be_removed() {
    let mut test = Test::with_list("en");
    test.world.0.borrow_mut().installed = "app net.example.Lost\nversion 1\nruntime a/b/c\n".into();
    test.world.0.borrow_mut().now = Some(Now {
        installed: 1,
        ..ready()
    });
    test.click("Update the list");
    test.orders();
    test.click("Installed (1)");
    test.press(ENTER);
    assert!(test.shows("Id: net.example.Lost"));
    test.click("Remove");
    assert_eq!(test.orders(), ["Remove(\"net.example.Lost\")"]);
}

#[test]
fn the_apps_have_names_in_the_language_of_the_user() {
    let test = Test::with_list("sv");
    assert_eq!(
        test.rows("Appar"),
        ["Abacus, Counts", "Brevbäraren, Läs och skriv brev"]
    );
    for language in LANGUAGES {
        let mut test = Test::with_list(language);
        test.press(DOWN);
        test.press(ENTER);
        assert!(test.ui.semantics().len() > 15, "{language}");
    }
}

#[test]
fn pictures_are_read_when_they_are_seen_and_leave_the_service_free() {
    let mut test = Test::with_list("en");
    let read = |test: &Test| core::mem::take(&mut *test.world.0.borrow().read.borrow_mut());
    let red = |test: &mut Test| {
        let mut pixels = std::vec![[0; 4]; 880 * 660];
        test.ui.paint(&mut pixels);
        pixels
            .iter()
            .filter(|[r, g, b, _]| *r == 255 && (*g, *b) == (0, 0))
            .count()
    };
    // Letters, as long as there is nothing else.
    assert_eq!(red(&mut test), 0);
    read(&test);
    let fetches = Now {
        done: 12_000_000,
        of: 39_000_000,
        ..works(Work::FetchesIcons, "")
    };
    test.world.0.borrow_mut().now = Some(fetches.clone());
    test.click("Update the list");
    assert_eq!(
        test.status(),
        "Fetching the apps' pictures, 12 of 39 MB. You can install apps meanwhile."
    );
    assert!(test.shows("Stop"));
    test.goes_on(Now {
        icons: 1,
        ..fetches.clone()
    });
    assert_eq!(red(&mut test), 2 * 32 * 32);
    // Only those of the apps in this tab, once.
    let mut seen = read(&test);
    seen.sort();
    assert_eq!(seen, ["org.example.Abacus", "org.example.Mailer"]);
    test.press(DOWN);
    red(&mut test);
    assert!(read(&test).is_empty());

    test.press(ENTER);
    assert_eq!(red(&mut test), 40 * 40);
    test.click("Install");
    assert_eq!(
        test.orders().last().unwrap(),
        "Install(\"org.example.Mailer\")"
    );
    test.world.0.borrow_mut().installed = MAILER.into();
    // They go on when the app is there, and that is what the user wants to know.
    let id = "org.example.Mailer".into();
    test.goes_on(Now {
        icons: 1,
        installed: 1,
        id,
        ..fetches
    });
    assert_eq!(
        test.status(),
        "Mailer is installed. You find it in the menu, under Installed."
    );
    assert!(!test.shows("Stop"));
}

#[test]
fn a_picture_that_is_wrong_is_no_picture() {
    assert!(crate::picture::decode(ICON).is_some());
    // Where the file ends is where the picture ends, or there is none.
    for len in 0..ICON.len() {
        let picture = crate::picture::decode(&ICON[..len]);
        assert!(picture.is_none_or(|p| (p.width(), p.height()) == (64, 64)));
    }
    assert!(crate::picture::decode(b"").is_none());
    let mut large = ICON.to_vec();
    large[17] = 1;
    assert!(crate::picture::decode(&large).is_none());
}

/// With `SHELF_FILE` and `ICONS_FILE`, what `toren-packages` made: how long things take, and pictures in `PICTURES`.
#[test]
#[ignore = "needs a list of apps"]
fn with_a_real_list() {
    let text = std::fs::read_to_string(std::env::var("SHELF_FILE").unwrap()).unwrap();
    let shelf: &'static str = String::leak(text);
    let picture = |test: &mut Test, name: &str| {
        let Ok(folder) = std::env::var("PICTURES") else {
            return;
        };
        let mut pixels = std::vec![[0; 4]; 880 * 660];
        test.ui.paint(&mut pixels);
        let mut out = b"P6 880 660 255\n".to_vec();
        out.extend(pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]));
        std::fs::write(format!("{folder}/{name}.ppm"), out).unwrap();
    };
    let begun = std::time::Instant::now();
    for language in LANGUAGES {
        let mut now = ready();
        now.icons = u32::from(std::env::var("ICONS_FILE").is_ok());
        let mut test = Test::new(language, shelf, Some(now));
        std::println!("{language} open: {:?}", begun.elapsed());
        picture(&mut test, &format!("{language}-list"));
        test.write("clocks");
        std::println!("search: {:?}", begun.elapsed());
        picture(&mut test, &format!("{language}-search"));
        test.press(ENTER);
        picture(&mut test, &format!("{language}-page"));
        // The widest line of any page fits.
        test.press(ESCAPE);
    }
}

/// What was chosen when Toren was installed is among what is installed before it is here, with or without a list of apps.
#[test]
fn what_comes_by_itself_is_shown_with_why_it_did_not_come_yet() {
    const OFFLINE: u32 = exit::SERVER | 2;
    let firefox = toren_gui_proto::installed::FIREFOX;
    let proton = toren_gui_proto::installed::PROTON;
    let text = |why| {
        format!(
            "app org.winehq.Wine\nversion 1\napp {firefox}\nwaits {why}\napp {proton}\nwaits {why}\n"
        )
    };
    let mut test = Test::new("en", "", Some(ready()));
    let mut installed = 0;
    let mut goes_on = |test: &mut Test, text: String, work, id: &str| {
        installed += 1;
        test.world.0.borrow_mut().installed = text;
        // It asks seldom while nothing is done.
        test.time += Duration::from_secs(3);
        test.goes_on(Now {
            installed,
            ..works(work, id)
        });
    };
    goes_on(&mut test, text(0), Work::Nothing, "");
    test.click("Installed (3)");
    assert_eq!(
        test.rows("Apps"),
        [
            "Proton, Waiting to be fetched",
            "Firefox, Waiting to be fetched",
            "Wine, Installed",
        ]
    );
    goes_on(&mut test, text(OFFLINE), Work::Nothing, "");
    let why = "This computer has no network. Connect to one and try again.";
    assert_eq!(
        test.rows("Apps")[0],
        format!("Proton, {why}, Is tried again")
    );
    test.press(ENTER);
    assert!(test.shows(why));
    test.press(ESCAPE);
    goes_on(&mut test, text(exit::UNKNOWN), Work::Nothing, "");
    assert!(test.rows("Apps")[0].ends_with("Cannot be installed"));
    goes_on(&mut test, text(0), Work::FetchesApp, firefox);
    assert_eq!(
        test.rows("Apps")[..2],
        ["Proton, Waiting to be fetched", "Firefox, Being fetched"]
    );
    let here = format!("app org.winehq.Wine\nversion 1\napp {firefox}\nversion 2\n");
    goes_on(&mut test, here, Work::Nothing, "");
    assert_eq!(test.rows("Apps"), ["Firefox, Installed", "Wine, Installed"]);
}

/// The line at the bottom is about what the user asked for, also when the service has done something else since.
#[test]
fn what_the_user_stopped_is_not_taken_for_what_came_by_itself() {
    let mut test = Test::with_list("en");
    test.press(ENTER);
    test.click("Install");
    test.goes_on(Now {
        gives_way: true,
        ..works(Work::FetchesApp, "org.example.Mailer")
    });
    test.goes_on(works(Work::Nothing, "org.example.Mailer"));
    assert_eq!(test.status(), "Abacus is not installed.");
}

/// The desktop opens Proton's page when a game needs it.
#[test]
fn the_desktop_opens_the_page_of_proton() {
    const WITH_PROTON: &str = "\
app com.valvesoftware.Steam.CompatibilityTool.Proton-GE
size 1500000000
download 674000000
name Proton
summary Runs Windows games
";
    // Nothing is said about it before the shelf is there.
    let mut test = Test::new("en", "", None);
    test.ui.set_page("proton");
    assert!(test.shows("Proton"));
    let texts = test.ui.semantics();
    assert!(!texts.iter().any(|node| node.name.contains("Fetches")));

    let mut test = Test::new("en", WITH_PROTON, Some(ready()));
    test.ui.set_page("proton");
    assert!(test.shows("Fetches 674 MB and takes 1500 MB on the disk."));
    test.orders();
    let id = toren_gui_proto::installed::PROTON;
    test.world.0.borrow_mut().now = Some(works(Work::Installs, id));
    test.click("Install");
    assert_eq!(test.orders(), [format!("Install({id:?})")]);
    test.world.0.borrow_mut().installed = format!("app {id}\nversion 1\n");
    test.goes_on(Now {
        installed: 1,
        ..works(Work::Nothing, id)
    });
    assert_eq!(test.status(), "Proton is installed. Start the game again.");
}

/// The menu does not have Wine, only the programs that run in it.
#[test]
fn it_says_how_to_start_a_program_in_wine() {
    const WITH_WINE: &str = "app org.winehq.Wine\nsize 9\ndownload 9\nname Wine\n";
    let mut test = Test::new("en", WITH_WINE, Some(ready()));
    test.click("Not confirmed");
    test.press(ENTER);
    let id = toren_gui_proto::installed::WINE;
    test.world.0.borrow_mut().now = Some(works(Work::Installs, id));
    test.click("Install");
    test.world.0.borrow_mut().installed = format!("app {id}\nversion 1\n");
    test.goes_on(Now {
        installed: 1,
        ..works(Work::Nothing, id)
    });
    assert_eq!(
        test.status(),
        "Wine is installed. Open a Windows program in Files to start it."
    );
}
