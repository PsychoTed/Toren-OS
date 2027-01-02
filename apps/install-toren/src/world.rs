// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window without a screen, with an installer of the test's own, for the tests here and in `apps/disks`.
//! `INSTALL_PICTURES=<folder>` leaves a picture of every page there (PPM), to look at.

use crate::setup::{Answer, Job, Setup, System};
use crate::wifi;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::time::Duration;
use std::format;
use toren_gui::Size;
use toren_gui::app::{Button, Environment, Layout, Palette, Pointer, SemanticRole, Ui};
use toren_settings::{Keymap, Language, logs};
use toren_setup::{
    Card, Computer, Disk, Order, Part, Phase, Range, Refusal, Request, Room, Secrets, State, Use,
};
use zeroize::Zeroizing;

pub const LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];
pub const SIZE: Size = Size {
    width: 860,
    height: 640,
};
pub const ENTER: u16 = 0x1c;
/// Sectors of 512 bytes in a MiB, and MiB in a GiB.
pub const M: u64 = 2048;
pub const G: u64 = 1024;

pub fn mib(from: u64, to: u64) -> Range {
    (from * M, to * M - 1)
}

pub fn part(number: u32, area: Range, usage: Use, system: &str, name: &str) -> Part {
    Part {
        number,
        area,
        usage,
        system: system.into(),
        name: name.into(),
        runs: false,
    }
}

/// 100 GiB: a start partition, 40 GiB of Windows, 1 GiB of data, and the rest free.
pub fn windows() -> Disk {
    let end = 100 * G - 1;
    Disk {
        model: "Example 990 PRO 100GB".into(),
        driver: "nvme".into(),
        sectors: 100 * G * M,
        sector_size: 512,
        room: Room::Free,
        editable: true,
        windows: true,
        table: 0x1234_5678,
        partitions: 3,
        parts: [
            part(1, mib(1, 101), Use::Start, "FAT", ""),
            part(2, mib(101, 40 * G), Use::Data, "NTFS", "Windows"),
            part(3, mib(40 * G, 41 * G), Use::Data, "NTFS", "Bilder"),
        ]
        .into(),
        free: [mib(41 * G, end)].into(),
        whole: mib(1, end),
        swap: 0,
    }
}

pub fn blank() -> Disk {
    Disk {
        model: "Example HDD 8 GB".into(),
        driver: "ahci".into(),
        sectors: 8 * G * M,
        sector_size: 512,
        room: Room::Empty,
        whole: mib(1, 8 * G - 1),
        ..Disk::default()
    }
}

pub struct Inside {
    pub language: &'static str,
    pub keyboard: Layout,
    pub computer: Computer,
    pub disks: Vec<Disk>,
    pub refusal: Refusal,
    pub state: State,
    pub job: Option<Job>,
    pub order: Option<Order>,
    pub finish: Option<(u8, String)>,
    pub settings: Vec<logs::Request>,
    /// The installer answers nothing any more.
    pub is_gone: bool,
    pub can_restart: bool,
    /// Whether the driver VM answers, and what it says.
    pub has_guest: bool,
    pub status: u8,
    pub about: Vec<u8>,
    /// What the kernel says about the devices.
    pub devices: Vec<u8>,
}

/// A device as the kernel tells about it, with what its driver does.
pub fn function(vendor: u16, product: u16, class: u32, driver: u8) -> Vec<u8> {
    let mut record = [&[2, 0, 72, 0, 0, 0, 0, 0][..], &[0; 64]].concat();
    record[15] = driver;
    record[16..18].copy_from_slice(&vendor.to_le_bytes());
    record[18..20].copy_from_slice(&product.to_le_bytes());
    record[20..24].copy_from_slice(&class.to_le_bytes());
    record
}

#[derive(Clone)]
pub struct World(pub Rc<RefCell<Inside>>);

impl System for World {
    fn start(&mut self, job: Job) {
        let before = self.0.borrow_mut().job.replace(job);
        assert!(before.is_none(), "one job at a time");
    }

