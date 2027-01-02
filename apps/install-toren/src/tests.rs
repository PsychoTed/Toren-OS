// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::wifi;
use crate::world::*;
use alloc::string::String;
use alloc::vec::Vec;
use std::format;
use toren_settings::{Keymap, Language, logs};
use toren_setup::{
    Card, Change, Computer, DRIVERS, Disk, Format, GAMES, NO_DRIVERS, Phase, Refusal, Room, State,
};

/// From the page about the password to the last one, in English.
fn encrypt(test: &mut Test) {
    test.write("correct horse");
    test.press(ENTER);
    test.write("correct horse");
    test.click("Next");
    assert!(test.has("1. abandon") && test.has("24. actual"));
    test.click("Next");
    // The numbers above: words 1, 7, 12 and one of the rest.
    let places = test.ui.app().asked_words;
    for at in places {
        let word = String::from(test.ui.app().word(at));
        test.write(&word[..word.len().min(4)]);
        test.press(ENTER);
    }
    test.wait();
}

#[test]
fn beside_windows_with_a_shared_partition() {
    let mut test = Test::new("en", [windows(), blank()].into());
    test.write("stockholm");
    assert!(test.has("Time zone: Stockholm"));
    test.go_to_the_disks();
    assert!(test.rows()[0].contains("Partitions: 3 (Windows, Bilder)"));
    test.click("Next");
    test.write("20");
    test.click("Make the rest a partition");
    test.click("Next");
    test.click("Windows games");
    test.click("Web browser");
    test.click("Web browser");
    test.click("Next");
    encrypt(&mut test);
    let rows = test.rows();
    assert!(rows.iter().all(|row| !row.contains("Erased")), "{rows:?}");
    for (what, name) in [
        ("Created", "Toren"),
        ("Created", "SHARED"),
        ("Not touched", "Bilder"),
        ("Disk that is not touched", "Example HDD"),
    ] {
        let line = |row: &String| row.contains(what) && row.contains(name);
        assert!(rows.iter().any(line), "{what} {name}: {rows:?}");
    }
    // Enter alone never begins.
    test.write("k7pq");
    test.press(ENTER);
    test.wait();
    assert!(test.world.0.borrow().order.is_none());
    test.click("Install");
    let order = test.order();
    let toren = mib(41 * G, 61 * G);
    assert_eq!(
        (order.disk, order.table, order.area),
        (0, 0x1234_5678, Some(toren))
    );
    let [Change::New { area, format, name }] = &order.changes[..] else {
        panic!("{:?}", order.changes)
    };
    assert_eq!(*area, mib(61 * G, 100 * G - 1));
    assert_eq!((*format, name.as_str()), (Format::ExFat, "SHARED"));
    assert_eq!(order.password.as_deref().unwrap(), "correct horse");
    assert_eq!(order.zone, "Europe/Stockholm");
    // The box for drivers is ticked already.
    assert_eq!(order.programs, GAMES | DRIVERS);
    // Nobody unticked it.
    assert!(order.updates);
    assert_eq!(
        (order.language.as_str(), order.keyboard.as_str()),
        ("en", "us")
    );
    // Nothing secret is left in the window.
    assert!(test.has("Installing") && test.ui.app().secrets.is_none());
    let password = crate::field::Field::Password;
    assert_eq!(test.ui.app().fields.get(password), "");
    test.world.0.borrow_mut().state.phase = Phase::Done;
    test.wait();
    assert!(test.has("Toren is installed"));
    assert!(test.has("The programs you chose are fetched when Toren has a network."));
}

#[test]
fn a_disk_with_nothing_to_be_beside_is_taken_whole_only_by_a_press() {
    let mut test = Test::new("en", [blank()].into());
    test.go_to_the_disks();
    assert_eq!(test.status(), "Choose where on the disk Toren goes.");
    test.click("Next");
    assert!(test.has("The whole disk"), "it goes nowhere");
    test.click("The whole disk");
    (0..2).for_each(|_| test.click("Next"));
    test.click("Look for updates by itself");
    test.click("Next");
    test.click("Not encrypted");
    test.click("Next");
    test.write("k7pq");
    test.click("Install");
    let order = test.order();
    assert!(!order.updates);
    assert_eq!(order.changes, [Change::Empty]);
    assert_eq!(
        (order.area.unwrap(), order.password),
        (mib(1, 8 * G - 1), None)
    );
}

