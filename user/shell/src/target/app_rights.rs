// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user lets an installed app do (ADR-0065, "What an app may do"). The app says in its metadata what it wants. It has that, except for
//! what the user has refused, and the home network only if the user has allowed it. Whether it draws with the graphics card is for Toren to decide
//! ([`Asks::draws`]) until the user has said it.
//!
//! What the user has changed is in the file [`FILE`] in the app's folder, beside those that the app itself gets: a number in base
//! 16 of one or two digits, the sum of the [`rights`] that are the other way round than at first, and of [`rights::SAID`]. An app without the file is as at first, and
//! one with a file that makes no sense may do nothing.

use super::apps::{Asks, asks, make_folders, own_folder, text, want_driver};
use super::linux::{Arguments, Failed, Programs, ask, protocol, reach};
use super::{Shell, wine};
use libtoren::wire::MAX_MESSAGE;
use libtoren::{Endpoint, Error, Handle};
use toren_gui_proto::installed::{Engine, WINDOWS, WINE, own_id, rights};
use toren_net::change;

const FILE: &str = "rights";
/// With a folder for each of Toren's own apps in it, and one for each kind of the others.
const DATA: &str = "/user/apps";
/// What an app that asks for everything has at first.
const FIRST: u8 = rights::INTERNET | rights::SOUND;

/// What the app with the folder `own` may do, of what it `asks` for, and what of [`rights::SAID`] the user has said. Nothing in a folder whose name begins with a dot,
/// which is no app's own: there Wine makes the `C:` for the next new program (`wine::NEW`), and tfs-server has no choices of the user for it.
#[inline(never)]
pub(super) fn has(tfs: Handle, own: &str, asks: Asks) -> Result<u8, Failed> {
    if own
        .rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with('.'))
    {
        return Ok(0);
    }
    let Some(changed) = changed(tfs, own)? else {
        return Ok(0);
    };
    let mut has = FIRST ^ changed;
    if changed & rights::SAID_GRAPHICS == 0 {
        has = has & !rights::GRAPHICS | if asks.draws { rights::GRAPHICS } else { 0 };
    }
    Ok(has & (asks.rights | rights::SAID))
}

/// Whether the user is to be asked when the app tries to reach the home network. Not about one that may not even reach the
/// internet: the user has thought of it already.
pub(super) fn is_open(asks: u8, has: u8) -> bool {
    asks & rights::HOME != 0
        && has & (rights::INTERNET | rights::HOME | rights::SAID_HOME) == rights::INTERNET
}

/// What is the other way round than at first. `None`: nobody can tell.
fn changed(tfs: Handle, own: &str) -> Result<Option<u8>, Failed> {
    let path = text(format_args!("{own}/{FILE}"))?;
    let mut buf = [0; MAX_MESSAGE];
    let parts = [&[0; 8], path.as_str().as_bytes()];
    let digits = match ask(tfs, &mut buf, protocol::READ, parts) {
        Ok((reply, _)) => reply.get(8..).unwrap_or_default(),
        Err(Failed::File(protocol::ERR_NOT_FOUND)) => return Ok(Some(0)),
        Err(why) => return Err(why),
    };
    let is_number = matches!(digits.len(), 1 | 2) && digits.iter().all(u8::is_ascii_hexdigit);
    let digits = core::str::from_utf8(digits).ok().filter(|_| is_number);
    Ok(digits.and_then(|digits| u8::from_str_radix(digits, 16).ok()))
}

/// From now on it has `has` of what it `asks` for. What it does not ask for stays as it was, for when it does.
#[inline(never)]
fn save(tfs: Handle, own: &str, asks: u8, has: u8) -> Result<(), Failed> {
    let before = changed(tfs, own)?.unwrap_or(0);
    let mine = asks | rights::SAID;
    let mut changed = before & !mine | (FIRST ^ has) & mine;
    if changed & rights::SAID_GRAPHICS == 0 {
        // Toren decides it, now and later.
        changed &= !rights::GRAPHICS;
    }
    make_folders(tfs, format_args!("{own}"))?;
    let path = text(format_args!("{own}/{FILE}"))?;
    let len = u16::try_from(path.as_str().len()).map_err(|_| Error::InvalidArgument)?;
    let mut head = [0; 10];
    head[8..].copy_from_slice(&len.to_le_bytes());
    let rest = text(format_args!("{}{changed:x}", path.as_str()))?;
    let mut buf = [0; MAX_MESSAGE];
    let parts = [&head[..], rest.as_str().as_bytes()];
    ask(tfs, &mut buf, protocol::WRITE, parts).map(drop)
}