    fn answer(&mut self) -> Option<Answer> {
        let mut inside = self.0.borrow_mut();
        let job = inside.job.take()?;
        if inside.is_gone {
            return Some(Answer::None);
        }
        Some(match job {
            Job::Installer(Request::Computer) => Answer::Computer(inside.computer.clone()),
            Job::Installer(Request::Disk(at)) => match inside.disks.get(usize::from(at)) {
                Some(disk) => Answer::Disk(disk.clone()),
                None => Answer::None,
            },
            Job::Installer(Request::Secrets) => Answer::Secrets(Secrets {
                words: Zeroizing::new(
                    "abandon ability able about above absent absorb abstract absurd abuse access accident \
                     account accuse achieve acid acoustic acquire across act action actor actress actual"
                        .into(),
                ),
                password: Zeroizing::new("walnut-orbit-candle-river-stage".into()),
            }),
            Job::Installer(Request::Start(order)) => {
                inside.order = Some(order);
                Answer::Begun(inside.refusal)
            }
            Job::Installer(Request::Finish { disk, code }) => {
                inside.finish = Some((disk, code));
                Answer::Begun(inside.refusal)
            }
            Job::Installer(Request::Cancel) => {
                inside.state.phase = Phase::Waits;
                Answer::State(inside.state.clone())
            }
            Job::Installer(Request::Restart) => Answer::Restarts(inside.can_restart),
            Job::Installer(Request::State) => Answer::State(inside.state.clone()),
            Job::Wifi(op, payload) => {
                if op == wifi::JOIN {
                    // One that takes any password but this one.
                    let is_right = !payload.ends_with(b"wrong guess");
                    inside.status = if is_right { wifi::JOINED } else { wifi::WRONG_PASSWORD };
                    inside.about = if is_right { wifi::name(&payload).into() } else { Vec::new() };
                }
                Answer::Wifi(inside.has_guest.then(|| match op {
                    wifi::STATE => [&[inside.status][..], &inside.about].concat(),
                    wifi::NEARBY => b"\x03\x04home\x01\x50\x04cafe\x00\x30\x04work\x02\x05".to_vec(),
                    _ => Vec::new(),
                }))
            }
            Job::Setting(request) => {
                match request {
                    logs::Request::Language(Language::Swedish) => inside.language = "sv",
                    logs::Request::Keymap(Keymap::Swedish) => inside.keyboard = Layout::Swedish,
                    _ => {}
                }
                inside.settings.push(request);
                Answer::Setting(true)
            }
        })
    }

    fn language(&self) -> &'static str {
        self.0.borrow().language
    }

    fn keyboard(&self) -> Layout {
        self.0.borrow().keyboard
    }

    fn devices(&self) -> Vec<u8> {
        self.0.borrow().devices.clone()
    }

    fn numbers(&self) -> [u8; 4] {
        [0, 5, 9, 200]
    }
}

pub struct Test {
    pub ui: Ui<Setup<World>>,
    pub world: World,
    pub time: Duration,
    pub language: &'static str,
}

impl Test {
    pub fn new(language: &'static str, disks: Vec<Disk>) -> Self {
        Self::with(language, disks, State::default(), Card::Shielded)
    }

    pub fn with(language: &'static str, disks: Vec<Disk>, state: State, card: Card) -> Self {
        let computer = Computer {
            disks: disks.len() as u8,
            card,
            code: "K7PQ".into(),
            ..Computer::default()
        };
        Self::on(language, disks, state, computer)
    }

    pub fn on(language: &'static str, disks: Vec<Disk>, state: State, computer: Computer) -> Self {
        let world = World(Rc::new(RefCell::new(Inside {
            language,
            keyboard: Layout::Us,
            computer,
            disks,
            refusal: Refusal::None,
            state,
            job: None,
            order: None,
            finish: None,
            settings: Vec::new(),
            is_gone: false,
            can_restart: true,
            has_guest: true,
            status: wifi::IDLE,
            about: Vec::new(),
            devices: [
                function(0x8086, 0xa0ed, 0x0c_0330, 3),
                function(0x8086, 0x3e9b, 0x03_0000, 2),
                function(0x10de, 0x1f11, 0x03_0000, 15),
                function(0x10de, 0x10f9, 0x04_0300, 0),
                function(0x8086, 0xa170, 0x04_0300, 1),
                function(0x8086, 0x2723, 0x02_8000, 14),
                function(0x10ec, 0x8168, 0x02_0000, 3),
                function(0x144d, 0xa808, 0x01_0802, 4),
            ]
            .concat(),
        })));
        let environment = Environment {
            language,
            translations: &crate::TRANSLATIONS,
            keyboard: Layout::Us,
            palette: Palette::NIGHT,
            fonts: Vec::new(),
        };
        let ui = Ui::new(Setup::new(world.clone()), environment, SIZE).unwrap();
        let mut test = Self {
            ui,
            world,
            time: Duration::ZERO,
            language,
        };
        test.wait();
        test
    }

