// SPDX-License-Identifier: MIT OR Apache-2.0
extern crate std;

use super::plan::{DATA_MIN, Fate, GIB, MIB, Plan, Refused, TOREN_MIN};
use super::*;
use std::string::ToString;
use std::vec;

/// Sectors of 512 bytes in a MiB.
const M: u64 = 2048;

fn mib(from: u64, to: u64) -> Range {
    (from * M, to * M - 1)
}

fn part(number: u32, area: Range, usage: Use, system: &str, name: &str) -> Part {
    let (system, name) = (system.into(), name.into());
    Part {
        number,
        area,
        usage,
        system,
        name,
        runs: false,
    }
}

/// 100 GiB: a start partition, 40 GiB of Windows, 1 GiB of data, and the rest free.
fn windows() -> Disk {
    const G: u64 = 1024;
    let end = 100 * G - 1;
    Disk {
        model: "Example".into(),
        driver: "nvme".into(),
        sectors: 100 * G * M,
        sector_size: 512,
        room: Room::Free,
        editable: true,
        windows: true,
        table: 0x1234_5678,
        partitions: 3,
        parts: vec![
            part(1, mib(1, 101), Use::Start, "FAT", ""),
            part(2, mib(101, 40 * G), Use::Data, "NTFS", "Windows"),
            part(5, mib(40 * G, 41 * G), Use::Data, "NTFS", "Å\u{308}"),
        ],
        free: vec![mib(41 * G, end)],
        whole: mib(1, end),
        swap: 3900,
    }
}

fn order() -> Order {
    Order {
        disk: 1,
        table: 7,
        sectors: 1 << 40,
        changes: vec![
            Change::Empty,
            Change::Repair,
            Change::Delete(3),
            Change::New {
                area: (2048, 4095),
                format: Format::Windows,
                name: String::new(),
            },
            Change::Format {
                number: 9,
                format: Format::Fat32,
                name: "SHARED".into(),
            },
        ],
        area: Some((4096, 1 << 30)),
        password: Some(Zeroizing::new("lösen".into())),
        card: true,
        language: "sv".into(),
        keyboard: "se".into(),
        zone: "Europe/Stockholm".into(),
        network: Zeroizing::new(b"\x04home\x08password".to_vec()),
        programs: GAMES | BROWSER | NO_DRIVERS,
        updates: true,
        code: "K7PQ".into(),
    }
}

#[test]
fn requests_there_and_back() {
    let plain = Order {
        password: None,
        changes: vec![],
        ..order()
    };
    for request in [
        Request::Computer,
        Request::Disk(15),
        Request::Secrets,
        Request::Start(order()),
        Request::Start(plain),
        Request::Finish {
            disk: 1,
            code: "K7PQ".into(),
        },
        Request::Start(Order {
            area: None,
            password: None,
            ..order()
        }),
        Request::State,
        Request::Restart,
        Request::Cancel,
    ] {
        let bytes = request.encode().unwrap();
        assert_eq!(Request::decode(&bytes), Ok(request));
        // Whatever is cut off, it is noticed.
        for len in 0..bytes.len() {
            assert!(Request::decode(&bytes[..len]).is_err());
        }
    }
    let long = Order {
        password: Some(Zeroizing::new("a".repeat(PASSWORD_MAX + 1))),
        ..order()
    };
    assert!(Request::Start(long).encode().is_err());
    let none = Order {
        password: Some(Zeroizing::new(String::new())),
        ..order()
    };
    let bytes = Request::Start(none).encode().unwrap();
    assert_eq!(Request::decode(&bytes), Err(DecodeError::Value));
    let many = Order {
        changes: vec![Change::Empty; CHANGES_MAX + 1],
        ..order()
    };
    assert!(Request::Start(many).encode().is_err());
    let long = Order {
        network: Zeroizing::new(vec![0; NETWORK_MAX + 1]),
        ..order()
    };
    assert!(Request::Start(long).encode().is_err());
    // An area that ends before it begins, and one whose length is not a number.
    for area in [(9, 8), (0, u64::MAX)] {
        let wrong = Order {
            area: Some(area),
            ..order()
        };
        let bytes = Request::Start(wrong).encode().unwrap();
        assert_eq!(Request::decode(&bytes), Err(DecodeError::Value));
    }
}

