// SPDX-License-Identifier: MIT OR Apache-2.0
//! An app's question for a file (`toren_bus::portal`), as the desktop is asked it (`toren_gui_proto::pick`), and where the
//! app finds the file (ADR-0065, step 9).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use toren_bus::portal::{Question, Wanted};
use toren_gui_proto::pick::{MAX_FILTER_LABEL_BYTES, valid_filter, valid_name};
use toren_gui_proto::{PickRequest, PickTexts};

/// What is asked for.
#[derive(Debug, Eq, PartialEq)]
pub struct Pick {
    pub request: PickRequest,
    name: String,
    label: String,
    filter: String,
}

impl Pick {
    /// `None` if an app cannot have that: a whole folder. A file to open is only to be read, since the app does not say
    /// whether it wants to change it, and the user is not told that it could.
    pub fn new(question: &Question) -> Option<Pick> {
        let (request, name) = match question.wanted {
            // The dialog has one file at a time, which is an answer to a question for several too.
            Wanted::File { .. } => (PickRequest::open_file(false, false), ""),
            Wanted::Save => (PickRequest::save_file(), &question.name[..]),
            Wanted::Folder => return None,
        };
        // Without them the dialog shows all files.
        let filter = question.endings.join(" ");
        let filter = Some(filter).filter(|filter| valid_filter(filter));
        let filter = filter.unwrap_or_default();
        let mut label: String = question.label.chars().filter(|c| !c.is_control()).collect();
        label.truncate(label.floor_char_boundary(MAX_FILTER_LABEL_BYTES));
        match (filter.is_empty(), label.is_empty()) {
            (true, _) => label.clear(),
            (_, true) => label.clone_from(&filter),
            _ => {}
        }
        Some(Pick {
            request,
            name: Some(name).filter(|n| valid_name(n)).unwrap_or("").into(),
            label,
            filter,
        })
    }

    pub fn texts(&self) -> PickTexts<'_> {
        PickTexts {
            name: &self.name,
            label: &self.label,
            filter: &self.filter,
        }
    }
}

/// The path of a picked file for the app, from what the file service answered to `PICKED_FILE`.
pub fn path(answer: &[u8]) -> Option<Vec<u8>> {
    let (number, name) = answer.split_first_chunk()?;
    let number = u32::from_le_bytes(*number);
    let folder = format!("/picked/{number}/");
    (!name.is_empty()).then(|| [folder.as_bytes(), name].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(wanted: Wanted) -> Question {
        Question {
            number: 1,
            wanted,
            name: "a b.txt".into(),
            endings: vec!["png".into(), "jpg".into()],
            label: "Pictures".into(),
        }
    }

    fn texts(question: &Question) -> [String; 3] {
        let pick = Pick::new(question).unwrap();
        // The desktop refuses anything else.
        assert!(pick.request.valid(&pick.texts()));
        [pick.name, pick.label, pick.filter]
    }

    #[test]
    fn a_file_is_opened_to_be_read_and_saved_to_be_written() {
        for multiple in [false, true] {
            let open = question(Wanted::File { multiple });
            let request = Pick::new(&open).unwrap().request;
            assert_eq!(request, PickRequest::open_file(false, false));
            assert!(!request.write);
            assert_eq!(texts(&open), ["", "Pictures", "png jpg"]);
        }
        let save = question(Wanted::Save);
        assert!(Pick::new(&save).unwrap().request.write);
        assert_eq!(texts(&save), ["a b.txt", "Pictures", "png jpg"]);
        assert_eq!(Pick::new(&question(Wanted::Folder)), None);
    }

    #[test]
    fn what_a_program_says_is_made_to_fit() {
        let save = question(Wanted::Save);
        let long = "å".repeat(200);
        for (name, label, endings, expected) in [
            ("", "", &["png"][..], ["", "png", "png"]),
            ("..", "a\nb", &["png"], ["", "ab", "png"]),
            ("a/b", "x", &[], ["", "", ""]),
            ("a", "x", &["tar.gz"], ["a", "", ""]),
            ("a", "x", &["a"; 9], ["a", "", ""]),
            (&long, &long, &["c"], ["", &long[..64], "c"]),
        ] {
            let question = Question {
                name: name.into(),
                label: label.into(),
                endings: endings.iter().map(|e| String::from(*e)).collect(),
                ..save.clone()
            };
            assert_eq!(texts(&question), expected);
        }
    }

    #[test]
    fn the_path_is_the_one_of_the_file_service() {
        let path = |answer: &[u8]| super::path(answer);
        assert_eq!(path(b"\x02\x01\0\0a \xff").unwrap(), b"/picked/258/a \xff");
        assert_eq!((path(b"\x02\0\0\0"), path(b"\x02")), (None, None));
    }
}