    /// Long enough for some questions to the installer.
    pub fn wait(&mut self) {
        for _ in 0..20 {
            self.time += Duration::from_millis(70);
            self.ui.tick(self.time);
        }
    }

    pub fn click(&mut self, name: &str) {
        let nodes = self.ui.semantics();
        let presses = |role| {
            matches!(
                role,
                SemanticRole::Button | SemanticRole::CheckBox | SemanticRole::ListItem
            )
        };
        let node = nodes
            .iter()
            .find(|n| presses(n.role) && n.name.starts_with(name));
        let all = || nodes.iter().map(|n| &n.name).collect::<Vec<_>>();
        let bounds = node
            .unwrap_or_else(|| panic!("no {name:?} in {:?}", all()))
            .bounds;
        let (x, y) = bounds.center();
        self.ui.pointer(x, y, Pointer::Press(Button::Primary));
        self.ui.pointer(x, y, Pointer::Release(Button::Primary));
        self.wait();
    }

    /// From the first page, past the network and the devices.
    pub fn go_to_the_disks(&mut self) {
        (0..3).for_each(|_| self.click("Next"));
    }

    pub fn press(&mut self, key: u16) {
        self.ui.key(key, true);
        self.ui.key(key, false);
    }

    pub fn write(&mut self, text: &str) {
        const ROWS: [(&str, u16); 4] = [
            ("1234567890", 0x02),
            ("qwertyuiop", 0x10),
            ("asdfghjkl", 0x1e),
            ("zxcvbnm", 0x2c),
        ];
        for letter in text.chars() {
            let mut rows = ROWS.iter();
            let key = rows.find_map(|(row, first)| Some(first + row.find(letter)? as u16));
            self.press(if letter == ' ' { 0x39 } else { key.unwrap() });
        }
    }

    pub fn has(&self, part: &str) -> bool {
        self.ui.semantics().iter().any(|n| n.name.contains(part))
    }

    pub fn status(&self) -> String {
        let nodes = self.ui.semantics();
        let status = nodes.into_iter().find(|n| n.role == SemanticRole::Status);
        status.expect("a status line").name
    }

    pub fn rows(&self) -> Vec<String> {
        let nodes = self.ui.semantics().into_iter();
        let rows = nodes.filter(|n| n.role == SemanticRole::ListItem);
        rows.map(|n| n.name).collect()
    }

    /// Everything stays inside the window, also when it is as small as it can be.
    pub fn fits(&mut self, page: &str) {
        const LEAST: Size = Size {
            width: 780,
            height: 600,
        };
        self.ui.resize(LEAST);
        self.fits_in(LEAST, page);
        self.ui.resize(SIZE);
        self.fits_in(SIZE, page);
        self.draw(page);
    }

    pub fn fits_in(&self, size: Size, page: &str) {
        let nodes = self.ui.semantics();
        for node in &nodes {
            let b = node.bounds;
            assert!(
                b.x + b.width <= size.width as u32 && b.y + b.height <= size.height as u32,
                "{} {page}: {node:?}",
                self.language
            );
            assert!(
                !matches!(node.role, SemanticRole::List) || b.height >= 56,
                "{} {page}: {node:?}",
                self.language
            );
        }
    }

    pub fn draw(&mut self, page: &str) {
        let Ok(folder) = std::env::var("INSTALL_PICTURES") else {
            return;
        };
        let mut pixels = std::vec![[0u8; 4]; SIZE.width * SIZE.height];
        self.ui.paint(&mut pixels);
        let mut file = format!("P6 {} {} 255\n", SIZE.width, SIZE.height).into_bytes();
        file.extend(pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]));
        std::fs::write(format!("{folder}/{}-{page}.ppm", self.language), file).unwrap();
    }

    pub fn order(&self) -> Order {
        self.world.0.borrow().order.clone().expect("an order")
    }
}
