// SPDX-License-Identifier: MIT OR Apache-2.0
//! In which group of the menu an app is ([`Kind`]). Its maker says it, and the user can move it. What the user has chosen is in the file
//! [`FILE`] in the app's folder, beside that with the user's choices about what it may do: one digit. The groups give no rights.

use super::app_rights::folder;
use super::apps::manifest::Search;
use super::apps::{make_folders, text, write_text};
use super::linux::{Failed, ask, protocol};
use super::{Shell, wine};
use libtoren::Handle;
use libtoren::wire::MAX_MESSAGE;
use toren_gui_proto::installed::{Kind, WINDOWS, own_id};

const FILE: &str = "group";

/// What the user has chosen. `None` also if nobody can tell: then it is where its maker wants it.
#[inline(never)]
fn chosen(tfs: Handle, id: &str) -> Option<Kind> {
    let own = folder(own_id(id)).ok()?;
    let path = text(format_args!("{}/{FILE}", own.as_str())).ok()?;
    let mut buf = [0; MAX_MESSAGE];
    let parts = [&[0; 8], path.as_str().as_bytes()];
    let (reply, _) = ask(tfs, &mut buf, protocol::READ, parts).ok()?;
    match reply.get(8..)? {
        &[digit] => Kind::from_number(digit.checked_sub(b'0')?),
        _ => None,
    }
}

impl Shell {
    /// The group that the user has chosen for the app or the Windows program `id`. `kind`: from now on this one.
    #[inline(never)]
    pub(super) fn group(&self, id: &str, kind: Option<Kind>) -> Option<Kind> {
        let tfs = self.tfs?;
        match kind {
            Some(kind) => self.set_group(tfs, own_id(id), kind).ok().map(|()| kind),
            None => chosen(tfs, id),
        }
    }

    #[inline(never)]
    fn set_group(&self, tfs: Handle, id: &str, kind: Kind) -> Result<(), Failed> {
        let own = folder(id)?;
        if id.starts_with(WINDOWS) {
            if !wine::is_there(tfs, id)? {
                return Err(Failed::File(protocol::ERR_NOT_FOUND));
            }
        } else if id.contains('.') {
            self.find_app(id)?;
        }
        make_folders(tfs, format_args!("{}", own.as_str()))?;
        let path = text(format_args!("{}/{FILE}", own.as_str()))?;
        write_text(tfs, path.as_str(), format_args!("{}", kind as u8))
    }

    /// The group of the installed app `id` in the folder `place`.
    #[inline(never)]
    pub(super) fn group_of(&self, id: &str, place: &str) -> Kind {
        if let Some(kind) = self.tfs.and_then(|tfs| chosen(tfs, id)) {
            return kind;
        }
        let mut categories = Search::new("Desktop Entry", "Categories");
        let found = self.look_in_entry(id, place, |part| {
            let own = categories.look(part)?;
            Some(Kind::of(own.split(';').map(str::trim)))
        });
        found.unwrap_or_default()
    }
}
