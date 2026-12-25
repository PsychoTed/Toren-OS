// SPDX-License-Identifier: MIT OR Apache-2.0
//! Files the user picks (ADR-0037 section 7), with the dialog acted out.
#![cfg(feature = "app")]

use std::sync::{Arc, Mutex};
use toren_gui::Size;
use toren_gui::app::*;

#[derive(Clone, Debug)]
enum Msg {
    Open,
    Save,
    Picked(Result<PickedFile, PickError>),
}

#[derive(Default)]
struct Editor {
    text: Vec<u8>,
    failed: Option<PickError>,
    again: bool,
}

impl App for Editor {
    type Message = Msg;
    fn title(&self) -> Text {
        Text::id(MsgId("title"))
    }
    fn view(&self) -> Element<'_, Msg> {
        label(Text::id(MsgId("title")))
    }
    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        match event.text? {
            'o' => Some(Msg::Open),
            's' => Some(Msg::Save),
            _ => None,
        }
    }
    fn update(&mut self, message: Msg) -> Task {
        let label = Text::id(MsgId("filter"));
        match message {
            Msg::Open => return Task::OpenFile(OpenFile::new().filter(label, &["txt"])),
            Msg::Save => return Task::SaveFile(SaveFile::new().suggested_name("a.txt")),
            Msg::Picked(Ok(file)) if self.text.is_empty() => self.text = file.read(8).unwrap(),
            Msg::Picked(Ok(file)) => file.replace(&self.text).unwrap(),
            Msg::Picked(Err(why)) => {
                self.failed = Some(why);
                if self.again {
                    return Task::OpenFile(OpenFile::new().writable());
                }
            }
        }
        Task::None
    }
    fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
        Some(Msg::Picked(result))
    }
}

struct Fake(Arc<Mutex<Vec<u8>>>);
impl FileAccess for Fake {
    fn read(&self, max: usize) -> Result<Vec<u8>, FileError> {
        let bytes = self.0.lock().unwrap().clone();
        (bytes.len() <= max)
            .then_some(bytes)
            .ok_or(FileError::TooLarge)
    }
    fn replace(&self, bytes: &[u8]) -> Result<(), FileError> {
        *self.0.lock().unwrap() = bytes.to_vec();
        Ok(())
    }
}

const O: u16 = 0x18;
const S: u16 = 0x1f;

fn ui(app: Editor) -> Ui<Editor> {
    let environment = Environment {
        language: "sv",
        translations: &[
            ("en", "title = Editor\nfilter = Text files\n"),
            ("sv", "title = Redigerare\nfilter = Textfiler\n"),
        ],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = Size {
        width: 200,
        height: 100,
    };
    Ui::new(app, environment, size).unwrap()
}

#[test]
fn open_then_save_moves_the_bytes_through_the_picked_files() {
    let mut ui = ui(Editor::default());
    assert_eq!(ui.take_pick(), None);
    ui.key(O, true);
    let wanted = ui.take_pick().unwrap();
    assert_eq!((wanted.save, wanted.write), (false, false));
    assert_eq!(
        (wanted.label.as_str(), wanted.extensions),
        ("Textfiler", &["txt"][..])
    );
    assert_eq!(ui.take_pick(), None);
    let source = Arc::new(Mutex::new(b"hello".to_vec()));
    ui.set_file_picked(Ok(PickedFile::new("in.txt", Fake(source.clone()))));
    assert_eq!(ui.app().text, b"hello");
    // The app kept no clone, so the access is gone.
    assert_eq!(Arc::strong_count(&source), 1);

    ui.key(S, true);
    let wanted = ui.take_pick().unwrap();
    assert_eq!((wanted.save, wanted.write), (true, true));
    assert_eq!((wanted.name.as_str(), wanted.label.as_str()), ("a.txt", ""));
    let target = Arc::new(Mutex::new(Vec::new()));
    ui.set_file_picked(Ok(PickedFile::new("a.txt", Fake(target.clone()))));
    assert_eq!(*target.lock().unwrap(), b"hello");
}

#[test]
fn one_pick_at_a_time_and_one_answer_each() {
    let mut ui = ui(Editor::default());
    ui.set_file_picked(Err(PickError::Cancelled));
    assert_eq!(ui.app().failed, None, "nothing was asked");
    ui.key(O, true);
    ui.set_file_picked(Err(PickError::Cancelled));
    assert_eq!(ui.app().failed, None, "the backend has not seen it yet");
    ui.key(S, true);
    assert!(!ui.take_pick().unwrap().save, "the first one stays");
    ui.key(S, true);
    assert_eq!(ui.take_pick(), None, "ignored while one is open");
    ui.set_file_picked(Err(PickError::Cancelled));
    assert_eq!(ui.app().failed, Some(PickError::Cancelled));
}

#[test]
fn an_app_may_ask_again_from_the_answer() {
    let mut ui = ui(Editor {
        again: true,
        ..Editor::default()
    });
    ui.key(O, true);
    ui.take_pick().unwrap();
    ui.set_file_picked(Err(PickError::Busy));
    assert!(ui.take_pick().unwrap().write);
}

/// Asks for the system at `s`, and for the home at any other key.
#[derive(Default)]
struct Browser {
    home: Option<Home>,
    system: Option<Home>,
    refused: Vec<PickError>,
}

#[derive(Clone, Debug)]
enum HomeMsg {
    Ask,
    AskSystem,
    Opened(Result<Home, PickError>),
    SystemOpened(Result<Home, PickError>),
}

impl App for Browser {
    type Message = HomeMsg;
    fn title(&self) -> Text {
        Text::id(MsgId("title"))
    }
    fn view(&self) -> Element<'_, HomeMsg> {
        label(Text::id(MsgId("title")))
    }
    fn key(&self, event: &KeyEvent) -> Option<HomeMsg> {
        Some(match event.key {
            Key::Character('s') => HomeMsg::AskSystem,
            _ => HomeMsg::Ask,
        })
    }
    fn update(&mut self, message: HomeMsg) -> Task {
        match message {
            HomeMsg::Ask => return Task::OpenHome,
            HomeMsg::Opened(Ok(home)) => self.home = Some(home),
            HomeMsg::AskSystem => return Task::OpenSystem,
            HomeMsg::SystemOpened(Ok(system)) => self.system = Some(system),
            HomeMsg::SystemOpened(Err(why)) | HomeMsg::Opened(Err(why)) => self.refused.push(why),
        }
        Task::None
    }
    fn home_opened(&self, result: Result<Home, PickError>) -> Option<HomeMsg> {
        Some(HomeMsg::Opened(result))
    }
    fn system_opened(&self, result: Result<Home, PickError>) -> Option<HomeMsg> {
        Some(HomeMsg::SystemOpened(result))
    }
}