#[test]
fn partitions_are_planned_by_hand() {
    let mut test = Test::new("en", [windows()].into());
    test.go_to_the_disks();
    test.click("Choose partitions");
    test.click("Next");
    assert!(test.status().starts_with("Choose free space"));
    // The partition with pictures goes, and what it had is one with the free space after it.
    test.click("Bilder");
    test.click("Delete");
    test.click("Free");
    test.click("Toren here");
    test.write("30");
    test.click("OK");
    test.click("Free");
    test.click("New partition");
    test.click("For Windows");
    test.write("9");
    test.press(ENTER);
    let rows = test.rows();
    assert!(
        rows[2].contains("Toren") && rows[2].contains("30 GiB"),
        "{rows:?}"
    );
    assert!(
        rows[3].contains("For Windows") && rows[3].contains("9 GiB"),
        "{rows:?}"
    );
    test.click("Next");
    test.click("Next");
    test.click("Not encrypted");
    test.click("Next");
    let erased = |row: &String| row.contains("Erased") && row.contains("Bilder");
    assert!(test.rows().iter().any(erased), "{:?}", test.rows());
    test.write("k7pq");
    test.click("Install");
    let order = test.order();
    let windows = Change::New {
        area: mib(70 * G, 79 * G),
        format: Format::Windows,
        name: String::new(),
    };
    assert_eq!(order.changes, [Change::Delete(3), windows]);
    assert_eq!(order.area.unwrap(), mib(40 * G, 70 * G));
}

#[test]
fn what_starts_windows_is_not_removed_without_a_word() {
    let mut test = Test::new("en", [windows()].into());
    test.go_to_the_disks();
    test.click("Choose partitions");
    test.click("Next");
    test.click("Start partition");
    test.click("Delete");
    assert!(test.has("You remove a start partition."));
    test.click("Undo all");
    assert!(!test.has("You remove a start partition."));
    // Only files are formatted.
    test.click("Start partition");
    let nodes = test.ui.semantics();
    let format = nodes.iter().find(|n| n.name == "Format").unwrap();
    assert!(
        format!("{format:?}").contains("disabled: true"),
        "{format:?}"
    );
}

#[test]
fn a_size_must_fit() {
    let mut test = Test::new("en", [windows()].into());
    test.go_to_the_disks();
    test.click("Next");
    for (typed, why) in [
        ("1", "That is too small."),
        ("60", "That is more than there is."),
    ] {
        test.write(typed);
        assert!(test.status().starts_with(why), "{typed}: {}", test.status());
        test.press(ENTER);
        assert!(test.has("GiB for Toren"), "it stays");
        (0..typed.len()).for_each(|_| test.press(0x0e));
    }
    test.press(ENTER);
    test.press(ENTER);
    assert!(test.has("Password: "));
}

#[test]
fn a_password_is_the_same_twice_and_a_short_one_is_confirmed() {
    let mut test = Test::new("en", [windows()].into());
    (0..6).for_each(|_| test.click("Next"));
    test.write("short");
    test.press(ENTER);
    test.write("shor");
    assert_eq!(test.status(), "The two are not the same yet.");
    test.write("t");
    assert!(test.status().starts_with("Shorter than 12"));
    assert!(test.has("Password: •••••") && !test.has("Password: s"));
    test.click("Use it though it is short");
    test.click("Next");
    assert!(test.has("1. abandon"));
    // A wrong word stops it.
    test.click("Next");
    test.write("zoo");
    test.click("Next");
    assert!(test.status().starts_with("All four"));
}

#[test]
fn a_refusal_is_told_and_a_changed_disk_is_looked_at_again() {
    let mut test = Test::new("en", [windows()].into());
    let to_the_end = |test: &mut Test| {
        test.click("Not encrypted");
        test.click("Next");
        test.write("k7pq");
        test.click("Install");
    };
    (0..6).for_each(|_| test.click("Next"));
    test.world.0.borrow_mut().refusal = Refusal::Memory;
    to_the_end(&mut test);
    assert!(
        test.status()
            .starts_with("There is too little free memory.")
    );
    test.world.0.borrow_mut().refusal = Refusal::Changed;
    test.world.0.borrow_mut().disks = [blank()].into();
    test.write("k7pq");
    test.click("Install");
    assert!(test.rows()[0].contains("Example HDD"));
}

#[test]
fn a_cut_off_installation_is_finished() {
    let disk = Disk {
        room: Room::CutOff,
        ..windows()
    };
    let mut test = Test::new("en", [disk].into());
    test.go_to_the_disks();
    test.click("Next");
    assert!(test.has("Nothing is erased."));
    test.write("k7pq");
    test.click("Install");
    let finish = test.world.0.borrow().finish.clone();
    assert_eq!(finish, Some((0, "k7pq".into())));
}

