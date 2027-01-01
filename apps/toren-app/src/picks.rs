// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's file picks on the window session (ADR-0037 section 2): what
//! to send for a [`WantedPick`], and which of the answers count. Nothing
//! reaches the app before the pick ended well, with exactly one file.

extern crate alloc;

use alloc::string::String;
use toren_gui::app::{PickError, WantedPick};
use toren_gui_proto::pick::{MAX_FILTER_LABEL_BYTES, valid_filter, valid_name, valid_path};
use toren_gui_proto::shortcut::valid_id;
use toren_gui_proto::{CompositorEvent, ObjectKind, PickEnd, PickRequest, PickTexts, Rejection};

/// The request and its extension list, or `None` for an app's bad filter.
pub(crate) fn request(wanted: &WantedPick) -> Option<(PickRequest, String)> {
    if is_open(wanted) {
        let request = match (wanted.start, wanted.choose) {
            (true, _) => PickRequest::start_file(),
            (_, true) => PickRequest::open_with(),
            _ => PickRequest::open_in_app(),
        };
        let path = wanted.name.strip_prefix('/').unwrap_or(&wanted.name);
        return valid_path(path).then_some((request, String::new()));
    }
    if wanted.show {
        return valid_path(&wanted.name).then_some((PickRequest::show_folder(), String::new()));
    }
    if wanted.program {
        return valid_id(&wanted.name).then_some((PickRequest::start_program(), String::new()));
    }
    if wanted.choose_program {
        return Some((PickRequest::choose_program(), String::new()));
    }
    if wanted.rights {
        return Some((PickRequest::show_rights(), String::new()));
    }
    if wanted.system {
        return Some((PickRequest::system(), String::new()));
    }
    if wanted.home {
        return Some((PickRequest::home(), String::new()));
    }
    let extensions = wanted.extensions.join(" ");
    // A label without extensions (or the other way round) is no filter.
    if !valid_filter(&extensions) || wanted.label.is_empty() != extensions.is_empty() {
        return None;
    }
    let request = if wanted.save {
        PickRequest::save_file()
    } else {
        PickRequest::open_file(wanted.write, false)
    };
    Some((request, extensions))
}

/// It is about a file that the app shows, at a path.
fn is_open(wanted: &WantedPick) -> bool {
    wanted.in_app || wanted.start || wanted.choose
}

/// The texts to send. A name no file can have is left out, and a
/// translated label that is too long is cut, rather than failing the pick.
pub(crate) fn texts<'a>(wanted: &'a WantedPick, extensions: &'a str) -> PickTexts<'a> {
    let mut end = wanted.label.len().min(MAX_FILTER_LABEL_BYTES);
    while !wanted.label.is_char_boundary(end) {
        end -= 1;
    }
    PickTexts {
        name: if is_open(wanted)
            || wanted.show
            || wanted.program
            || (wanted.save && valid_name(&wanted.name))
        {
            &wanted.name
        } else {
            ""
        },
        label: &wanted.label[..end],
        filter: extensions,
    }
}

/// The compositor's answer to the request: the pick's serial.
pub(crate) fn answer(event: CompositorEvent) -> Result<u64, PickError> {
    Err(match event {
        CompositorEvent::PickStarted { serial } => return Ok(serial),
        CompositorEvent::Rejected(Rejection::NotAllowed) => PickError::NotAllowed,
        CompositorEvent::Rejected(Rejection::PickerBusy) => PickError::Busy,
        CompositorEvent::Rejected(Rejection::Unavailable) => PickError::Unavailable,
        CompositorEvent::Rejected(Rejection::NoApp) => PickError::NoApp,
        _ => PickError::Failed,
    })
}

/// The compositor's answer to "open this file in its app" or "start it".
pub(crate) fn started(event: CompositorEvent) -> Result<(), PickError> {
    match event {
        CompositorEvent::StateRequested => Ok(()),
        other => Err(answer(other).err().unwrap_or(PickError::Failed)),
    }
}