#[test]
fn answers_there_and_back() {
    let computer = Computer {
        manages: true,
        disks: 2,
        stick: false,
        usb: true,
        card: Card::All,
        code: "K7PQ".into(),
    };
    assert_eq!(
        Computer::decode(&computer.encode().unwrap()),
        Ok(computer.clone())
    );
    assert_eq!(
        Disk::decode(&computer.encode().unwrap()),
        Err(DecodeError::Operation)
    );
    let mut disk = windows();
    assert_eq!(Disk::decode(&disk.encode().unwrap()), Ok(disk.clone()));
    // As many as there can be, with the longest names that the installer sends.
    disk.parts = (0..PARTS_MAX as u32)
        .map(|n| part(n, (1, 2), Use::Other, "BitLocker", &"n".repeat(44)))
        .collect();
    disk.free = vec![(1, 2); PARTS_MAX + 1];
    assert_eq!(Disk::decode(&disk.encode().unwrap()), Ok(disk));
    let secrets = Secrets {
        words: Zeroizing::new("abandon ".repeat(24).trim().into()),
        password: Zeroizing::new("five words".into()),
    };
    assert_eq!(Secrets::decode(&secrets.encode().unwrap()), Ok(secrets));
    for refusal in Refusal::ALL {
        assert_eq!(Refusal::decode(&refusal.encode().unwrap()), Ok(*refusal));
    }
    for phase in Phase::ALL {
        let state = State {
            only_disk: true,
            phase: *phase,
            percent: 40,
            why: "å".repeat(200),
        };
        let read = State::decode(&state.encode().unwrap()).unwrap();
        // Cut between two characters.
        assert_eq!((read.phase, read.why.len()), (*phase, 254));
    }
}

fn shown(plan: &Plan) -> Vec<(String, u64)> {
    let items = plan.items().into_iter().map(|item| {
        let name = match &item.part {
            None => "free".into(),
            Some((part, _)) if part.name.is_empty() => part.number.to_string(),
            Some((part, _)) => part.name.clone(),
        };
        (name, plan.disk.bytes(item.area) / MIB)
    });
    items.collect()
}

#[test]
fn toren_and_a_shared_partition_beside_windows() {
    let mut plan = Plan::new(windows());
    assert!(!plan.changed());
    let space = plan.largest().unwrap();
    plan.place(space, Some(30 * GIB)).unwrap();
    let rest = plan.largest().unwrap();
    plan.create(rest, Some(20 * GIB), Format::ExFat, "Shared")
        .unwrap();
    let names: Vec<_> = shown(&plan);
    assert_eq!(names[3], ("Toren".into(), 30 * 1024));
    assert_eq!(names[4], ("Shared".into(), 20 * 1024));
    assert_eq!(names[5], ("free".into(), 9 * 1024 - 1));
    assert!(!plan.erases());
    assert_eq!(plan.order().len(), 1);
    // Toren is moved and gets all of what is free then.
    let toren = plan.toren().unwrap();
    plan.delete(toren).unwrap();
    assert_eq!(shown(&plan)[3], ("free".into(), 30 * 1024));
    assert_eq!(plan.toren(), None);
    let space = plan.largest().unwrap();
    plan.place(space, None).unwrap();
    assert_eq!(plan.toren(), Some(toren));
}

#[test]
fn what_goes_makes_room() {
    let mut plan = Plan::new(windows());
    plan.format(mib(40 * 1024, 41 * 1024), Format::Fat32, "OLD")
        .unwrap();
    assert!(plan.erases());
    assert_eq!(
        plan.items()[2].part.as_ref().unwrap().1,
        Fate::Formatted(Format::Fat32)
    );
    // Deleted instead: then it is not formatted first.
    plan.delete(mib(40 * 1024, 41 * 1024)).unwrap();
    assert_eq!(plan.order(), [Change::Delete(5)]);
    assert_eq!(plan.largest(), Some(mib(40 * 1024, 100 * 1024 - 1)));
    assert_eq!(plan.delete(mib(40 * 1024, 41 * 1024)), Err(Refused::Item));
    plan.delete(mib(101, 40 * 1024)).unwrap();
    assert_eq!(plan.largest(), Some(mib(101, 100 * 1024 - 1)));
    assert_eq!(plan.removed().count(), 2);
    plan.undo_all();
    assert_eq!(plan.items().len(), 4);
    plan.empty().unwrap();
    assert_eq!(plan.order(), [Change::Empty]);
    assert_eq!(plan.removed().count(), 3);
    assert_eq!(plan.items().len(), 1);
    assert_eq!(plan.largest(), Some(mib(1, 100 * 1024 - 1)));
}

