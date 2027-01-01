// SPDX-License-Identifier: MIT OR Apache-2.0
//! The same window as the installer's, where only partitions change and the desktop asks for the code.

use crate::ids;
use crate::world::*;
use alloc::string::String;
use alloc::vec::Vec;
use toren_setup::{Change, Computer, Disk, Format, Phase, Refusal, State};

fn open(language: &'static str, disks: Vec<Disk>) -> Test {
    let computer = Computer {
        manages: true,
        disks: disks.len() as u8,
        ..Computer::default()
    };
    Test::on(language, disks, State::default(), computer)
}

/// Toren runs from the second partition.
fn own() -> Disk {
    let mut disk = windows();
    disk.parts[1].runs = true;
    // A little less than 2 GiB, as a computer with so much says.
    disk.swap = 1950;
    disk
}

fn text(language: &str, id: &str) -> String {
    let (_, all) = crate::TRANSLATIONS
        .iter()
        .find(|(tag, _)| *tag == language)
        .unwrap();
    let lines = all.lines().filter_map(|line| line.split_once(" = "));
    lines
        .into_iter()
        .find(|(key, _)| *key == id)
        .unwrap()
        .1
        .into()
}

fn phase(test: &Test, phase: Phase, why: &str) {
    test.world.0.borrow_mut().state = State {
        phase,
        only_disk: true,
        percent: 40,
        why: why.into(),
    };
}

#[test]
fn a_change_waits_for_the_desktop_and_is_then_carried_out() {
    let mut test = open("en", [own(), blank()].into());
    assert!(test.has("Example HDD 8 GB") && test.has("Toren runs from it"));
    // Three partitions, a free space, and two disks above them.
    assert_eq!(test.rows().len(), 6);
    test.click("Bilder");
    test.click("Delete");
    test.click("Next");
    assert!(!test.has("code"), "the window has no code to show");
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    let order = test.order();
    assert_eq!((order.disk, order.changes), (0, [Change::Delete(3)].into()));
    assert!(order.area.is_none() && order.password.is_none() && order.code.is_empty());
    assert!(test.has("Press Ctrl+Alt+Del"));
    phase(&test, Phase::Partitions, "");
    test.wait();
    assert!(test.has("Changing the disk") && !test.has("Press Ctrl+Alt+Del"));
    phase(&test, Phase::Done, "");
    test.wait();
    assert!(test.has("The disk is ready to use") && !test.has("Restart"));
    phase(&test, Phase::Waits, "");
    test.click("To the disks");
    assert_eq!(test.rows().len(), 6);
}

#[test]
fn what_is_not_allowed_can_be_asked_for_again() {
    let mut test = open("en", [blank()].into());
    test.click("Empty the whole disk");
    test.click("Next");
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    // Not in time, or the button for it.
    phase(&test, Phase::Waits, "");
    test.wait();
    assert!(test.status().contains("not allowed"));
    test.world.0.borrow_mut().order = None;
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    assert_eq!(test.order().changes, [Change::Empty]);
}

#[test]
fn what_toren_runs_from_has_no_buttons() {
    let mut test = open("en", [own()].into());
    test.click("Windows");
    let before = test.rows();
    for name in ["Delete", "Format", "Empty the whole disk"] {
        test.click(name);
        assert_eq!(test.rows(), before, "{name}");
    }
    assert!(test.status().contains("Toren runs from this"));
    let mut other = own();
    other.parts[1].runs = false;
    let mut test = open("en", [other].into());
    test.click("Windows");
    test.click("Delete");
    assert_ne!(test.rows(), before);
}

#[test]
fn a_table_that_was_cut_off_can_be_repaired() {
    let mut damaged = own();
    damaged.room = toren_setup::Room::Damaged;
    (damaged.editable, damaged.table) = (false, 0);
    let mut test = open("en", [damaged].into());
    assert!(test.has("The two copies of the partition table are not the same"));
    test.click("Bilder");
    test.click("Delete");
    assert!(test.status().contains("Nothing is changed"));
    test.click("Repair the partition table");
    test.click("Next");
    assert!(test.has("Repair the partition table"));
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    assert_eq!(test.order().changes, [Change::Repair]);
}