struct Open<H> {
    serial: u64,
    /// The home or the system was asked for: the one answer is a folder, not a file.
    kind: ObjectKind,
    file: Option<(String, H)>,
    /// The wrong kind or a second one came: the pick fails, whatever follows.
    broken: bool,
}

/// The one pick a window may have open. `H` closes its file when dropped.
pub(crate) struct Picks<H>(Option<Open<H>>);

impl<H> Picks<H> {
    pub fn new() -> Self {
        Self(None)
    }

    /// `home`: the home or the system.
    pub fn started(&mut self, serial: u64, home: bool) {
        self.0 = Some(Open {
            serial,
            kind: if home {
                ObjectKind::Folder
            } else {
                ObjectKind::File
            },
            file: None,
            broken: false,
        });
    }

    /// This pick is open here.
    pub fn holds(&self, serial: u64) -> bool {
        self.0.as_ref().is_some_and(|open| open.serial == serial)
    }

    /// `FileChosen` for a pick the app never asked for: the user opened the
    /// file in Files, and the compositor started this app for it.
    pub fn given(&mut self, serial: u64, kind: ObjectKind, name: String, file: H) {
        if !self.holds(serial) {
            self.started(serial, false);
        }
        self.chosen(serial, kind, name, file);
    }

    /// The end of such a pick. There was no dialog that could be missing, so
    /// the app hears only that it did not work.
    pub fn given_ended(&mut self, serial: u64, end: PickEnd) -> Result<(String, H), PickError> {
        self.ended(serial, end)
            .unwrap_or(match end {
                PickEnd::NotAllowed => Err(PickError::NotAllowed),
                _ => Err(PickError::Failed),
            })
            .map_err(|why| match why {
                PickError::Unavailable => PickError::Failed,
                why => why,
            })
    }