#[test]
fn an_installation_goes_on_in_a_new_window_and_tells_why_it_failed() {
    let state = State {
        phase: Phase::Apps,
        only_disk: false,
        percent: 40,
        why: String::new(),
    };
    let mut test = Test::with("en", [windows()].into(), state, Card::Shielded);
    assert!(test.has("Installing") && test.has("40 %"));
    test.fits("works");
    test.world.0.borrow_mut().state = State {
        phase: Phase::Failed,
        only_disk: false,
        percent: 255,
        why: "the disk is full".into(),
    };
    test.wait();
    assert!(test.has("the disk is full"));
    test.fits("failed");
    test.world.0.borrow_mut().state = State::default();
    test.fits("failed");
    test.click("Begin again");
    assert!(test.rows()[0].contains("Example 990"));
}

#[test]
fn the_last_page_restarts_the_computer() {
    let done = State {
        phase: Phase::Done,
        only_disk: false,
        percent: 255,
        why: "not all apps are installed".into(),
    };
    for language in ["en", "sv", "de", "fr"] {
        let mut test = Test::with(language, [windows()].into(), done.clone(), Card::Shielded);
        test.fits("done");
    }
    let mut test = Test::with("en", [windows()].into(), done, Card::Shielded);
    assert!(test.has("Take out the USB stick and restart.") && test.has("not all apps"));
    test.world.0.borrow_mut().can_restart = false;
    test.click("Restart");
    test.wait();
    assert!(test.status().contains("did not restart"));
    test.fits("not-restarted");
    test.world.0.borrow_mut().can_restart = true;
    test.click("Restart");
    test.wait();
    assert!(test.has("Restarting") && !test.has("did not restart"));
}

#[test]
fn something_moves_while_the_installer_works() {
    let state = State {
        phase: Phase::Formats,
        percent: 255,
        ..State::default()
    };
    let mut test = Test::with("en", [windows()].into(), state, Card::Shielded);
    test.fits("works-unknown");
    let before = test.ui.app().beats;
    test.wait();
    assert!(test.ui.app().beats > before);
}

#[test]
fn an_installer_that_ends_is_noticed() {
    let state = State {
        phase: Phase::Formats,
        only_disk: false,
        ..State::default()
    };
    let mut test = Test::with("en", [windows()].into(), state, Card::Shielded);
    test.world.0.borrow_mut().is_gone = true;
    (0..3).for_each(|_| test.wait());
    assert!(test.has("The installation did not finish"));
}

#[test]
fn the_window_follows_the_language_and_the_keyboard() {
    let mut test = Test::new("en", [windows()].into());
    test.click("Svenska");
    test.click("Swedish");
    assert_eq!(
        test.world.0.borrow().settings,
        [
            logs::Request::Language(Language::Swedish),
            logs::Request::Keymap(Keymap::Swedish)
        ]
    );
    // The city in the list is the Swedish one, and with it the zone.
    assert!(test.has("Stockholm"));
}

#[test]
fn only_the_partitions_are_changed() {
    let mut test = Test::new("en", [windows()].into());
    test.go_to_the_disks();
    test.click("Only change the disk");
    test.click("Next");
    assert!(test.status().starts_with("Nothing is changed yet."));
    assert!(!test.has("Toren here"));
    let free = test
        .rows()
        .iter()
        .position(|row| row.starts_with("Free"))
        .unwrap();
    test.click(&test.rows()[free].clone());
    test.click("New partition");
    test.write("5");
    test.click("OK");
    // Neither programs nor a password: straight to the end.
    test.click("Next");
    assert!(test.has("Toren is not installed."));
    assert!(!test.has("Your files are"));
    test.write("k7pq");
    test.click("Change the disk");
    let order = test.order();
    assert_eq!((order.area, order.password), (None, None));
    assert!(matches!(order.changes[..], [Change::New { .. }]));
    test.world.0.borrow_mut().state = State {
        phase: Phase::Done,
        only_disk: true,
        ..State::default()
    };
    test.wait();
    assert!(test.has("The disk is changed") && !test.has("Toren is installed"));
    assert!(test.has("Restart"));
    test.world.0.borrow_mut().state = State::default();
    test.click("To the disks");
    assert!(test.has("Choose where on the disk Toren goes.") || test.has("Beside what is there"));
}

#[test]
fn no_disk_is_said() {
    let test = Test::new("en", Vec::new());
    assert!(test.has("Toren found no disk"));
}