#[test]
fn a_disk_that_changed_is_looked_at_again() {
    let mut test = open("en", [blank(), own()].into());
    test.click(&own().model);
    test.click("Bilder");
    test.click("Format");
    test.click("OK");
    test.click("Next");
    test.world.0.borrow_mut().refusal = Refusal::Changed;
    test.world.0.borrow_mut().disks[1].parts.pop();
    test.click("Change the disk");
    let changes = test.order().changes;
    assert!(matches!(
        changes[..],
        [Change::Format {
            number: 3,
            format: Format::ExFat,
            ..
        }]
    ));
    assert!(!test.has("Bilder") && test.has("Toren runs from it"));
}

#[test]
fn every_page_fits_in_every_language() {
    for language in LANGUAGES {
        let label = include_str!("../i18n/en.ftl");
        assert!(label.contains(ids::DISKS_TITLE.0));
        let say = |id: &str| text(language, id);
        let mut test = open(language, [own(), blank(), blank(), blank()].into());
        test.fits("disks-1");
        test.click("Bilder");
        test.fits("disks-2-item");
        test.click(&say("act-format"));
        test.fits("disks-3-format");
        test.click(&say("apply"));
        test.click(&say("next"));
        test.fits("disks-4-check");
        phase(&test, Phase::Asks, "");
        test.click(&say("change-disk"));
        test.fits("disks-5-asks");
        phase(&test, Phase::Partitions, "");
        test.wait();
        test.fits("disks-6-works");
        phase(
            &test,
            Phase::Failed,
            "the disk changed since it was shown, so nothing was written",
        );
        test.wait();
        test.fits("disks-7-failed");
        phase(&test, Phase::Done, "");
        let mut test = open(language, Vec::new());
        test.fits("disks-8-none");
        test.world.0.borrow_mut().is_gone = true;
        let mut damaged = blank();
        damaged.room = toren_setup::Room::Damaged;
        let mut test = open(language, [damaged].into());
        test.fits("disks-9-damaged");
        let mut test = open(language, [own()].into());
        test.click(&say("free"));
        test.click(&say("act-new"));
        test.click(&say("for-swap"));
        test.fits("disks-10-swap");
    }
}

#[test]
fn toren_gets_a_swap_partition_that_suits_the_memory() {
    let mut test = open("en", [windows()].into());
    test.click("Free");
    test.click("New partition");
    assert!(test.has("For Linux") && !test.has("For Toren’s memory"));
    let mut test = open("en", [own()].into());
    test.click("Free");
    test.click("New partition");
    test.click("For Toren’s memory");
    assert!(test.has("GiB (empty: all): 2") && test.has("Toren begins to use it at once"));
    test.click("For Linux");
    assert!(!test.has("GiB (empty: all): 2"));
    test.click("For Toren’s memory");
    test.click("OK");
    test.click("Next");
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    let changes = test.order().changes;
    let [
        Change::New {
            area,
            format: Format::Swap,
            name,
        },
    ] = &changes[..]
    else {
        panic!("{changes:?}");
    };
    assert!(name.is_empty());
    assert_eq!(own().bytes(*area), 2 << 30);
    // Nothing typed is not the whole disk.
    let mut test = open("en", [own()].into());
    test.click("Free");
    test.click("New partition");
    test.click("For Toren’s memory");
    test.press(14);
    test.click("OK");
    test.click("Next");
    phase(&test, Phase::Asks, "");
    test.click("Change the disk");
    let changes = test.order().changes;
    let [Change::New { area, .. }] = &changes[..] else {
        panic!("{changes:?}");
    };
    assert_eq!(own().bytes(*area), 2 << 30);
}
