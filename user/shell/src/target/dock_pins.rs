// SPDX-License-Identifier: MIT OR Apache-2.0
//! The installed programs that the user has pinned to the dock: their ids in the file [`PINS`], a line for each, in the order that they
//! stand in. Toren's own apps are in the setting `desktop.dock.pins`, which has no room for other ids. A program that is removed keeps its
//! line and so its place, should it come back.

use super::apps::{make_folders, text};
use super::linux::{Arguments, Failed, ask, protocol};
use super::{Shell, wine};
use core::fmt::Write as _;
use libtoren::Handle;
use libtoren::wire::MAX_MESSAGE;
use toren_gui_proto::installed::{WINDOWS, own_id};

const FOLDER: &str = "/user/apps";
/// As `tfs-server`'s `access::PINS`.
const PINS: &str = "/user/apps/.dock";

/// The longest text of the file, which fits in one message both ways. It is a hundred ordinary ids.
const TEXT: usize = 3 * 1024;

/// What the file is to say, with its path before it.
struct Text {
    bytes: [u8; TEXT],
    len: usize,
}

impl core::fmt::Write for Text {
    fn write_str(&mut self, more: &str) -> core::fmt::Result {
        let end = self.len + more.len();
        let to = self.bytes.get_mut(self.len..end).ok_or(core::fmt::Error)?;
        to.copy_from_slice(more.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Write the ids in `lines`, without `id`, and then that one if it is to be pinned.
#[inline(never)]
fn write(tfs: Handle, lines: &str, id: &str, on: bool) -> Result<(), Failed> {
    let mut text = Text {
        bytes: [0; TEXT],
        len: 0,
    };
    let others = lines.lines().filter(|own| *own != id);
    let mut all = others.chain(on.then_some(id));
    let fits = text
        .write_str(PINS)
        .and_then(|()| all.try_for_each(|id| writeln!(text, "{id}")));
    fits.map_err(|_| Failed::File(protocol::ERR_TOO_LARGE))?;
    let mut head = [0; 10];
    head[8..].copy_from_slice(&(PINS.len() as u16).to_le_bytes());
    let mut buf = [0; MAX_MESSAGE];
    let parts = [&head[..], &text.bytes[..text.len]];
    ask(tfs, &mut buf, protocol::WRITE, parts).map(drop)
}

fn read(tfs: Handle, buf: &mut [u8; MAX_MESSAGE]) -> Result<&str, Failed> {
    match ask(tfs, buf, protocol::READ, [&[0; 8], PINS.as_bytes()]) {
        Ok((reply, _)) => {
            let text = reply.get(8..).unwrap_or_default();
            Ok(core::str::from_utf8(text).unwrap_or_default())
        }
        Err(Failed::File(protocol::ERR_NOT_FOUND)) => Ok(""),
        Err(failed) => Err(failed),
    }
}

impl Shell {
    /// The one that is pinned at this place, from 0.
    #[inline(never)]
    pub(super) fn pinned(&self, place: u32) -> Option<Arguments> {
        let mut buf = [0; MAX_MESSAGE];
        let ids = read(self.tfs?, &mut buf).ok()?;
        text(format_args!("{}", ids.lines().nth(place as usize)?)).ok()
    }

    /// Pin the program `id`, last, or not any more.
    #[inline(never)]
    pub(super) fn pin(&self, id: &str, on: bool) -> Result<(), Failed> {
        let none = || Failed::File(protocol::ERR_NOT_FOUND);
        let tfs = self.tfs.ok_or_else(none)?;
        // A line each.
        if id.contains('\n') {
            return Err(none());
        }
        if on && !id.starts_with(WINDOWS) {
            self.find_app(id)?;
        } else if on && !wine::is_there(tfs, own_id(id))? {
            return Err(none());
        }
        let mut buf = [0; MAX_MESSAGE];
        let ids = read(tfs, &mut buf)?;
        if ids.lines().any(|own| own == id) == on {
            return Ok(());
        }
        make_folders(tfs, format_args!("{FOLDER}"))?;
        write(tfs, ids, id, on)
    }
}
