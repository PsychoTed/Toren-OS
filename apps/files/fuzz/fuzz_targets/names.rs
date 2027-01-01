// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files with names, sizes and times that somebody else chose, and a user who does anything: no key, click, name or
//! failing file service may stop the app, and no name may hide a character from the user.
#![no_main]
#![forbid(unsafe_code)]

extern crate alloc;

#[path = "../../src/desk.rs"]
mod desk;
#[path = "../../src/files.rs"]
mod files;
#[path = "../../src/format.rs"]
mod format;
#[path = "../../src/icons.rs"]
mod icons;
#[path = "../../src/view.rs"]
mod view;
#[path = "../../src/work.rs"]
mod work;

#[allow(dead_code)]
mod ids {
    include!(concat!(env!("OUT_DIR"), "/ids.rs"));
}

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use std::sync::Mutex;
use std::time::Duration;
use toren_gui::app::{
    Button, EntryKind, Environment, FileError, Home, HomeAccess, HomeEntry, Layout, Palette,
    Pointer, SemanticRole, SystemLock, SystemSaved, TrashEntry, Ui, visible,
};
use toren_gui::{Size, WindowState};

const TRANSLATIONS: [(&str, &str); 2] = [
    ("en", include_str!("../../i18n/en.ftl")),
    ("sv", include_str!("../../i18n/sv.ftl")),
];
/// Enough for what can go wrong, and quick to paint.
const SIZE: Size = Size {
    width: 640,
    height: 360,
};
/// Of the app's timers, which its work on many files goes by.
const TICKS: usize = 8;

#[derive(Arbitrary, Debug)]
struct Entry {
    name: Vec<u8>,
    text: Option<String>,
    kind: u8,
    size: u64,
    time: u64,
}

#[derive(Arbitrary, Debug)]
enum Step {
    /// A key with nothing, Shift, Ctrl or Alt held.
    Key(u8, bool, u8),
    Click(u16, u16, bool),
    Wheel(i8),
    /// Let the timers run.
    Wait,
    /// Slow, so only when asked for.
    Paint,
}

#[derive(Arbitrary, Debug)]
struct Input {
    swedish: bool,
    /// Files is the desktop itself.
    desktop: bool,
    entries: Vec<Entry>,
    /// What the file service answers to changes, one after the other.
    answers: Vec<u8>,
    /// What a shortcut holds after its first bytes.
    shortcut: Vec<u8>,
    steps: Vec<Step>,
}

struct State {
    entries: Vec<HomeEntry>,
    answers: Vec<u8>,
    trash: Vec<TrashEntry>,
    lock: SystemLock,
    shortcut: Vec<u8>,
}

impl State {
    /// Whether the next change works.
    fn next(&mut self) -> Result<(), FileError> {
        match self.answers.pop() {
            Some(1) => Err(FileError::NotFound),
            Some(2) => Err(FileError::Revoked),
            Some(3) => Err(FileError::NoSpace),
            Some(4) => Err(FileError::Exists),
            Some(5) => Err(FileError::NotEmpty),
            Some(6) => Err(FileError::WrongKind),
            Some(7) => Err(FileError::Busy),
            Some(8) => Err(FileError::SystemLocked),
            _ => Ok(()),
        }
    }
}

/// The same entries in the home and in each folder of it, and nothing below those.
struct Disk(Mutex<State>);

fn leaf(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or_default()
}

impl Disk {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }
}

impl HomeAccess for Disk {
    fn writable(&self) -> bool {
        true
    }

    fn list(&self, folder: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        match folder.contains(&b'/') {
            true => Ok(Vec::new()),
            false => Ok(self.state().entries.clone()),
        }
    }

    fn make_folder(&self, path: &[u8]) -> Result<(), FileError> {
        let mut state = self.state();
        state.next()?;
        state.entries.push(HomeEntry {
            name: leaf(path).to_vec(),
            kind: EntryKind::Folder,
            size: 0,
            modified_ns: 1,
        });
        Ok(())
    }

    fn make_file(&self, path: &[u8], _: &[u8]) -> Result<(), FileError> {
        let mut state = self.state();
        state.next()?;
        state.entries.push(HomeEntry {
            name: leaf(path).to_vec(),
            kind: EntryKind::File,
            size: 0,
            modified_ns: 1,
        });
        Ok(())
    }

    fn read_file(&self, _: &[u8], max: usize) -> Result<Vec<u8>, FileError> {
        let mut file = toren_gui_proto::shortcut::MAGIC.to_vec();
        file.extend(&self.state().shortcut);
        file.truncate(max);
        Ok(file)
    }

    fn remove(&self, path: &[u8]) -> Result<(), FileError> {
        let mut state = self.state();
        state.next()?;
        state.entries.retain(|entry| entry.name != leaf(path));
        Ok(())
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> Result<(), FileError> {
        let mut state = self.state();
        state.next()?;
        for entry in &mut state.entries {
            if entry.name == leaf(from) {
                entry.name = leaf(to).to_vec();
            }
        }
        Ok(())
    }

    fn copy(&self, _: &[u8], _: &[u8], offset: u64) -> Result<(u64, u64), FileError> {
        self.state().next()?;
        Ok((offset.saturating_add(5).min(12), 12))
    }

    fn trash(&self, path: &[u8]) -> Result<(), FileError> {
        let mut state = self.state();
        state.next()?;
        let id = state.trash.len() as u64 + 1;
        state.entries.retain(|entry| entry.name != leaf(path));
        state.trash.push(TrashEntry {
            id,
            from: path.to_vec(),
            kind: EntryKind::File,
            size: id,
            removed_ns: u64::MAX,
        });
        Ok(())
    }

    fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        Ok(self.state().trash.clone())
    }

