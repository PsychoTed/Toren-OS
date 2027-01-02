// SPDX-License-Identifier: MIT OR Apache-2.0
//! Puts the apps that come with Toren into `/apps` on the new disk (ADR-0065): Wine, for Windows programs, and what it
//! needs. The boot module `linux-apps` has them as Flathub sent them (`user/app-bundle`), and the package service's code
//! checks and unpacks them. So they are apps like any other, and the app library updates them.
//!
//! The installation does not fail with them: they can be installed from the app library too.

use super::*;
use crate::access::{Access, INSTALLED_ROOT};
use crate::disk::{BROKEN, Files, Folder};
use crate::protocol::{ERR_EXISTS, FAILURE, MKDIR, SHARED_BYTES, TREE_WRITE};
use alloc::{format, string::String, vec, vec::Vec};
use app_bundle::Bundle;
use libtoren::unix_time_ns;
use libtoren::wire::HEADER_SIZE;
use toren_flatpak::Keys;
use toren_packages::{Error, Node, Packages, Progress, Result, WINE};

/// The package service's.
const KEY: &[u8] = include_bytes!("../../../packages/flathub.gpg");
/// Where the bundle is: above the heap's large ranges.
const AT: u64 = 0x40_0000_0000;
/// What stays free, as when the app library installs.
const SPARE: u64 = 64 << 20;
const MB: u64 = 1_000_000;
/// The only client.
const TREE: usize = 0;

/// The file service's code, asked for the folder `/apps`.
struct Own<'a> {
    files: &'a mut Service<Pool>,
    out: [u8; MAX_MESSAGE],
}

impl Files for Own<'_> {
    fn ask<'a>(
        &'a mut self,
        op: u32,
        buffer: &'a mut [u8; MAX_MESSAGE],
        end: usize,
    ) -> Result<&'a [u8]> {
        let request = buffer.get(HEADER_SIZE..end).ok_or(BROKEN)?;
        // As much as fits in an answer of the real service.
        let room = &mut self.out[..MAX_MESSAGE - HEADER_SIZE];
        let (answer, len) = self
            .files
            .handle_tree(TREE, op, request, room, file_time_ns());
        payload(op, answer, &self.out[..len])
    }

    fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Option<Result<()>> {
        // No message limits it here. As much as an app can share with the real service.
        let mut request = Vec::with_capacity(SHARED_BYTES.min(data.len()) + 16);
        let mut at = offset;
        for piece in data.chunks(SHARED_BYTES) {
            request.clear();
            request.extend_from_slice(&file.to_le_bytes());
            request.extend_from_slice(&at.to_le_bytes());
            request.extend_from_slice(piece);
            at = at.saturating_add(piece.len() as u64);
            let (answer, len) =
                self.files
                    .handle_tree(TREE, TREE_WRITE, &request, &mut self.out, file_time_ns());
            if let Err(error) = payload(TREE_WRITE, answer, &self.out[..len]) {
                return Some(Err(error));
            }
        }
        Some(Ok(()))
    }
}

fn payload(op: u32, answer: u32, payload: &[u8]) -> Result<&[u8]> {
    match (answer, payload.first_chunk()) {
        (FAILURE, Some(code)) => Err(Error::Disk(u32::from_le_bytes(*code))),
        _ if answer == op => Ok(payload),
        _ => Err(BROKEN),
    }
}

/// Installs them, or says why not. Returns those that are missing, for [`want`].
pub fn install(files: &mut Service<Pool>) -> Vec<String> {
    let raw = APPS.load(core::sync::atomic::Ordering::Acquire);
    let Some(module) = Handle::from_raw(raw).ok().filter(|_| raw != 0) else {
        // An ISO without them.
        return Vec::new();
    };
    let at = libtoren::window(AT);
    // SAFETY: the kernel gives no file above 1 GiB, and the next thing in this program is 32 GiB further up (`write.rs`).
    let Ok(pages) = (unsafe { libtoren::mem_map_object(module, at, false) }) else {
        return missing(vec![WINE.into()], "no memory for what is on the stick");
    };
    let len = pages * 4096;
    // SAFETY: just mapped, and nobody can write to it.
    let bytes = unsafe { core::slice::from_raw_parts(at as *const u8, len as usize) };
    let result = install_all(files, bytes);
    // SAFETY: `bytes` is not used any more.
    let _ = unsafe { libtoren::mem_unmap(at, len) };
    let (ids, error) = match result {
        Ok(None) => return Vec::new(),
        Ok(Some(failed)) => failed,
        // Nothing was begun.
        Err(error) => (vec![WINE.into()], error),
    };
    if let Error::NoSpace(missing) = error {
        window::warn("The disk is too small for Wine, which runs Windows programs");
        say!(
            "installer: WARNING the disk is {} MB too small for the apps that come with Toren\n",
            missing.div_ceil(MB)
        );
        return Vec::new();
    }
    missing(ids, &format!("{error:?}"))
}

