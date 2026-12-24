// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app in the toolkit without a window, with a kernel of the test's own and the real Fluent files.

use crate::sample::{Kind, Meter, WHOLE};
use crate::usage::{Answers, POINTS, Source, Usage};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};

const SIZE: Size = Size {
    width: 860,
    height: 600,
};
const MB: u64 = 1024 * 1024;

/// A process: number, name (and label, after a colon), Linux, KiB, and its threads (number, milliseconds).
type Process = (u64, &'static str, bool, u64, Vec<(u64, u64)>);

#[derive(Default)]
struct World {
    ns: u64,
    /// Milliseconds that each core was idle.
    idle: Vec<u64>,
    /// Milliseconds of the kernel's one other thread.
    kernel: u64,
    processes: Vec<Process>,
    denied: bool,
    cut: bool,
}

fn record(out: &mut Vec<u8>, tag: u16, payload: &[u8]) {
    assert_eq!(payload.len() % 8, 0);
    out.extend(tag.to_le_bytes());
    out.extend((payload.len() as u16 + 8).to_le_bytes());
    out.extend([0; 4]);
    out.extend(payload);
}

fn text(name: &str, width: usize) -> Vec<u8> {
    let mut field = name.as_bytes().to_vec();
    field.resize(width, 0);
    field
}

impl World {
    fn memory(&self) -> Vec<u8> {
        let mut payload = Vec::new();
        for at in 0..15u64 {
            let value: u64 = match at {
                0 => 1000 * MB,
                1 => 600 * MB,
                10 => 30 * MB,
                _ => 0,
            };
            payload.extend(value.to_le_bytes());
        }
        let mut out = Vec::new();
        record(&mut out, 1, &payload);
        out
    }

    fn answer(&self) -> Vec<u8> {
        let mut out = Vec::new();
        record(&mut out, 1, &[0; 16]);
        for (id, name, linux, kib, threads) in &self.processes {
            let mut payload = Vec::new();
            payload.extend(id.to_le_bytes());
            payload.extend(kib.to_le_bytes());
            payload.extend((threads.len() as u32).to_le_bytes());
            payload.extend(u32::from(*linux).to_le_bytes());
            let (name, label) = name.split_once(':').unwrap_or((name, ""));
            payload.extend(text(name, 32));
            payload.extend(text(label, 32));
            record(&mut out, 2, &payload);
        }
        let mut thread = |id: u64, process: u64, ms: u64, name: &str| {
            let mut payload = Vec::new();
            for value in [id, process, ms, 16, 0] {
                payload.extend(value.to_le_bytes());
            }
            payload.extend(text(name, 32));
            payload.extend(text("ready", 16));
            record(&mut out, 3, &payload);
        };
        for (core, ms) in self.idle.iter().enumerate() {
            thread(core as u64 + 1, 0, *ms, &format!("idle/{core}"));
        }
        thread(100, 0, self.kernel, "reaper");
        for (process, name, .., threads) in &self.processes {
            for (id, ms) in threads {
                thread(*id, *process, *ms, name);
            }
        }
        out
    }
}

/// Two cores; `hog` keeps one busy with two copies, and nobody uses the other.
fn world() -> World {
    World {
        ns: 5_000_000_000,
        idle: vec![4000, 4000],
        kernel: 50,
        processes: vec![
            (3, "shell", false, 2048, vec![(200, 10)]),
            (
                4,
                "spawned:hog",
                true,
                20 * 1024,
                vec![(201, 500), (202, 0)],
            ),
            (5, "spawned:hog", true, 20 * 1024, vec![(203, 0)]),
        ],
        ..World::default()
    }
}

impl World {
    /// `ms` later: core 0 half idle, core 1 idle.
    fn pass(&mut self, ms: u64) {
        self.ns += ms * 1_000_000;
        self.idle[0] += ms / 2;
        self.idle[1] += ms;
        for process in self.processes.iter_mut().filter(|p| p.1.ends_with("hog")) {
            process.4.last_mut().unwrap().1 += ms / 4;
        }
    }
}

struct Kernel {
    world: Rc<RefCell<World>>,
    memory: Vec<u8>,
    processes: Vec<u8>,
}

impl Source for Kernel {
    fn read(&mut self) -> Option<Answers<'_>> {
        let world = self.world.borrow();
        if world.denied {
            return None;
        }
        self.memory = world.memory();
        self.processes = world.answer();
        Some(Answers {
            ns: world.ns,
            memory: &self.memory,
            processes: &self.processes,
            cut: world.cut,
        })
    }
}

struct Window {
    world: Rc<RefCell<World>>,
    ui: Ui<Usage<Kernel>>,
    now: Duration,
}

impl Window {
    fn open(world: World, language: &str) -> Self {
        let world = Rc::new(RefCell::new(world));
        let kernel = Kernel {
            world: world.clone(),
            memory: Vec::new(),
            processes: Vec::new(),
        };
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let mut ui = Ui::new(Usage::new(kernel), environment, SIZE).unwrap();
        ui.tick(Duration::ZERO);
        Self {
            world,
            ui,
            now: Duration::ZERO,
        }
    }

