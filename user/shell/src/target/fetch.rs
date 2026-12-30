// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fetch`: a page over HTTP or HTTPS, shown as it is sent. A program of its own (`user/fetch`) does it: what comes back is a
//! stranger's, and that program has the network and nothing else. `update check` starts `update-check` in the same way.

use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use crate::update_exit as exit;
use core::fmt::Write;
use libtoren::{Error, ExitStatus, KILL_ON_CLOSE, OwnedHandle, SpawnGrant, launch, rights};
use libtoren::{Handle, process_label, process_spawn};
use toren_net::protocol as np;
use toren_net::web::page;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PROGRAM: &str = "fetch";
const CHECK: &str = "update-check";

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
        let child = match self.start_on_net(PROGRAM, launcher, net.handle(), address) {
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
        let Some(net) = self.limited_net(super::apps::NET) else {
            return;
        };
        let Some(launcher) = self.launcher() else {
            return;
        };
        out!(self, "{}\n", self.t(Msg::UpdateAsking));
        self.out.flush();
        let child = match self.start_on_net(CHECK, launcher, net.handle(), "") {
            Ok(child) => child,
            // A Toren without `update-check`.
            Err(Error::NotSupported) => return out!(self, "{}\n", self.t(Msg::UpdateNoKey)),
            Err(e) => return out!(self, "{RED}{CHECK}: {e:?}{NORMAL}\n"),
        };
        let code = match self.wait_status(child.handle(), None) {
            Some(ExitStatus::Exited(code)) if code != libtoren::PANIC_EXIT_CODE => code,
            Some(ExitStatus::Killed) | None => return,
            Some(status) => return self.show_status(status),
        };
        let text = match code {
            exit::LATEST => Msg::UpdateLatest,
            exit::NEWER => Msg::UpdateNewer,
            exit::STALE => Msg::UpdateStale,
            exit::UNUSABLE => Msg::UpdateUnusable,
            exit::NO_KEY => Msg::UpdateNoKey,
            code => return self.net_failed("github.com", code),
        };
        out!(self, "{}\n", self.t(text));
    }

    fn start_on_net(
        &self,
        program: &str,
        launcher: Handle,
        net: Handle,
        address: &str,
    ) -> Result<OwnedHandle, Error> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (image, length) = launch::image(launcher, program)?;
        let grants = [SpawnGrant {
            name: "net",
            handle: net,
            rights: rights::SEND,
            flags: 0,
        }];
        let image = image.handle();
        let child = process_spawn(spawner, image, length, KILL_ON_CLOSE, &grants, address)?;
        let _ = process_label(child.handle(), program);
        Ok(child)
    }
}