/// What comes with Toren did not get onto the disk. Without a word the person would look for it in vain.
fn missing(ids: Vec<String>, why: &str) -> Vec<String> {
    let names = match ids.iter().any(|id| id == WINE) {
        true => "Wine, for Windows programs,",
        false => &ids.join(", "),
    };
    window::warn(&format!(
        "{names} could not be installed from here ({why}). The new Toren fetches it"
    ));
    say!(
        "installer: WARNING not all apps that come with Toren are installed ({why}). The new Toren fetches them.\n"
    );
    ids
}

/// What the new system's package service is to fetch: what the person chose, and what is `missing` of what comes with Toren.
pub fn want(files: &mut Service<Pool>, missing: &[String]) {
    if missing.is_empty() && window::programs().next().is_none() {
        return;
    }
    let mut language = [0; 8];
    let language = window::language(&mut language);
    let result = with_packages(files, NoServer, 0, language, |packages| {
        missing.iter().try_for_each(|id| packages.want(id))?;
        window::programs().try_for_each(|id| packages.want(id))
    });
    if let Err(error) = result {
        window::warn("The programs that were chosen will not be fetched. The app library has them");
        say!("installer: WARNING the programs that were chosen are not noted ({error:?})\n");
    }
}

/// Nothing is fetched here.
struct NoServer;

impl toren_packages::Server for NoServer {
    fn get(&mut self, _: &str, _: u64, _: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        Err(BROKEN)
    }
}

/// Does something with the folder `/apps` of the new disk, which is made if need be.
fn with_packages<S: toren_packages::Server>(
    files: &mut Service<Pool>,
    server: S,
    made: u64,
    language: &str,
    work: impl FnOnce(&mut Packages<'_, S, Folder<Own<'_>>>) -> Result<()>,
) -> Result<()> {
    let mut out = [0; MAX_MESSAGE];
    let (answer, len) = files.handle(
        Access::Packages,
        MKDIR,
        INSTALLED_ROOT,
        &mut out,
        file_time_ns(),
    );
    match payload(MKDIR, answer, &out[..len]) {
        Ok(_) | Err(Error::Disk(ERR_EXISTS)) => {}
        Err(error) => return Err(error),
    }
    let root = files.open_tree(TREE, INSTALLED_ROOT, file_time_ns(), false);
    let root = root.map_err(Error::Disk)?;
    let result = Keys::parse(KEY).map_err(Error::from).and_then(|keys| {
        let mut packages = Packages {
            server,
            disk: Folder::new(
                Own {
                    files: &mut *files,
                    out,
                },
                root,
            ),
            keys: &keys,
            // A computer whose clock has stopped still knows that it is later than when the apps were packed.
            now: unix_time_ns()
                .map_or(0, |now| now / 1_000_000_000)
                .max(made),
            spare: SPARE,
            language,
        };
        work(&mut packages)
    });
    files.close_tree(TREE);
    result
}

/// Those that were not installed, and why the first was not.
type Failed = (Vec<String>, Error);

fn install_all(files: &mut Service<Pool>, bytes: &[u8]) -> Result<Option<Failed>> {
    let bundle = Bundle::parse(bytes).ok_or(BROKEN)?;
    // What there is in the user's language comes from the app library.
    let mut failed: Option<Failed> = None;
    with_packages(files, &bundle, bundle.made, "", |packages| {
        // Not known before the first percent: a large app's list of files is read and checked first.
        window::phase(Phase::Apps, 255);
        // One of them can take minutes, so what counts is how much of the bundle is done.
        let mut shown = Shown::of(bytes.len() as u64);
        for id in bundle.apps() {
            say!("installer: installing {id}, which comes with Toren\n");
            if let Err(error) = packages.install(id, &mut |progress| shown.show(progress)) {
                let (ids, _) = failed.get_or_insert((Vec::new(), error));
                ids.push(id.into());
            }
        }
        if failed.is_some() {
            // Hundreds of megabytes, perhaps. If this fails, the app library does it.
            let _ = packages.forget();
        }
        Ok(())
    })?;
    Ok(failed)
}

/// How far it is: a line for each quarter of a part, and the percent of everything in the window.
#[derive(Default)]
struct Shown {
    /// The whole bundle, and the parts of it before this one.
    total: u64,
    before: u64,
    percent: u8,
    bytes: u64,
    quarters: u64,
}

impl Shown {
    fn of(total: u64) -> Self {
        Self {
            total,
            ..Self::default()
        }
    }

    fn show(&mut self, progress: Progress<'_>) {
        match progress {
            Progress::Begins { name, bytes } => {
                self.before = self.before.saturating_add(self.bytes);
                (self.bytes, self.quarters) = (bytes, 0);
                say!("installer:   {name}, {} MB\n", bytes.div_ceil(MB));
            }
            Progress::Done(bytes) => {
                let done = self.before.saturating_add(bytes).saturating_mul(100);
                let percent = (done / self.total.max(1)).min(99) as u8;
                if percent > self.percent {
                    self.percent = percent;
                    window::phase(Phase::Apps, percent);
                }
                let quarters = bytes.saturating_mul(4) / self.bytes.max(1);
                if quarters > self.quarters {
                    self.quarters = quarters;
                    say!("installer:   {} %\n", quarters.saturating_mul(25));
                }
            }
            Progress::Publisher { .. } | Progress::EndOfLife { .. } => {}
        }
    }
}