/// One of Toren's own apps, by the name of its program. Every other id has a point in it.
fn is_torens(id: &str) -> bool {
    let is_name = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    !id.is_empty() && id.bytes().all(is_name)
}

/// Where the choices for the app or the Windows program `id` are.
fn folder(id: &str) -> Result<Arguments, Failed> {
    if is_torens(id) {
        return text(format_args!("{DATA}/{id}"));
    }
    match id.strip_prefix(WINDOWS) {
        // Not one of the other folders there.
        Some(program)
            if program.is_empty() || program.starts_with('.') || program.contains('/') =>
        {
            Err(Failed::File(protocol::ERR_NOT_FOUND))
        }
        Some(program) => text(format_args!("{}/{program}", wine::FOLDER)),
        None => own_folder(id),
    }
}

impl Shell {
    /// What the app or the Windows program `id` asks for, and what of that it may do.
    #[inline(never)]
    pub(super) fn rights_of(&self, id: &str) -> Result<[u8; 2], Failed> {
        let id = own_id(id);
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        if is_torens(id) {
            // Which of them it does ask for is in its manifest, which the desktop has.
            let asks = Asks {
                rights: FIRST,
                draws: false,
            };
            return Ok([FIRST, has(tfs, folder(id)?.as_str(), asks)?]);
        }
        let place = match id.strip_prefix(WINDOWS) {
            Some(program) => {
                let runs_in = wine::Programs::open(tfs)?.engine(program)?;
                self.find_app(runs_in.map_or(WINE, Engine::app))?
            }
            None => self.find_app(id)?,
        };
        let asks = self.can_draw(asks(tfs, place.as_str())?);
        Ok([asks.rights, has(tfs, folder(id)?.as_str(), asks)?])
    }

    /// `asks` as it is on this computer: without a graphics card to lend there is nothing to choose.
    pub(super) fn can_draw(&self, asks: Asks) -> Asks {
        match self.graphics {
            Some(_) => asks,
            None => Asks {
                rights: asks.rights & !rights::GRAPHICS,
                draws: false,
            },
        }
    }

    /// The same for the list of all apps, where one that nothing is known of asks for nothing.
    #[inline(never)]
    pub(super) fn listed_rights(&self, id: &str) -> [u8; 2] {
        self.rights_of(id).unwrap_or([0; 2])
    }

    /// The user decides what it may do.
    #[inline(never)]
    pub(super) fn set_rights(&self, id: &str, has: u8) -> Result<(), Failed> {
        let id = own_id(id);
        let [asks, _] = self.rights_of(id)?;
        let tfs = self.tfs.ok_or(Error::CapDenied)?;
        let folder = folder(id)?;
        if id.starts_with(WINDOWS) && !wine::is_there(tfs, id)? {
            return Err(Failed::File(protocol::ERR_NOT_FOUND));
        }
        save(tfs, folder.as_str(), asks, has)?;
        if asks & rights::GRAPHICS != 0 && !id.starts_with(WINDOWS) {
            // What was chosen counts also if this fails: the app says it again when it starts.
            let draws = self.rights_of(id)?[1] & rights::GRAPHICS != 0;
            let _ = want_driver(tfs, id, draws);
        }
        Ok(())
    }

    /// The same for one of Toren's own apps, which the kernel started. The services know it by these `badges` (network, sound).
    #[inline(never)]
    pub(super) fn renew_own(&self, [net, sound]: [u64; 2], has: u8) -> Result<(), Failed> {
        let failed = |_| Failed::from(Error::PeerDead);
        // Both, also if one cannot be told.
        let reached = match (net, self.net) {
            (0, _) => Ok(()),
            (_, None) => Err(Error::CapDenied.into()),
            (_, Some(service)) => change(Endpoint(service), net, reach(has, false)).map_err(failed),
        };
        let heard = match (sound, self.sound) {
            (0, _) => Ok(()),
            (_, None) => Err(Error::CapDenied.into()),
            (_, Some(service)) => {
                toren_sound::silence(Endpoint(service), sound, has & rights::SOUND == 0)
                    .map_err(failed)
            }
        };
        reached.and(heard)
    }

    /// Have a running app do no more, and no less, than the user lets it now. An error: not all of it is so.
    #[inline(never)]
    pub(super) fn renew_rights(&self, id: &str, programs: &Programs) -> Result<(), Failed> {
        let [asks, has] = self.rights_of(id)?;
        programs.set_rights(has, is_open(asks, has))
    }
}