#[test]
fn a_usb_disk_and_the_stick_have_their_own_words() {
    for language in LANGUAGES {
        for (stick, none, done, name) in [
            (false, "no-disk-usb", "done-usb-hint", "usb"),
            (true, "no-disk-stick", "done-stick-hint", "stick"),
        ] {
            let on = |disks: Vec<Disk>, phase| {
                let state = State {
                    phase,
                    ..State::default()
                };
                let computer = Computer {
                    disks: disks.len() as u8,
                    stick,
                    usb: true,
                    code: "K7PQ".into(),
                    ..Computer::default()
                };
                Test::on(language, disks, state, computer)
            };
            let mut test = on(Vec::new(), State::default().phase);
            assert!(test.has(&toren_text(&test, none)), "{language} {name}");
            test.fits(&format!("0-{name}"));
            let mut test = on([blank()].into(), Phase::Done);
            assert!(test.has(&toren_text(&test, done)), "{language} {name}");
            test.fits(&format!("11-{name}"));
        }
        let computer = Computer {
            disks: 1,
            stick: true,
            usb: true,
            ..Computer::default()
        };
        let mut test = Test::on(language, [windows()].into(), State::default(), computer);
        let next = toren_text(&test, "next");
        (0..3).for_each(|_| test.click(&next));
        assert!(test.has(&toren_text(&test, "way-whole-stick")));
        test.fits("4-stick");
    }
}

#[test]
fn every_page_fits_in_every_language() {
    for language in LANGUAGES {
        let mut test = Test::with(
            language,
            [windows(), blank()].into(),
            State::default(),
            Card::All,
        );
        let app = |test: &Test, id| toren_text(test, id);
        test.fits("1-place");
        let next = app(&test, "next");
        test.click(&next);
        test.wait();
        test.click("home");
        test.write("password");
        test.fits("2-network");
        test.click(&next);
        test.fits("3-devices");
        test.click(&next);
        test.fits("4-disk");
        let own = app(&test, "way-own");
        test.click(&own);
        test.click(&next);
        test.click("Bilder");
        test.fits("5-table");
        let delete = app(&test, "delete");
        test.click(&delete);
        test.click("Windows");
        let format = app(&test, "act-format");
        test.click(&format);
        test.fits("5-table-format");
        let cancel = app(&test, "cancel");
        test.click(&cancel);
        let start = app(&test, "use-start");
        test.click(&start);
        test.click(&delete);
        test.fits("5-table-warns");
        let back = app(&test, "back");
        test.click(&back);
        let beside = app(&test, "way-beside");
        test.click(&beside);
        test.click(&next);
        test.write("20");
        let share = app(&test, "share");
        test.click(&share);
        test.fits("5-size");
        test.click(&next);
        test.fits("6-programs");
        let browser = app(&test, "program-browser");
        test.click(&browser);
        test.click(&next);
        test.write("weak");
        let suggest = app(&test, "suggest");
        test.click(&suggest);
        test.fits("7-password");
        let plain = app(&test, "not-encrypted");
        test.click(&plain);
        test.fits("7-plain");
        let encrypted = app(&test, "encrypted");
        test.click(&encrypted);
        test.press(ENTER);
        test.write("weak");
        let weak = app(&test, "password-weak-ok");
        test.click(&weak);
        test.click(&next);
        test.fits("8-words");
        test.click(&next);
        test.fits("8-repeat");
        for at in test.ui.app().asked_words {
            let word = String::from(test.ui.app().word(at));
            test.write(&word);
            test.press(ENTER);
        }
        test.wait();
        test.fits("9-check");
        assert!(test.has("K7PQ"), "{language}");
        let world = test.world.clone();
        test.write("k7pq");
        let install = app(&test, "install");
        test.click(&install);
        world.0.borrow_mut().state = State {
            phase: Phase::Done,
            why: "not all apps are installed".into(),
            ..State::default()
        };
        test.wait();
        assert!(test.has(&toren_text(&test, "done-programs")), "{language}");
        test.fits("11-done");
    }
}

#[test]
fn the_pages_of_the_disk_alone_fit_in_every_language() {
    for language in LANGUAGES {
        let mut test = Test::new(language, [windows(), blank()].into());
        let next = toren_text(&test, "next");
        (0..3).for_each(|_| test.click(&next));
        for id in ["way-disk", "next", "empty"] {
            let name = toren_text(&test, id);
            test.click(&name);
        }
        test.fits("5-only-disk");
        test.click(&next);
        test.fits("9-only-disk");
        // A window that is opened during it, or afterwards, knows what it was.
        for (phase, name) in [
            (Phase::Partitions, "10-only-disk"),
            (Phase::Failed, "11-only-disk-failed"),
            (Phase::Done, "11-only-disk"),
        ] {
            let state = State {
                phase,
                only_disk: true,
                percent: 40,
                why: "the disk driver does not answer".into(),
            };
            Test::with(language, [windows()].into(), state, Card::Shielded).fits(name);
        }
    }
}

