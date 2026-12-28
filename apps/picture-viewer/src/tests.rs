// SPDX-License-Identifier: MIT OR Apache-2.0
//! The decoders, and the app in the toolkit without a window, with the file dialog acted out.

use crate::decode::{MAX_EDGE, MAX_FILE, Refused, decode};
use crate::viewer::Viewer;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::Size;
use toren_gui::app::{
    Environment, FileAccess, FileError, Layout, Palette, PickError, PickedFile, SemanticRole, Ui,
};

const BASELINE: &[u8] = include_bytes!("../samples/baseline.jpg");
const PROGRESSIVE: &[u8] = include_bytes!("../samples/progressive.jpg");
const GREY: &[u8] = include_bytes!("../samples/grey.jpg");
const PNG: &[u8] = include_bytes!("../samples/red-blue.png");
const SIZE: Size = Size {
    width: 400,
    height: 300,
};
const ENTER: u16 = 0x1c;
const CTRL: u16 = 0x1d;
const O: u16 = 0x18;

macro_rules! seed {
    ($name:literal) => {
        include_bytes!(concat!("../../../user/image-decoder/fuzz/seeds/", $name))
    };
}

struct File(Vec<u8>);

impl FileAccess for File {
    fn read(&self, max: usize) -> Result<Vec<u8>, FileError> {
        assert_eq!(max, MAX_FILE);
        match self.0.len() {
            0 => Err(FileError::Revoked),
            _ => Ok(self.0.clone()),
        }
    }
    fn replace(&self, _: &[u8]) -> Result<(), FileError> {
        panic!("a viewer changes nothing")
    }
}

fn viewer(language: &'static str) -> Ui<Viewer> {
    let environment = Environment {
        language,
        translations: &crate::TRANSLATIONS,
        keyboard: Layout::Us,
        palette: Palette::NIGHT,
        fonts: Vec::new(),
    };
    Ui::new(Viewer::default(), environment, SIZE).unwrap()
}

/// Asks for the dialog with the button and answers it.
fn open(ui: &mut Ui<Viewer>, name: &str, bytes: &[u8]) {
    let button = ui.semantics();
    let button = button.iter().find(|node| node.role == SemanticRole::Button);
    assert!(button.is_some());
    ui.key(CTRL, true);
    ui.key(O, true);
    ui.key(O, false);
    ui.key(CTRL, false);
    let wanted = ui.take_pick().unwrap();
    assert!(!wanted.save && !wanted.write);
    assert_eq!(wanted.extensions, ["png", "jpg", "jpeg"]);
    ui.set_file_picked(Ok(PickedFile::new(name, File(bytes.to_vec()))));
}

fn names(ui: &Ui<Viewer>, role: SemanticRole) -> Vec<String> {
    let nodes = ui.semantics();
    let nodes = nodes.iter().filter(|node| node.role == role);
    nodes.map(|node| node.name.to_string()).collect()
}

fn pixel(ui: &mut Ui<Viewer>, x: usize, y: usize) -> [u8; 4] {
    let mut pixels = vec![[0; 4]; SIZE.width * SIZE.height];
    ui.paint(&mut pixels);
    pixels[y * SIZE.width + x]
}

#[test]
fn every_kind_of_file_decodes() {
    for file in [BASELINE, PROGRESSIVE, GREY, PNG] {
        let image = decode(file).unwrap();
        assert_eq!((image.width(), image.height()), (48, 32));
    }
    for file in [
        &seed!("grey1.png")[..],
        seed!("grey-alpha8.png"),
        seed!("grey16-interlaced.png"),
        seed!("palette4-interlaced.png"),
        seed!("palette8.png"),
        seed!("rgb16.png"),
        seed!("rgba8-interlaced.png"),
    ] {
        let image = decode(file).unwrap();
        assert_eq!((image.width(), image.height()), (19, 13));
    }
}

#[test]
fn what_is_no_picture_says_why() {
    assert_eq!(decode(b"").unwrap_err(), Refused::Kind);
    assert_eq!(decode(b"GIF89a").unwrap_err(), Refused::Kind);
    for file in [BASELINE, PNG] {
        assert_eq!(decode(&file[..20]).unwrap_err(), Refused::Damaged);
    }
    // A size that a small file claims costs no memory.
    let mut huge = PNG.to_vec();
    huge[16..20].copy_from_slice(&(MAX_EDGE as u32 + 1).to_be_bytes());
    assert_eq!(decode(&huge).unwrap_err(), Refused::TooLarge);
    huge[16..24].copy_from_slice(&[0, 0, 0x30, 0, 0, 0, 0x30, 0]);
    assert_eq!(decode(&huge).unwrap_err(), Refused::TooLarge);
}

/// Any byte changed, and any length: an answer, never a stop.
#[test]
fn damaged_files_never_stop_the_app() {
    for file in [BASELINE, PROGRESSIVE, GREY, PNG] {
        for at in 0..file.len() {
            let _ = decode(&file[..at]);
            for value in [0, 1, 0x7f, 0xff, file[at] ^ 0x10] {
                let mut bad = file.to_vec();
                bad[at] = value;
                let _ = decode(&bad);
            }
        }
    }
}

#[test]
fn a_picture_fills_the_window_and_gives_it_its_name() {
    let mut ui = viewer("en");
    assert_eq!(ui.title(), "Pictures");
    ui.key(ENTER, true);
    open(&mut ui, "holiday.jpg", BASELINE);
    assert_eq!(ui.title(), "holiday.jpg");
    // Both in the title bar.
    assert_eq!(names(&ui, SemanticRole::Label), ["holiday.jpg", "48 × 32"]);
    let left = pixel(&mut ui, 120, 170);
    let right = pixel(&mut ui, 280, 170);
    assert_ne!(left, right);
    // Another file replaces it, and a closed dialog changes nothing.
    open(&mut ui, "b.png", seed!("rgb8.png"));
    ui.key(CTRL, true);
    ui.key(O, true);
    assert!(ui.take_pick().is_some());
    ui.set_file_picked(Err(PickError::Cancelled));
    assert_eq!(ui.title(), "b.png");
}

#[test]
fn a_file_that_cannot_be_shown_says_so_in_every_language() {
    for (language, _) in crate::TRANSLATIONS {
        let mut ui = viewer(language);
        for bytes in [&b"text"[..], &PNG[..30], b""] {
            open(&mut ui, "x.png", bytes);
            let status = names(&ui, SemanticRole::Status);
            assert!(status.len() == 1 && status[0].contains("x.png"));
        }
        open(&mut ui, "a.png", PNG);
        assert!(names(&ui, SemanticRole::Status).is_empty());
    }
}

#[test]
fn a_picture_opened_in_files_shows_without_a_question() {
    let mut ui = viewer("en");
    ui.set_file_opened(Ok(PickedFile::new("a.jpg", File(BASELINE.to_vec()))));
    assert_eq!(ui.title(), "a.jpg");
    ui.set_file_opened(Err(PickError::Failed));
    assert_eq!(
        names(&ui, SemanticRole::Status),
        ["The file could not be opened."]
    );
}