struct Empty;
impl HomeAccess for Empty {
    fn writable(&self) -> bool {
        false
    }
    fn list(&self, _: &[u8]) -> Result<Vec<HomeEntry>, FileError> {
        Ok(Vec::new())
    }
    fn make_folder(&self, _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn remove(&self, _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn rename(&self, _: &[u8], _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn copy(&self, _: &[u8], _: &[u8], _: u64) -> Result<(u64, u64), FileError> {
        Err(FileError::Denied)
    }
    fn trash(&self, _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn list_trash(&self) -> Result<Vec<TrashEntry>, FileError> {
        Err(FileError::Denied)
    }
    fn restore(&self, _: u64, _: &[u8]) -> Result<(), FileError> {
        Err(FileError::Denied)
    }
    fn purge(&self, _: u64) -> Result<bool, FileError> {
        Err(FileError::Denied)
    }
}

#[test]
fn the_home_is_answered_apart_from_files() {
    let environment = Environment {
        language: "en",
        translations: &[("en", "title = Files\n")],
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    let size = Size {
        width: 200,
        height: 100,
    };
    let mut ui = Ui::new(Browser::default(), environment, size).unwrap();
    ui.set_home_opened(Ok(Home::new(Empty)));
    assert!(ui.app().home.is_none(), "nothing was asked");
    ui.key(O, true);
    assert!(ui.take_pick().unwrap().home);
    // A backend that lost its desktop ends any pick the same way.
    ui.set_file_picked(Err(PickError::Unavailable));
    ui.key(S, true);
    let wanted = ui.take_pick().unwrap();
    assert!(wanted.system && !wanted.home && !wanted.write);
    // A file is no folder.
    ui.set_file_picked(Ok(PickedFile::new("a", Fake(Arc::default()))));
    assert_eq!(
        ui.app().refused,
        [PickError::Unavailable, PickError::Failed]
    );
    ui.key(O, true);
    ui.take_pick().unwrap();
    ui.set_home_opened(Ok(Home::new(Empty)));
    let home = ui.app().home.as_ref().unwrap();
    assert!(!home.writable());
    assert_eq!(home.list(b""), Ok(Vec::new()));
    assert!(ui.app().system.is_none());
    ui.key(S, true);
    ui.take_pick().unwrap();
    ui.set_home_opened(Ok(Home::new(Empty)));
    assert!(ui.app().system.is_some());
}
