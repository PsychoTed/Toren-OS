// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with a kernel of the test's own and the real Fluent files.

use crate::entries::{Logs, Origin, What};
use crate::viewer::{PERIOD, Source, Viewer};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use libtoren::sysinfo::kind;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};

const SIZE: Size = Size {
    width: 960,
    height: 600,
};

enum Field {
    Number(u16, u64),
    Address(u16, u64),
    Text(u16, &'static str),
}
use Field::{Address, Number, Text};

/// Number, milliseconds, process, program, text.
type Line = (u64, u64, u32, &'static str, String);

#[derive(Default)]
struct World {
    /// Number, severity, milliseconds, whom it is about, fields.
    events: Vec<(u32, u16, u64, u32, Vec<Field>)>,
    system: Vec<Line>,
    hardware: Vec<Line>,
    hardware_off: bool,
    dropped: u64,
    /// Lines in one answer; 0 is all.
    most: usize,
    denied: bool,
    started: Option<u64>,
}

fn record(out: &mut Vec<u8>, tag: u16, payload: &[u8]) {
    let size = payload.len().next_multiple_of(8);
    out.extend(tag.to_le_bytes());
    out.extend((size as u16 + 8).to_le_bytes());
    out.extend([0; 4]);
    out.extend(payload);
    out.resize(out.len() + size - payload.len(), 0);
}

fn text(name: &str, width: usize) -> Vec<u8> {
    let mut field = name.as_bytes().to_vec();
    field.resize(width, 0);
    field
}

fn sum(values: &[u64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

impl World {
    fn events(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, severity, ms, about, fields) in &self.events {
            let mut payload = id.to_le_bytes().to_vec();
            payload.extend(severity.to_le_bytes());
            payload.extend((fields.len() as u16).to_le_bytes());
            payload.extend(ms.to_le_bytes());
            payload.extend(0u32.to_le_bytes());
            payload.extend(about.to_le_bytes());
            for field in fields {
                let (key, kind, len) = match field {
                    Number(key, _) => (key, 1u16, 0),
                    Address(key, _) => (key, 2, 0),
                    Text(key, text) => (key, 3, text.len() as u32),
                };
                payload.extend(key.to_le_bytes());
                payload.extend(kind.to_le_bytes());
                payload.extend(len.to_le_bytes());
                match field {
                    Number(_, n) | Address(_, n) => payload.extend(sum(&[*n, 0, 0])),
                    Text(_, value) => payload.extend(text(value, 24)),
                }
            }
            record(&mut out, 2, &payload);
        }
        record(&mut out, 1, &sum(&[self.events.len() as u64, 0]));
        out
    }

    fn lines(&self, lines: &[Line], from: u64, on: bool) -> (Vec<u8>, bool) {
        let wanted: Vec<_> = lines.iter().filter(|line| line.0 >= from).collect();
        let cut = self.most != 0 && wanted.len() > self.most;
        let mut out = Vec::new();
        let most = if cut { self.most } else { wanted.len() };
        for (number, ms, pid, source, line) in &wanted[..most] {
            let mut payload = sum(&[*number, *ms]);
            payload.extend(pid.to_le_bytes());
            payload.extend((line.len() as u32).to_le_bytes());
            payload.extend(text(source, 24));
            payload.extend(line.as_bytes());
            record(&mut out, 2, &payload);
        }
        if !cut {
            let total = lines.last().map_or(0, |line| line.0);
            record(&mut out, 1, &sum(&[total, self.dropped, u64::from(on)]));
        }
        (out, cut)
    }
}

struct Kernel(Rc<RefCell<World>>, Vec<u8>);

impl Source for Kernel {
    fn read(&mut self, kind: u64, from: u64) -> Option<(&[u8], bool)> {
        let world = self.0.borrow();
        if world.denied {
            return None;
        }
        let (answer, cut) = match kind {
            kind::EVENTS => (world.events(), false),
            kind::SYSTEM_LOG => world.lines(&world.system, from, true),
            kind::HARDWARE_LOG => world.lines(&world.hardware, from, !world.hardware_off),
            _ => panic!("the app may not ask for {kind}"),
        };
        self.1 = answer;
        Some((&self.1, cut))
    }

    fn started(&self) -> Option<u64> {
        self.0.borrow().started
    }
}

/// 2026-12-25 08:00:00 UTC.
const START: u64 = 1_798_185_600_000_000_000;

fn world() -> World {
    let line = |number, ms, pid, source, text: &str| (number, ms, pid, source, text.to_string());
    World {
        events: vec![
            (1, 1, 900, 0, vec![Text(1, "0.6.0"), Number(2, 5)]),
            (
                10,
                2,
                61_000,
                1,
                vec![
                    Number(20, 7),
                    Text(23, "ahci-driver"),
                    Number(4, 14),
                    Address(5, 0x4321),
                    Address(6, 0x10),
                    Text(7, "null"),
                ],
            ),
            (
                13,
                2,
                62_000,
                2,
                vec![
                    Number(20, 30),
                    Text(23, "calculator"),
                    Text(15, "main.rs"),
                    Number(16, 1234),
                ],
            ),
            (10, 2, 63_000, 2, vec![Number(20, 31), Text(23, "spawned")]),
            (4, 3, 64_000, 0, vec![Number(8, 4096), Number(9, 0)]),
        ],
        system: vec![
            line(1, 100, 0, "kernel", "Toren starts"),
            line(2, 2000, 7, "ahci-driver", "one disk"),
            line(9, 61_001, 0, "kernel", "Process 7 (ahci-driver) faulted"),
        ],
        hardware: vec![line(1, 1500, 7, "ahci-driver", "port 0: reset")],
        started: Some(START),
        ..World::default()
    }
}

struct Window {
    world: Rc<RefCell<World>>,
    ui: Ui<Viewer<Kernel>>,
    now: Duration,
}

impl Window {
    fn open(world: World, language: &str) -> Self {
        let world = Rc::new(RefCell::new(world));
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let viewer = Viewer::new(Kernel(world.clone(), Vec::new()));
        let mut ui = Ui::new(viewer, environment, SIZE).unwrap();
        ui.tick(Duration::ZERO);
        Self {
            world,
            ui,
            now: Duration::ZERO,
        }
    }

    fn wait(&mut self) {
        self.now += PERIOD;
        self.ui.tick(self.now);
    }

    fn names(&self, role: SemanticRole) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        nodes.filter(|n| n.role == role).map(|n| n.name).collect()
    }

    fn rows(&self) -> Vec<String> {
        self.names(SemanticRole::ListItem)
    }

    fn says(&self, text: &str) -> bool {
        let labels = self.names(SemanticRole::Label);
        labels.iter().any(|label| label.contains(text))
    }

    fn click(&mut self, starts: &str) {
        let nodes = self.ui.semantics();
        let clicks = |role| {
            matches!(
                role,
                SemanticRole::Button | SemanticRole::CheckBox | SemanticRole::ListItem
            )
        };
        let node = nodes
            .iter()
            .find(|n| clicks(n.role) && n.name.starts_with(starts));
        let (x, y) = node.expect(starts).bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }
}

#[test]
fn the_logs_are_one_list_in_the_order_of_time() {
    let mut window = Window::open(world(), "en");
    let rows = window.rows();
    // Five events, four lines, and the place where lines 3 to 8 were.
    assert_eq!(rows.len(), 10, "{rows:?}");
    assert_eq!(rows[0], "08:01:04, Kernel, There was not enough memory.");
    assert!(rows[9].ends_with("Toren starts"), "{rows:?}");
    window.click("Newest first");
    let rows = window.rows();
    assert!(rows[0].ends_with("Toren starts") && rows[1].ends_with("Toren 0.6.0 has started."));
    assert!(rows[2].starts_with("08:00:01, ahci-driver, port 0"));
    assert_eq!(
        rows[5],
        "08:01:01, Kernel, 6 older lines are gone here: the log was full."
    );
}

#[test]
fn crashes_are_apart_by_whom_they_are_about() {
    let mut window = Window::open(world(), "en");
    window.click("Crashes and errors");
    assert_eq!(window.rows().len(), 4, "{:?}", window.rows());
    window.click("System services (1)");
    assert_eq!(
        window.rows(),
        ["08:01:01, ahci-driver, Crashed: it used memory that it does not have."]
    );
    window.click("Programs (2)");
    assert_eq!(
        window.rows(),
        [
            "08:01:03, Program 31, Crashed: the processor stopped it.",
            "08:01:02, calculator, Crashed: it found an error in itself and stopped, at main.rs line 1234.",
        ]
    );
    window.click("Kernel (1)");
    assert_eq!(window.rows().len(), 1);
    window.click("Hardware (0)");
    assert!(window.rows().is_empty() && window.says("have no level"));
    // With everything, the services' lines are there too, and that lines are gone.
    window.click("Everything");
    window.click("System services (3)");
    assert_eq!(window.rows().len(), 3, "{:?}", window.rows());
}

#[test]
fn a_chosen_crash_has_every_field_for_a_bug_report() {
    let mut window = Window::open(world(), "en");
    window.click("08:01:01, ahci-driver");
    assert!(window.says("2026-12-25 08:01:01 (+61.000 s)") && window.says("Process 7"));
    let code = "USER_FAULT pid=7 program=ahci-driver vector=14 rip=0x4321 address=0x10 reason=null";
    assert!(window.says(code), "{:?}", window.names(SemanticRole::Label));
    // Another part of the logs has other rows, so nothing is chosen there.
    window.click("Programs (2)");
    assert!(!window.says("USER_FAULT") && window.says("Choose a line"));
}

#[test]
fn new_entries_wait_until_they_are_asked_for() {
    let mut window = Window::open(world(), "en");
    window.click("08:01:02, calculator");
    let before = window.rows();
    {
        let mut world = window.world.borrow_mut();
        let line = (10, 70_000, 7, "ahci-driver", "back again".to_string());
        world.system.push(line);
        world.events.push((7, 1, 71_000, 0, vec![Text(13, "a.b")]));
    }
    window.wait();
    assert_eq!(window.rows(), before);
    assert!(window.says("PROGRAM_PANICKED"), "still chosen");
    // Only an event can be a crash.
    window.click("Crashes and errors");
    let buttons = window.names(SemanticRole::Button);
    assert!(buttons.iter().any(|name| name == "Show 1 new"));
    window.click("Everything");
    window.click("Show 2 new");
    let rows = window.rows();
    assert!(rows[0].ends_with("The setting a.b was changed.") && rows[1].ends_with("back again"));
    window.wait();
    let buttons = window.names(SemanticRole::Button);
    assert!(buttons.iter().any(|name| name == "Nothing new"));
}

#[test]
fn a_log_that_needs_several_answers_is_read_to_its_end() {
    let mut world = world();
    world.most = 7;
    world.dropped = 2;
    world.hardware = (1..=100)
        .map(|n| (n, 1000 + n, 0, "kernel", format!("step {n}")))
        .collect();
    let world = Rc::new(RefCell::new(world));
    let logs = Logs::read(&mut Kernel(world, Vec::new())).unwrap();
    let hardware = logs.entries.iter().filter(|e| e.origin == Origin::Hardware);
    assert_eq!(hardware.clone().count(), 100);
    assert!(hardware.clone().all(|e| !matches!(e.what, What::Gone(_))));
    assert_eq!((logs.totals.hardware, logs.lost), (100, 4));
}

#[test]
fn without_a_clock_the_time_is_since_the_start() {
    let mut world = world();
    world.started = None;
    world.hardware_off = true;
    let mut window = Window::open(world, "en");
    assert!(window.rows()[0].starts_with("+64.000 s, "));
    window.click("Hardware (1)");
    assert!(window.says("The hardware log is off"));
}

#[test]
fn a_line_cannot_hide_or_turn_its_text() {
    let mut world = world();
    let text = "disk \u{202e}gpj.exe\u{200b}".to_string();
    world.system = vec![(1, 100, 7, "xhci-driver", text)];
    let window = Window::open(world, "en");
    let rows = window.rows();
    assert!(
        !rows
            .iter()
            .any(|row| row.contains(['\u{202e}', '\u{200b}']))
    );
}

#[test]
fn a_newer_kernel_or_none_at_all_is_no_crash() {
    let mut new = world();
    new.events = vec![(99, 2, 10, 9, vec![Number(77, 1), Text(23, "x")])];
    let mut window = Window::open(new, "en");
    window.click("Crashes and errors");
    window.click("08:00:00");
    assert!(window.says("? ?=1 program=x"));

    let mut denied = world();
    denied.denied = true;
    let mut window = Window::open(denied, "en");
    window.wait();
    assert!(window.rows().is_empty() && window.says("The logs cannot be read"));
}

#[test]
fn every_language_formats_its_texts() {
    for (language, _) in crate::TRANSLATIONS {
        let mut window = Window::open(world(), language);
        let mut said = window.rows();
        said.extend(window.names(SemanticRole::Button));
        said.extend(window.names(SemanticRole::Label));
        assert!(
            !said
                .iter()
                .any(|text| text.contains("{$") || text.contains("{ $"))
        );
        let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
        window.ui.paint(&mut pixels);
    }
}