    fn restore(&self, id: u64, _: &[u8]) -> Result<(), FileError> {
        self.purge(id).map(drop)
    }

    fn purge(&self, id: u64) -> Result<bool, FileError> {
        let mut state = self.state();
        state.next()?;
        state.trash.retain(|entry| entry.id != id);
        Ok(true)
    }

    fn system(&self, ask: bool) -> Result<SystemLock, FileError> {
        let mut state = self.state();
        if ask {
            state.lock = SystemLock::Unlocked(600);
        }
        Ok(state.lock)
    }

    fn lock_system(&self) -> Result<(), FileError> {
        self.state().lock = SystemLock::Locked;
        Ok(())
    }

    fn system_changes(&self) -> Result<Vec<(Vec<u8>, bool)>, FileError> {
        let state = self.state();
        let name = |entry: &HomeEntry| (entry.name.clone(), entry.size % 2 == 0);
        Ok(state.entries.iter().map(name).collect())
    }

    fn system_saved(&self) -> Result<SystemSaved, FileError> {
        let state = self.state();
        let saved = |entry: &HomeEntry| (entry.size, entry.modified_ns);
        Ok(SystemSaved {
            skipped: state.entries.len() % 2 == 1,
            states: state.entries.iter().map(saved).collect(),
        })
    }
}

/// The names that the file service can hold: one each, without `/`.
fn entries(from: Vec<Entry>) -> Vec<HomeEntry> {
    let mut entries: Vec<HomeEntry> = Vec::new();
    for entry in from.into_iter().take(12) {
        let mut name = entry.text.map_or(entry.name, String::into_bytes);
        name.retain(|&b| b != b'/' && b != 0);
        name.truncate(240);
        if entry.kind & 0x80 != 0 {
            name.extend(toren_gui_proto::shortcut::ENDING.as_bytes());
        }
        if name.is_empty() || entries.iter().any(|other| other.name == name) {
            continue;
        }
        entries.push(HomeEntry {
            name,
            kind: match entry.kind % 3 {
                0 => EntryKind::Folder,
                1 => EntryKind::File,
                _ => EntryKind::Link,
            },
            size: entry.size,
            modified_ns: entry.time,
        });
    }
    entries
}

fuzz_target!(|input: Input| {
    let environment = Environment {
        language: if input.swedish { "sv" } else { "en" },
        translations: &TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let mut ui = Ui::new(files::Files::default(), environment, SIZE).unwrap();
    if input.desktop {
        ui.set_window_state(WindowState::Desktop);
    }
    ui.set_data_ready(false);
    assert!(ui.take_pick().unwrap().home);
    let state = State {
        entries: entries(input.entries),
        answers: input.answers,
        trash: Vec::new(),
        lock: SystemLock::Locked,
        shortcut: input.shortcut,
    };
    let home = Home::new(Disk(Mutex::new(state)));
    ui.set_home_opened(Ok(home.clone()));
    let mut now = Duration::ZERO;
    ui.tick(now);
    let mut frame = vec![[0; 4]; SIZE.width * SIZE.height];
    for step in input.steps.into_iter().take(24) {
        now += Duration::from_millis(100);
        ui.tick(now);
        match step {
            Step::Key(code, extended, held) => {
                let code = u16::from(code) | u16::from(extended) << 8;
                let held = [None, Some(0x2a), Some(0x1d), Some(0x38)][usize::from(held % 4)];
                held.into_iter().for_each(|held| ui.key(held, true));
                ui.key(code, true);
                ui.key(code, false);
                held.into_iter().for_each(|held| ui.key(held, false));
            }
            Step::Click(x, y, secondary) => {
                let (x, y) = (
                    i32::from(x) % SIZE.width as i32,
                    i32::from(y) % SIZE.height as i32,
                );
                let button = match secondary {
                    true => Button::Secondary,
                    false => Button::Primary,
                };
                ui.pointer(x, y, Pointer::Motion);
                ui.pointer(x, y, Pointer::Press(button));
                ui.pointer(x, y, Pointer::Release(button));
            }
            Step::Wheel(steps) => ui.pointer(400, 200, Pointer::Wheel(steps.into())),
            Step::Wait => {
                for _ in 0..TICKS {
                    let Some(next) = ui.next_timer() else { break };
                    now = now.max(next);
                    ui.tick(now);
                }
            }
            Step::Paint => drop(ui.repaint(&mut frame)),
        }
        // The system's folder has the same entries.
        if let Some(pick) = ui.take_pick() {
            match pick.in_app {
                true => ui.set_opened_in_app(Ok(())),
                false => ui.set_home_opened(Ok(home.clone())),
            }
        }
        for node in ui.semantics() {
            if node.role == SemanticRole::ListItem {
                assert_eq!(visible(&node.name), node.name, "a hidden character");
            }
        }
    }
});
