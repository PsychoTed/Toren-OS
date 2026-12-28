// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window: a button that opens a picture, and the picture as large as fits.

use crate::decode::{MAX_FILE, Refused, decode};
use crate::ids;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{
    App, Element, FileError, Header, Image, Key, KeyEvent, Length, Modifiers, MsgId, OpenFile,
    PickError, PickedFile, Role, Task, Text, WindowSpec, button, canvas, column, label,
};

#[derive(Clone)]
pub enum Msg {
    Open,
    Picked(Result<PickedFile, PickError>),
}

/// What the window shows under the button.
#[derive(Default)]
enum Shown {
    #[default]
    Nothing,
    Picture {
        name: String,
        image: Image,
    },
    Failed {
        name: String,
        why: MsgId,
    },
}

#[derive(Default)]
pub struct Viewer {
    shown: Shown,
}

impl Viewer {
    /// Read and decode. The file is let go of afterwards: the picture stays, the access does not.
    fn show(&mut self, file: &PickedFile) {
        // The old picture goes first, so that two large ones are never in memory together.
        self.shown = Shown::Nothing;
        let name = file.name().to_string();
        let result = match file.read(MAX_FILE) {
            Ok(bytes) => decode(&bytes).map_err(|why| match why {
                Refused::Kind => ids::NOT_A_PICTURE,
                Refused::TooLarge => ids::TOO_LARGE,
                Refused::Damaged => ids::DAMAGED,
            }),
            Err(FileError::TooLarge) => Err(ids::TOO_LARGE),
            Err(_) => Err(ids::NOT_READ),
        };
        self.shown = match result {
            Ok(image) => Shown::Picture { name, image },
            Err(why) => Shown::Failed { name, why },
        };
    }
}

impl App for Viewer {
    type Message = Msg;

    fn title(&self) -> Text {
        match &self.shown {
            Shown::Picture { name, .. } => Text::data(name.clone()), // i18n: data (file name)
            _ => Text::id(ids::PICTURES_TITLE),
        }
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(800, 600).min(320, 240)
    }

    fn key(&self, event: &KeyEvent) -> Option<Msg> {
        (event.modifiers.contains(Modifiers::CONTROL)
            && matches!(event.key, Key::Character('o' | 'O')))
        .then_some(Msg::Open)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            Msg::Open => {
                return Task::OpenFile(
                    OpenFile::new().filter(Text::id(ids::PICTURES_TITLE), &["png", "jpg", "jpeg"]),
                );
            }
            Msg::Picked(Ok(file)) => self.show(&file),
            // The user closed the dialog: what was shown stays.
            Msg::Picked(Err(PickError::Cancelled)) => {}
            Msg::Picked(Err(why)) => {
                self.shown = Shown::Failed {
                    name: String::new(),
                    why: match why {
                        PickError::Failed | PickError::NotAllowed => ids::NOT_OPENED,
                        _ => ids::NO_DIALOG,
                    },
                };
            }
        }
        Task::None
    }

    fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
        Some(Msg::Picked(result))
    }

    /// The window's title is the picture's name.
    fn header(&self) -> Option<Header<'_, Msg>> {
        let open = button(Text::id(ids::OPEN))
            .id("open")
            .length(Length::Fixed(100))
            .on_press(Msg::Open);
        let mut end = Vec::new();
        if let Shown::Picture { image, .. } = &self.shown {
            let size = Text::id(ids::SIZE)
                .with("width", i64::from(image.width()))
                .with("height", i64::from(image.height()));
            let size = label(size).color(Role::TextDim).truncate();
            end.push(size.length(Length::Fixed(100)));
        }
        Some(Header::new().start(vec![open]).end(end))
    }

    fn view(&self) -> Element<'_, Msg> {
        let body = match &self.shown {
            Shown::Nothing => label(Text::id(ids::NOTHING_OPEN)).color(Role::TextDim),
            Shown::Failed { name, why } => {
                label(Text::id(*why).with("name", name.clone())).status()
            }
            Shown::Picture { name, image } => {
                let (width, height) = (image.width(), image.height());
                let sheet = canvas(width as f32, height as f32)
                    .name(Text::data(name.clone())) // i18n: data (file name)
                    .image(0.0, 0.0, width as f32, height as f32, image);
                sheet.into()
            }
        };
        column(vec![body.fill()]).padding(12)
    }
}
