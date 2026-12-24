// SPDX-License-Identifier: MIT OR Apache-2.0
//! `fetch`: a page over HTTP or HTTPS, shown as it is sent. A program of its own (`user/fetch`) does it: what comes back is a
//! stranger's, and that program has the network and nothing else.

use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{Error, ExitStatus, KILL_ON_CLOSE, OwnedHandle, SpawnGrant, launch, rights};
use libtoren::{Handle, process_label, process_spawn};
use toren_net::protocol as np;
use toren_net::web::page;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PROGRAM: &str = "fetch";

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
        let child = match self.start_fetch(launcher, net.handle(), address) {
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

    fn start_fetch(
        &self,
        launcher: Handle,
        net: Handle,
        address: &str,
    ) -> Result<OwnedHandle, Error> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (image, length) = launch::image(launcher, PROGRAM)?;
        let grants = [SpawnGrant {
            name: "net",
            handle: net,
            rights: rights::SEND,
            flags: 0,
        }];
        let image = image.handle();
        let child = process_spawn(spawner, image, length, KILL_ON_CLOSE, &grants, address)?;
        let _ = process_label(child.handle(), PROGRAM);
        Ok(child)
    }
}