    fn second(&mut self) {
        self.world.borrow_mut().pass(1000);
        self.now += Duration::from_secs(1);
        self.ui.tick(self.now);
    }

    fn names(&self, role: SemanticRole) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        nodes.filter(|n| n.role == role).map(|n| n.name).collect()
    }

    fn click(&mut self, role: SemanticRole, starts: &str) {
        let nodes = self.ui.semantics();
        let node = nodes
            .iter()
            .find(|n| n.role == role && n.name.starts_with(starts));
        let (x, y) = node.expect(starts).bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
    }

    fn rows(&self) -> Vec<String> {
        let first = |name: String| name.split(',').next().unwrap().into();
        self.names(SemanticRole::ListItem)
            .into_iter()
            .map(first)
            .collect()
    }
}

#[test]
fn shares_come_from_the_difference_between_two_readings() {
    let mut world = world();
    let mut meter = Meter::default();
    let first = meter.read(world.ns, &world.memory(), &world.answer());
    assert_eq!(
        (first.cpu, first.cores),
        (0, vec![0, 0]),
        "nothing to compare with"
    );
    assert!(first.programs.iter().all(|p| p.cpu == 0));
    world.pass(1000);
    // Started since the last time.
    world.processes.push((6, "new", false, 4, vec![(300, 100)]));
    let now = meter.read(world.ns, &world.memory(), &world.answer());
    assert_eq!((now.cpu, now.cores.clone()), (250, vec![500, 0]));
    assert_eq!((now.used, now.total), (400 * MB, 1000 * MB));
    assert_eq!((now.processes(), now.threads), (4, 6));
    let hog = now.programs.iter().find(|p| p.name == "hog").unwrap();
    assert_eq!((hog.copies, hog.threads, hog.cpu), (2, 3, 250));
    assert_eq!((hog.memory, hog.kind), (40 * MB, Kind::Linux));
    let new = now.programs.iter().find(|p| p.name == "new").unwrap();
    assert_eq!(new.cpu, 50);
    let kernel = &now.programs[0];
    assert_eq!(
        (kernel.kind, kernel.memory, kernel.threads),
        (Kind::Kernel, 30 * MB, 1)
    );
}

#[test]
fn an_idle_computer_shows_nothing_whenever_the_ticks_come() {
    let mut world = world();
    let mut meter = Meter::default();
    meter.read(world.ns, &world.memory(), &world.answer());
    // 1009 ms hold 100 or 101 ticks of 10 ms.
    for ticks in [100, 101] {
        world.ns += 1_009_000_000;
        world.idle.iter_mut().for_each(|ms| *ms += ticks * 10);
        let now = meter.read(world.ns, &world.memory(), &world.answer());
        assert_eq!((now.cpu, now.cores), (0, vec![0, 0]));
    }
    // Two readings at the same time, and an answer that is no records.
    let again = meter.read(world.ns, &world.memory(), &world.answer());
    assert_eq!(again.cpu, 0);
    let nothing = meter.read(world.ns, &[1; 5], &[255; 64]);
    assert_eq!((nothing.total, nothing.programs.len()), (0, 1));
    assert_eq!(nothing.of_memory(u64::MAX), WHOLE);
}

#[test]
fn the_window_shows_a_new_reading_every_second() {
    let mut window = Window::open(world(), "en");
    window.second();
    let labels = window.names(SemanticRole::Label);
    for text in [
        "25 %",
        "40 %",
        "400 of 1000 MB",
        "2 cores",
        "3",
        "5 threads",
    ] {
        assert!(
            labels.iter().any(|label| label == text),
            "{text}: {labels:?}"
        );
    }
    let graphs = window.names(SemanticRole::Canvas);
    assert!(graphs.contains(&"Core 0: 50 %".into()), "{graphs:?}");
    // The largest use of the processor first.
    assert_eq!(window.rows()[0], "hog");
    window.world.borrow_mut().processes.truncate(1);
    window
        .world
        .borrow_mut()
        .processes
        .push((9, "x", false, 1, vec![(9, 0)]));
    window
        .world
        .borrow_mut()
        .processes
        .push((8, "y", false, 1, vec![(8, 0)]));
    window.second();
    assert!(!window.rows().contains(&"hog".into()), "it has ended");
}

#[test]
fn a_heading_sorts_and_the_selection_stays_with_its_program() {
    let mut window = Window::open(world(), "en");
    window.second();
    window.click(SemanticRole::ListItem, "shell");
    window.click(SemanticRole::Button, "Program");
    assert_eq!(window.rows(), ["Toren's kernel", "hog", "shell"]);
    window.click(SemanticRole::Button, "Program");
    assert_eq!(window.rows(), ["shell", "hog", "Toren's kernel"]);
    window.click(SemanticRole::Button, "Memory");
    assert_eq!(window.rows()[0], "hog");
    let nodes = window.ui.semantics();
    let selected = nodes
        .iter()
        .find(|n| n.role == SemanticRole::ListItem && n.selected);
    assert!(selected.unwrap().name.starts_with("shell"));
    let labels = window.names(SemanticRole::Label);
    assert!(labels.contains(&"Chosen program: 0 %".into()), "{labels:?}");
    // The program ends: no selection, and no line.
    window.world.borrow_mut().processes[0].1 = "other";
    window.second();
    assert!(window.ui.app().chosen().is_none());
}