/// A space beside one that is kept does not grow over it.
#[test]
fn a_small_partition_between_two_spaces_stays() {
    let mut disk = windows();
    // 512 KiB, less than what alignment can lose.
    let small = (50 * 1024 * M, 50 * 1024 * M + 1023);
    disk.parts.push(part(6, small, Use::Other, "", "tiny"));
    disk.partitions = 4;
    disk.free = vec![
        mib(41 * 1024, 50 * 1024),
        mib(50 * 1024 + 1, 100 * 1024 - 1),
    ];
    let mut plan = Plan::new(disk);
    assert_eq!(plan.largest(), Some(mib(50 * 1024 + 1, 100 * 1024 - 1)));
    plan.delete(small).unwrap();
    assert_eq!(plan.largest(), Some(mib(41 * 1024, 100 * 1024 - 1)));
}

#[test]
fn what_cannot_be_done_is_refused() {
    let mut plan = Plan::new(windows());
    let space = plan.largest().unwrap();
    let (first, _) = space;
    assert_eq!(plan.place((first, first + M - 1), None), Err(Refused::Item));
    assert_eq!(
        plan.place(space, Some(TOREN_MIN - MIB)),
        Err(Refused::Small)
    );
    let small = plan.create(space, Some(DATA_MIN - 1), Format::ExFat, "");
    assert_eq!(small, Err(Refused::Small));
    assert_eq!(
        plan.create(space, Some(0), Format::ExFat, ""),
        Err(Refused::Small)
    );
    // The start partition is not for ordinary files.
    assert_eq!(
        plan.format(mib(1, 101), Format::ExFat, ""),
        Err(Refused::Item)
    );
    // More than there is becomes all of it.
    plan.place(space, Some(1 << 50)).unwrap();
    assert_eq!(plan.toren(), Some(space));

    let mut disk = windows();
    disk.editable = false;
    let mut plan = Plan::new(disk);
    assert_eq!(plan.place(space, None), Err(Refused::Table));
    assert_eq!(plan.delete(mib(1, 101)), Err(Refused::Table));
    plan.empty().unwrap();
    assert_eq!(plan.place(plan.largest().unwrap(), None), Ok(()));

    let mut plan = Plan::new(windows());
    let mut made = 0;
    while let Some(space) = plan.largest() {
        match plan.create(space, Some(GIB), Format::Linux, "") {
            Ok(_) => made += 1,
            Err(why) => {
                assert_eq!(why, Refused::Many);
                break;
            }
        }
    }
    assert_eq!((made, plan.order().len()), (CHANGES_MAX, CHANGES_MAX));
}

#[test]
fn what_toren_runs_from_stays() {
    let mut disk = windows();
    disk.parts[1].runs = true;
    let area = disk.parts[1].area;
    let mut plan = Plan::asked(disk);
    assert!(plan.runs());
    assert_eq!(plan.empty(), Err(Refused::Runs));
    assert_eq!(plan.delete(area), Err(Refused::Runs));
    assert_eq!(plan.format(area, Format::ExFat, ""), Err(Refused::Runs));
    assert!(plan.order().is_empty());
}

/// The person allows each change on a line of its own, so there are only as many as there are lines.
#[test]
fn an_order_that_is_asked_for_is_short() {
    let mut plan = Plan::asked(windows());
    for start_over in [false, true] {
        plan.undo_all();
        if start_over {
            plan.empty().unwrap();
        }
        while let Some(space) = plan.largest() {
            if plan.create(space, Some(GIB), Format::Linux, "").is_err() {
                break;
            }
        }
        assert_eq!(plan.order().len(), ASKED_MAX);
    }
}

#[test]
fn one_swap_partition_where_there_can_be_one() {
    let mut plan = Plan::new(windows());
    let space = plan.largest().unwrap();
    assert!(plan.may_swap());
    assert_eq!(
        plan.format(windows().parts[2].area, Format::Swap, ""),
        Err(Refused::Item)
    );
    let area = plan.create(space, Some(4 * GIB), Format::Swap, "").unwrap();
    assert_eq!((area.0, windows().bytes(area)), (space.0, 4 * GIB));
    let items = plan.items();
    let made = items.iter().find(|item| item.area == area).unwrap();
    assert_eq!(made.part.as_ref().unwrap().0.usage, Use::Swap);
    let rest = plan.largest().unwrap();
    assert!(!plan.may_swap());
    assert_eq!(
        plan.create(rest, None, Format::Swap, ""),
        Err(Refused::Item)
    );
    plan.delete(area).unwrap();
    assert!(plan.may_swap());
    // The disk has one, or Toren does not run from it.
    let mut plan = Plan::new(Disk {
        swap: 0,
        ..windows()
    });
    assert!(!plan.may_swap());
    assert_eq!(
        plan.create(space, None, Format::Swap, ""),
        Err(Refused::Item)
    );
}
