// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Appearance page.

use crate::{export, ids};
use alloc::string::String;
use alloc::vec;
use toren_gui::app::{
    Align, App, Element, FileError, MsgId, PickError, PickedFile, Role, SaveFile, Task, Text,
    TextSize, WindowSpec, button, column, label, row,
};
use toren_settings::Values;
use toren_settings::theme_text::EXTENSION;

#[derive(Clone, Debug)]
pub enum Msg {
    Export,
    Picked(Result<PickedFile, PickError>),
}

#[derive(Default)]
enum Status {
    #[default]
    None,
    Saved(String),
    Failed(MsgId),
}

/// `look` reads the theme settings in use, all from one revision.
pub struct Page<L> {
    look: L,
    /// The look when the user pressed Export, until the dialog answers.
    pending: Option<Values>,
    status: Status,
}

impl<L: Fn() -> Option<Values>> Page<L> {
    pub fn new(look: L) -> Self {
        Self {
            look,
            pending: None,
            status: Status::None,
        }
    }

    fn save(values: &Values, file: &PickedFile) -> Status {
        let Some(text) = export::theme_file(file.name(), values) else {
            return Status::Failed(ids::ERROR_SAVE);
        };
        match file.replace(text.as_bytes()) {
            Ok(()) => Status::Saved(String::from(file.name())),
            Err(FileError::NoSpace) => Status::Failed(ids::ERROR_DISK_FULL),
            Err(FileError::Locked) => Status::Failed(ids::ERROR_DISK_LOCKED),
            Err(_) => Status::Failed(ids::ERROR_SAVE),
        }
    }
}

impl<L: Fn() -> Option<Values>> App for Page<L> {
    type Message = Msg;

    fn title(&self) -> Text {
        Text::id(ids::SETTINGS_TITLE)
    }

    fn window(&self) -> WindowSpec {
        WindowSpec::new(520, 330).min(420, 300)
    }

    fn update(&mut self, message: Msg) -> Task {
        match message {
            // The button stays on, so that it keeps the focus.
            Msg::Export if self.pending.is_some() => {}
            Msg::Export => {
                self.status = Status::None;
                self.pending = (self.look)();
                if self.pending.is_none() {
                    self.status = Status::Failed(ids::ERROR_SETTINGS);
                    return Task::None;
                }
                let name = alloc::format!("{}.{EXTENSION}", export::SUGGESTED);
                return Task::SaveFile(
                    SaveFile::new()
                        .suggested_name(name)
                        .filter(Text::id(ids::THEME_FILES), &[EXTENSION]),
                );
            }
            Msg::Picked(result) => {
                let pending = self.pending.take();
                self.status = match (result, pending) {
                    (Ok(file), Some(values)) => Self::save(&values, &file),
                    (Err(PickError::Cancelled), _) => Status::None,
                    (Err(PickError::NotAllowed), _) => Status::Failed(ids::ERROR_NOT_ALLOWED),
                    _ => Status::Failed(ids::ERROR_DIALOG),
                };
            }
        }
        Task::None
    }

    fn file_picked(&self, result: Result<PickedFile, PickError>) -> Option<Msg> {
        Some(Msg::Picked(result))
    }

    fn view(&self) -> Element<Msg> {
        // Role colours follow the theme live, so the samples always show it.
        let samples = [
            (ids::SAMPLE_TEXT, Role::Text),
            (ids::SAMPLE_DIM, Role::TextDim),
            (ids::SAMPLE_ACCENT, Role::Accent),
            (ids::SAMPLE_OK, Role::Ok),
            (ids::SAMPLE_WARNING, Role::Warning),
            (ids::SAMPLE_ERROR, Role::Error),
        ]
        .map(|(id, role)| label(Text::id(id)).color(role));
        let status = match &self.status {
            Status::None => label(Text::data("")), // i18n: data (no message)
            Status::Saved(name) => {
                label(Text::id(ids::EXPORTED).with("name", name.clone())).color(Role::Ok)
            }
            Status::Failed(id) => label(Text::id(*id)).color(Role::Error),
        };
        column(vec![
            label(Text::id(ids::APPEARANCE))
                .size(TextSize::Title)
                .align(Align::Start),
            label(Text::id(ids::CURRENT_LOOK)).align(Align::Start),
            row(samples.into()).spacing(8),
            label(Text::id(ids::EXPORT_HINT)).align(Align::Start),
            button(Text::id(ids::EXPORT))
                .on_press(Msg::Export)
                .id("export"),
            status.align(Align::Start).status(),
        ])
        .spacing(10)
        .padding(16)
    }
}