/// A name that a program was given by another one, or gave itself, does not make it one of Toren's own.
#[test]
fn a_label_is_a_name_of_another_type() {
    let mut world = world();
    let one = |id, name, linux| (id, name, linux, 1, vec![(400 + id, 0)]);
    world.processes.extend([
        one(21, "spawned:shell", false),
        one(22, "spawned:shell", false),
        one(23, "spawned:shell", true),
    ]);
    let mut window = Window::open(world, "en");
    window.second();
    let rows = window.names(SemanticRole::ListItem);
    for (kind, copies) in [("Toren", 1), ("Program", 2), ("Linux", 1)] {
        let is = |row: &&String| {
            row.starts_with(&format!("shell, {kind},")) && row.ends_with(&format!(", {copies}"))
        };
        assert_eq!(rows.iter().filter(is).count(), 1, "{kind}: {rows:?}");
    }
}

/// Without a label, programs that another one started are no copies of each other.
#[test]
fn programs_without_a_name_are_rows_of_their_own() {
    let mut world = world();
    world
        .processes
        .push((21, "spawned", false, 1, vec![(400, 0)]));
    world
        .processes
        .push((1022, "spawned", true, 1, vec![(401, 0)]));
    world
        .processes
        .push((1023, "spawned", true, 1, vec![(402, 0)]));
    let mut window = Window::open(world, "en");
    window.second();
    let rows = window.rows();
    for name in ["Program 21", "Linux program 1022", "Linux program 1023"] {
        assert!(rows.iter().any(|row| row == name), "{rows:?}");
    }
    window.click(SemanticRole::ListItem, "Linux program 1023");
    assert_eq!(window.ui.app().chosen().unwrap().0.number, Some(1023));
}

/// One busy second does not put a program above one that has been busy all the time.
#[test]
fn the_order_is_calm() {
    let mut world = world();
    world.processes[0].4[0].1 = 0;
    let mut window = Window::open(world, "en");
    for _ in 0..5 {
        window.second();
    }
    window.world.borrow_mut().processes[0].4[0].1 += 700;
    window.second();
    assert_eq!(window.rows()[..2], ["hog", "shell"]);
    let rows = window.names(SemanticRole::ListItem);
    assert!(
        rows[1].contains("35 %"),
        "it shows the last second: {rows:?}"
    );
}

#[test]
fn a_graph_holds_one_minute() {
    let mut window = Window::open(world(), "en");
    for _ in 0..POINTS + 5 {
        window.second();
    }
    assert_eq!(window.ui.app().cpu.0.len(), POINTS);
    assert!(window.ui.app().cpu.0.iter().all(|share| *share == 250));
}

#[test]
fn without_the_right_the_window_says_so_and_tries_again() {
    let mut window = Window::open(
        World {
            denied: true,
            ..world()
        },
        "en",
    );
    window.second();
    let labels = window.names(SemanticRole::Label);
    assert!(
        labels.contains(&"The numbers cannot be read".into()),
        "{labels:?}"
    );
    window.world.borrow_mut().denied = false;
    window.world.borrow_mut().cut = true;
    window.second();
    let labels = window.names(SemanticRole::Label);
    assert!(labels.contains(&"There are more programs than can be shown.".into()));
}

/// Every language in the smallest window with 16 cores: nothing outside it, and the table has rows.
#[test]
fn fits_the_smallest_window() {
    for language in ["en", "sv", "de", "fr"] {
        let mut world = world();
        world.idle = vec![0; 16];
        let mut window = Window::open(world, language);
        window.ui.resize(Size {
            width: 640,
            height: 500,
        });
        window.second();
        assert!(window.rows().len() >= 2, "{language}: {:?}", window.rows());
        for node in window.ui.semantics() {
            let bounds = node.bounds;
            assert!(
                bounds.x + bounds.width <= 640 && bounds.y + bounds.height <= 500,
                "{node:?}"
            );
        }
        let mut pixels = vec![[0; 4]; 640 * 500];
        window.ui.paint(&mut pixels);
    }
}

/// Not a check: writes what the window looks like, for somebody who changes how it looks.
#[test]
#[ignore = "writes a picture to $USAGE_PICTURE"]
fn picture() {
    let mut world = world();
    world.idle = vec![0; 8];
    let mut window = Window::open(world, "sv");
    for second in 0..50u64 {
        window.second();
        let mut world = window.world.borrow_mut();
        for (core, idle) in world.idle.iter_mut().enumerate() {
            *idle += (second * 37 + core as u64 * 113) % 400;
        }
    }
    window.second();
    window.click(SemanticRole::ListItem, "hog");
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    window.ui.paint(&mut pixels);
    let mut out = format!("P6 {} {} 255\n", SIZE.width, SIZE.height).into_bytes();
    out.extend(pixels.iter().flat_map(|p| [p[0], p[1], p[2]]));
    std::fs::write(std::env::var("USAGE_PICTURE").unwrap(), out).unwrap();
}