/// A text without arguments, in the window's language.
fn toren_text(test: &Test, id: &str) -> String {
    let (_, file) = crate::TRANSLATIONS
        .iter()
        .find(|(language, _)| *language == test.language)
        .unwrap();
    let line = file.lines().find_map(|line| {
        let (name, text) = line.split_once(" = ")?;
        (name == id).then_some(text)
    });
    line.unwrap().into()
}

#[test]
fn sizes_are_short() {
    use crate::shown::size;
    const GIB: u64 = 1 << 30;
    assert_eq!(size(GIB, "en"), "1 GiB");
    assert_eq!(size(GIB * 3 / 2, "en"), "1.5 GiB");
    assert_eq!(size(GIB * 3 / 2, "sv"), "1,5 GiB");
    assert_eq!(size(3726 * GIB, "sv"), "3,6 TiB");
    assert_eq!(size(100 << 20, "sv"), "100 MiB");
    assert_eq!(size(GIB * 931 + GIB / 2, "en"), "931 GiB");
}

/// A test that has come to the page about the network, and what the order says about it in the end.
fn network(card: Card) -> Test {
    let mut test = Test::with("en", [windows()].into(), State::default(), card);
    test.click("Next");
    test.wait();
    test
}

fn network_in_the_order(test: &mut Test) -> Vec<u8> {
    (0..5).for_each(|_| test.click("Next"));
    test.click("Not encrypted");
    test.click("Next");
    test.write("k7pq");
    test.click("Install");
    test.order().network.to_vec()
}

#[test]
fn the_network_that_is_joined_goes_to_the_installed_toren() {
    let mut test = network(Card::Shielded);
    assert!(test.has("Choose your Wi-Fi network"));
    // Too short for any network.
    test.click("home");
    test.write("short");
    test.press(ENTER);
    test.wait();
    assert_eq!(test.world.0.borrow().status, wifi::IDLE);
    (0..5).for_each(|_| test.press(0x0e));
    test.write("wrong guess");
    test.click("Join");
    test.wait();
    assert!(test.has("That password is not right."));
    // It can be typed again at once.
    test.write("password");
    assert!(test.has("Wi-Fi password: ••••••••"));
    test.press(ENTER);
    test.wait();
    assert!(test.has("Joined “home”."));
    assert_eq!(network_in_the_order(&mut test), b"\x04home\x08password");
    // Nothing of it is left in the window.
    assert!(test.ui.app().network.kept().is_empty());
}

#[test]
fn a_network_without_a_password_is_not_remembered() {
    let mut test = network(Card::Shielded);
    test.click("work");
    assert!(!test.has("Wi-Fi password"), "it cannot be joined");
    test.click("cafe");
    test.click("Join");
    test.wait();
    assert!(test.has("Joined “cafe”."));
    assert!(network_in_the_order(&mut test).is_empty());
}

#[test]
fn it_goes_on_without_a_network() {
    let mut test = network(Card::All);
    assert!(test.has("that card is not used while installing"));
    test.world.0.borrow_mut().has_guest = false;
    test.wait();
    assert!(test.has("No network yet."));
    test.world.0.borrow_mut().has_guest = true;
    test.world.0.borrow_mut().status = wifi::NO_CARD | wifi::CABLE;
    test.wait();
    assert!(test.has("A network cable is connected."));
    assert!(network_in_the_order(&mut test).is_empty());
}

#[test]
fn the_box_for_drivers_is_ticked_and_only_there_when_one_is_needed() {
    let mut test = Test::new("en", [windows(), blank()].into());
    assert_eq!(test.ui.app().programs, 0);
    test.go_to_the_disks();
    assert_eq!(test.ui.app().programs, DRIVERS);
    test.click("Next");
    test.click("Next");
    test.click("Drivers for this computer");
    assert_eq!(test.ui.app().programs, NO_DRIVERS, "asked, and no");
    // The same when the person goes back to the devices and on again.
    for _ in 0..3 {
        test.click("Back");
    }
    test.click("Next");
    assert_eq!(test.ui.app().programs, NO_DRIVERS);
    // No device waits for one.
    test.world.0.borrow_mut().devices = function(0x10de, 0x1f11, 0x03_0000, 2);
    test.click("Back");
    test.click("Back");
    test.click("Next");
    assert_eq!(test.ui.app().programs, 0);
    test.click("Next");
    test.click("Next");
    test.click("Next");
    assert!(test.has("Web browser") && !test.has("Drivers for this computer"));
}
