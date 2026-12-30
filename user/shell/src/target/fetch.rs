// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fetch`: a page over HTTP or HTTPS, shown as it is sent. A program of its own (`user/fetch`) does it: what comes back is a
//! stranger's, and that program has the network and nothing else. `update check` starts `update-check` in the same way.

use super::linux::Mapping;
use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use crate::update_exit as exit;
use core::fmt::Write;
use libtoren::{Error, ExitStatus, KILL_ON_CLOSE, OwnedHandle, SpawnGrant, launch, rights};
use libtoren::{Handle, mem_create, process_label, process_spawn};
use toren_net::protocol as np;
use toren_net::web::page;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PROGRAM: &str = "fetch";
const CHECK: &str = "update-check";
const PAGE: u64 = 4096;
const SIZE_AT: u64 = 0x18_0000_0000;

impl Shell {
    /// `fetch <address of a page>`. Ctrl+C ends it.
    pub(super) fn fetch(&mut self, args: &str) {
        let address = args.trim();
        let Some(page) = page(address) else {
            let usage = self.t(Msg::Usage);
            out!(self, "{usage} fetch {}\n", self.t(Msg::ArgPage));
            return;
        };
        let Some(net) = self.limited_net(np::rights::CONNECT | np::rights::LOCAL) else {
            return;
        };
        let Some(launcher) = self.launcher() else {
            return;
        };
        self.out.flush();
        let child = match self.start_on_net(PROGRAM, launcher, net.handle(), address, None) {
            Ok(child) => child,
            Err(e) => {
                out!(self, "{RED}{PROGRAM}: {e:?}{NORMAL}\n");
                return;
            }
        };
        match self.wait_status(child.handle(), None) {
            Some(ExitStatus::Exited(0) | ExitStatus::Killed) | None => {}
            Some(ExitStatus::Exited(code)) if code != libtoren::PANIC_EXIT_CODE => {
                self.net_failed(page.host, code);
            }
            Some(status) => self.show_status(status),
        }
    }

    /// `update check` (ADR-0058, section 8): whether there is a newer version. Nothing is downloaded. Ctrl+C ends it.
    pub(super) fn update_check(&mut self) {
        if self.newer_update().is_some() {
            out!(self, "{}\n", self.t(Msg::UpdateNewer));
        }
    }

    /// `update get`: download the newer version, if there is one, and let `updater` check it and ask.
    pub(super) fn update_get(&mut self, console: Handle) {
        let Some(size) = self.newer_update() else {
            return;
        };
        out!(
            self,
            "{} {} MB\n",
            self.t(Msg::UpdateGetting),
            size.div_ceil(1_000_000)
        );
        let file = match mem_create(size.div_ceil(PAGE)) {
            Ok(file) => file,
            Err(e) => return out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::UpdateFailed)),
        };
        if self.ask_for_update(file.handle(), true) {
            self.install_update(console, Some(file.handle()));
        }
    }

    /// The size of the update file, if there is a newer version. Its name is on the screen then.
    fn newer_update(&mut self) -> Option<u64> {
        out!(self, "{}\n", self.t(Msg::UpdateAsking));
        let page = mem_create(1).ok()?;
        if !self.ask_for_update(page.handle(), false) {
            return None;
        }
        // The program has ended, and had nobody to give the page to.
        let map = Mapping::object(page.handle(), SIZE_AT, false).ok()?;
        let size = u64::from_le_bytes(*map.bytes(8).ok()?.first_chunk()?);
        // The kernel takes no more.
        (1..=512 << 20).contains(&size).then_some(size)
    }

    /// Run `update-check` with memory for the size of the update, or with `is_file` for the file. `false`: there is none, and
    /// the user knows why.
    fn ask_for_update(&mut self, memory: Handle, is_file: bool) -> bool {
        let Some(net) = self.limited_net(super::apps::NET) else {
            return false;
        };
        let Some(launcher) = self.launcher() else {
            return false;
        };
        self.out.flush();
        let room = SpawnGrant {
            name: if is_file { "file" } else { "size" },
            handle: memory,
            rights: rights::READ | rights::WRITE | rights::MAP,
            flags: 0,
        };
        let child = match self.start_on_net(CHECK, launcher, net.handle(), "", Some(room)) {
            Ok(child) => child,
            // A Toren without `update-check`.
            Err(Error::NotSupported) => {
                out!(self, "{}\n", self.t(Msg::UpdateNoKey));
                return false;
            }
            Err(e) => {
                out!(self, "{RED}{CHECK}: {e:?}{NORMAL}\n");
                return false;
            }
        };
        let text = match self.wait_status(child.handle(), None) {
            Some(ExitStatus::Exited(exit::NEWER)) => return true,
            Some(ExitStatus::Exited(exit::LATEST)) => Msg::UpdateLatest,
            Some(ExitStatus::Exited(exit::STALE)) => Msg::UpdateStale,
            Some(ExitStatus::Exited(exit::UNUSABLE)) => Msg::UpdateUnusable,
            Some(ExitStatus::Exited(exit::NO_KEY)) => Msg::UpdateNoKey,
            Some(ExitStatus::Exited(code)) if code != libtoren::PANIC_EXIT_CODE => {
                self.net_failed("github.com", code);
                return false;
            }
            Some(ExitStatus::Killed) | None => return false,
            Some(status) => {
                self.show_status(status);
                return false;
            }
        };
        out!(self, "{}\n", self.t(text));
        false
    }

    fn start_on_net(
        &self,
        program: &str,
        launcher: Handle,
        net: Handle,
        address: &str,
        more: Option<SpawnGrant<'_>>,
    ) -> Result<OwnedHandle, Error> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (image, length) = launch::image(launcher, program)?;
        let net = SpawnGrant {
            name: "net",
            handle: net,
            rights: rights::SEND,
            flags: 0,
        };
        let all = more.map(|more| [net, more]);
        let grants = all
            .as_ref()
            .map_or(core::slice::from_ref(&net), |all| &all[..]);
        let image = image.handle();
        let child = process_spawn(spawner, image, length, KILL_ON_CLOSE, grants, address)?;
        let _ = process_label(child.handle(), program);
        Ok(child)
    }
}