    /// The open pick is for the home or the system.
    pub fn home(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|open| open.kind == ObjectKind::Folder)
    }

    /// `FileChosen`: kept until the pick ends, or closed here.
    pub fn chosen(&mut self, serial: u64, kind: ObjectKind, name: String, file: H) {
        if let Some(open) = self.0.as_mut().filter(|open| open.serial == serial) {
            if kind == open.kind && open.file.is_none() && !open.broken {
                open.file = Some((name, file));
            } else {
                open.broken = true;
                open.file = None;
            }
        }
    }

    /// `PickEnded`: what the app hears, or `None` for some other pick.
    pub fn ended(&mut self, serial: u64, end: PickEnd) -> Option<Result<(String, H), PickError>> {
        let open = self.0.take_if(|open| open.serial == serial)?;
        Some(match end {
            PickEnd::Done => open.file.ok_or(PickError::Failed),
            PickEnd::Cancelled => Err(PickError::Cancelled),
            PickEnd::NotAllowed => Err(PickError::NotAllowed),
            PickEnd::Unavailable => Err(PickError::Unavailable),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::rc::Rc;

    fn wanted(save: bool) -> WantedPick {
        WantedPick {
            home: false,
            system: false,
            in_app: false,
            start: false,
            choose: false,
            show: false,
            program: false,
            choose_program: false,
            rights: false,
            save,
            write: save,
            name: String::from("mine.conf"),
            label: String::from("Themes"),
            extensions: &["conf", "toml"],
        }
    }

    #[test]
    fn requests_are_always_valid_on_the_wire() {
        for save in [false, true] {
            for name in ["", "mine.conf", "../x", ".", &"n".repeat(256)] {
                for label in ["Themes", &"å".repeat(40)] {
                    let mut w = wanted(save);
                    w.name = String::from(name);
                    w.label = String::from(label);
                    let (request, extensions) = request(&w).unwrap();
                    let texts = texts(&w, &extensions);
                    assert!(request.valid(&texts), "{w:?}");
                    assert_eq!((request.write, request.multiple), (save, false));
                    assert_eq!(texts.filter, "conf toml");
                    assert_eq!(texts.name == "mine.conf", save && name == "mine.conf");
                }
            }
        }
        let mut plain = wanted(false);
        (plain.label, plain.extensions) = (String::new(), &[]);
        let (request_, extensions) = request(&plain).unwrap();
        assert!(request_.valid(&texts(&plain, &extensions)));
        for bad in [&["CONF"][..], &[".conf"], &["", ""], &[]] {
            let mut w = wanted(false);
            w.extensions = bad;
            assert!(request(&w).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_file_arrives_only_when_its_own_pick_ends_well() {
        let file = Rc::new(());
        let mut picks = Picks::new();
        picks.started(7, false);
        picks.chosen(7, ObjectKind::File, String::from("a"), file.clone());
        assert!(picks.ended(6, PickEnd::Done).is_none());
        let (name, _) = picks.ended(7, PickEnd::Done).unwrap().unwrap();
        assert_eq!(name, "a");
        assert!(picks.ended(7, PickEnd::Done).is_none());
    }

    #[test]
    fn every_other_ending_closes_the_file() {
        let file = Rc::new(());
        let name = || String::from("a");
        for (end, error) in [
            (PickEnd::Cancelled, PickError::Cancelled),
            (PickEnd::NotAllowed, PickError::NotAllowed),
            (PickEnd::Unavailable, PickError::Unavailable),
        ] {
            let mut picks = Picks::new();
            picks.started(1, false);
            picks.chosen(1, ObjectKind::File, name(), file.clone());
            assert_eq!(picks.ended(1, end), Some(Err(error)));
            assert_eq!(Rc::strong_count(&file), 1);
        }
        // No file, a folder, two files, and a file after a folder.
        for kinds in [
            &[][..],
            &[ObjectKind::Folder],
            &[ObjectKind::File, ObjectKind::File],
            &[ObjectKind::Folder, ObjectKind::File],
        ] {
            let mut picks = Picks::new();
            picks.started(1, false);
            for kind in kinds {
                picks.chosen(1, *kind, name(), file.clone());
            }
            assert_eq!(picks.ended(1, PickEnd::Done), Some(Err(PickError::Failed)));
            assert_eq!(Rc::strong_count(&file), 1);
        }
        // Another pick's file, a file without a pick, a lost connection.
        let mut picks = Picks::new();
        picks.chosen(1, ObjectKind::File, name(), file.clone());
        picks.started(2, false);
        picks.chosen(1, ObjectKind::File, name(), file.clone());
        assert_eq!(Rc::strong_count(&file), 1);
        picks.chosen(2, ObjectKind::File, name(), file.clone());
        drop(picks);
        assert_eq!(Rc::strong_count(&file), 1);
    }

    #[test]
    fn a_file_from_files_needs_no_pick_of_the_app() {
        let file = Rc::new(());
        let mut given = Picks::new();
        given.given(4, ObjectKind::File, String::from("a.png"), file.clone());
        assert_eq!(given.given_ended(4, PickEnd::Done).unwrap().0, "a.png");
        // Nothing came: gone, or refused.
        for (end, why) in [
            (PickEnd::Unavailable, PickError::Failed),
            (PickEnd::Done, PickError::Failed),
            (PickEnd::NotAllowed, PickError::NotAllowed),
        ] {
            assert_eq!(given.given_ended(5, end), Err(why));
        }
        given.given(6, ObjectKind::Folder, String::from("a"), file.clone());
        assert_eq!(given.given_ended(6, PickEnd::Done), Err(PickError::Failed));
        assert_eq!(Rc::strong_count(&file), 1);
    }

    #[test]
    fn only_a_plain_path_is_sent() {
        let mut open = wanted(false);
        (open.in_app, open.label, open.extensions) = (true, String::new(), &[]);
        for (path, good) in [
            ("a.png", true),
            ("Photos/2026/a.png", true),
            ("/system/assets/a.png", true),
            ("//a.png", false),
            ("/", false),
            ("../a.png", false),
            ("a//b", false),
            ("", false),
            (&"n/".repeat(200), false),
        ] {
            open.name = String::from(path);
            let request = request(&open);
            assert_eq!(request.is_some(), good, "{path}");
            if let Some((request, extensions)) = request {
                assert!(request.valid(&texts(&open, &extensions)));
            }
        }
        (open.in_app, open.start, open.name) = (false, true, String::from("Downloads/tool"));
        let (asked, extensions) = request(&open).unwrap();
        assert_eq!(asked, PickRequest::start_file());
        assert!(asked.valid(&texts(&open, &extensions)));
        (open.start, open.choose) = (false, true);
        let (asked, extensions) = request(&open).unwrap();
        assert_eq!(asked, PickRequest::open_with());
        assert!(asked.valid(&texts(&open, &extensions)));
        assert_eq!(started(CompositorEvent::StateRequested), Ok(()));
        let rights = WantedPick {
            rights: true,
            choose: false,
            name: String::new(),
            ..open
        };
        let (asked, extensions) = request(&rights).unwrap();
        assert_eq!(asked, PickRequest::show_rights());
        assert!(asked.valid(&texts(&rights, &extensions)));
        let mut program = WantedPick {
            rights: false,
            program: true,
            ..rights
        };
        for (id, good) in [("files", true), ("windows.a/b c", true), ("", false)] {
            program.name = String::from(id);
            let request = request(&program);
            assert_eq!(request.is_some(), good, "{id}");
            if let Some((request, extensions)) = request {
                assert!(request.valid(&texts(&program, &extensions)));
            }
        }
        (program.program, program.choose_program) = (false, true);
        let (asked, extensions) = request(&program).unwrap();
        assert_eq!(asked, PickRequest::choose_program());
        assert!(asked.valid(&texts(&program, &extensions)));
        let no_app = CompositorEvent::Rejected(Rejection::NoApp);
        assert_eq!(started(no_app), Err(PickError::NoApp));
    }

    #[test]
    fn the_home_is_one_folder() {
        let wanted = WantedPick {
            home: true,
            name: String::new(),
            label: String::new(),
            extensions: &[],
            ..wanted(false)
        };
        let (asked, extensions) = request(&wanted).unwrap();
        assert_eq!(asked, PickRequest::home());
        assert!(asked.valid(&texts(&wanted, &extensions)));
        let system = WantedPick {
            home: false,
            system: true,
            ..wanted
        };
        let (asked, extensions) = request(&system).unwrap();
        assert_eq!(asked, PickRequest::system());
        assert!(asked.valid(&texts(&system, &extensions)));
        for (kind, good) in [(ObjectKind::Folder, true), (ObjectKind::File, false)] {
            let mut picks = Picks::new();
            assert!(!picks.home());
            picks.started(1, true);
            assert!(picks.home());
            picks.chosen(1, kind, String::from("user"), ());
            let end = picks.ended(1, PickEnd::Done).unwrap();
            assert_eq!(end.is_ok(), good, "{kind:?}");
        }
    }

    #[test]
    fn refusals_are_told_apart() {
        let rejected = |why| answer(CompositorEvent::Rejected(why));
        assert_eq!(answer(CompositorEvent::PickStarted { serial: 3 }), Ok(3));
        assert_eq!(rejected(Rejection::NotAllowed), Err(PickError::NotAllowed));
        assert_eq!(rejected(Rejection::PickerBusy), Err(PickError::Busy));
        assert_eq!(
            rejected(Rejection::Unavailable),
            Err(PickError::Unavailable)
        );
        assert_eq!(rejected(Rejection::NoEvent), Err(PickError::Failed));
    }
}
