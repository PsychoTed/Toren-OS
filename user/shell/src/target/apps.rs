// SPDX-License-Identifier: MIT OR Apache-2.0
//! `apps`: Linux programs from Flathub (ADR-0065). A program of its own (`user/packages`) does it: what comes is a
//! stranger's, and that program has the internet and the folder `/apps`, and nothing else of the user's.

use super::launch::program_and_args;
use super::linux::{Arguments, Failed, open_folder, protocol};
use super::{NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{Error, ExitStatus, KILL_ON_CLOSE, OwnedHandle, SpawnGrant, launch, rights};
use libtoren::{Handle, process_label, process_spawn};
use toren_net::{protocol as np, why};

#[path = "../../../packages-exit.rs"]
mod exit;

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

const PROGRAM: &str = "packages";
const FOLDER: &str = "/apps";
/// The internet, not the home network, where the server of the test is.
const NET: u64 = if cfg!(feature = "test-repository") {
    np::rights::CONNECT | np::rights::LOCAL
} else {
    np::rights::CONNECT
};

impl Shell {
    /// `apps list`, `apps find <text>`, `apps install <app>`, `apps remove <app>`. Ctrl+C ends it, and leaves nothing half
    /// done that counts as installed.
    pub(super) fn apps(&mut self, args: &str) {
        let (command, what) = program_and_args(args.trim());
        let what = what.trim();
        let (is_good, done) = match command {
            "list" => (what.is_empty(), None),
            "find" => (!what.is_empty(), None),
            "install" => (!what.is_empty(), Some(Msg::AppsDone)),
            "remove" => (!what.is_empty(), Some(Msg::AppsRemoved)),
            _ => (false, None),
        };
        if !is_good {
            let usage = self.t(Msg::Usage);
            out!(self, "{usage} apps {}\n", self.t(Msg::ArgApps));
            return;
        }
        let Some(net) = self.limited_net(NET) else {
            return;
        };
        let Some(launcher) = self.launcher() else {
            return;
        };
        if matches!(command, "find" | "install") {
            out!(self, "{}\n", self.t(Msg::AppsMarks));
        }
        self.out.flush();
        let name = if what.is_empty() { "apps" } else { what };
        let child = match self.start_packages(launcher, net.handle(), command, what) {
            Ok(child) => child,
            Err(Failed::File(code)) => return self.apps_failed(name, exit::DISK | code),
            Err(_) => {
                out!(self, "{RED}{PROGRAM}: {}{NORMAL}\n", self.t(Msg::AppsDisk));
                return;
            }
        };
        match self.wait_status(child.handle(), None) {
            Some(ExitStatus::Exited(0)) => {
                if let Some(done) = done {
                    out!(self, "{name}: {}\n", self.t(done));
                }
            }
            Some(ExitStatus::Exited(exit::NOTHING_TO_DO)) => {
                let what = done.map_or(Msg::AppsNone, |_| Msg::AppsThere);
                out!(self, "{name}: {}\n", self.t(what));
            }
            Some(ExitStatus::Killed) | None => {}
            Some(ExitStatus::Exited(code)) if code != libtoren::PANIC_EXIT_CODE => {
                self.apps_failed(name, code);
            }
            Some(status) => self.show_status(status),
        }
    }

    fn start_packages(
        &self,
        launcher: Handle,
        net: Handle,
        command: &str,
        what: &str,
    ) -> Result<OwnedHandle, Failed> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (folder, root) = open_folder(self.tfs.ok_or(Error::CapDenied)?, FOLDER)?;
        let (image, length) = launch::image(launcher, PROGRAM)?;
        let grant = |name, handle| SpawnGrant {
            name,
            handle,
            rights: rights::SEND,
            flags: 0,
        };
        let grants = [grant("net", net), grant("apps", folder.handle())];
        let mut line = Arguments::EMPTY;
        write!(line, "{root} {command} {what}").map_err(|_| Error::InvalidArgument)?;
        let (image, line) = (image.handle(), line.as_str());
        let child = process_spawn(spawner, image, length, KILL_ON_CLOSE, &grants, line)?;
        let _ = process_label(child.handle(), PROGRAM);
        Ok(child)
    }

    /// Says why, from the exit code of `packages` (`exit`).
    fn apps_failed(&mut self, name: &str, code: u32) {
        let detail = code & exit::DETAIL;
        let text = match code & !exit::DETAIL {
            exit::SERVER if detail == why::ANSWER => Msg::AppsServer,
            exit::SERVER => return self.net_failed(name, detail),
            exit::REPOSITORY => Msg::AppsRepository,
            exit::OLD => Msg::AppsOld,
            exit::UNKNOWN => Msg::AppsUnknown,
            exit::NOT_INSTALLED => Msg::AppsNotInstalled,
            exit::INCOMPLETE => Msg::AppsIncomplete,
            exit::NO_SPACE => {
                let text = self.t(Msg::AppsNoSpace);
                out!(self, "{RED}{name}: {text} {detail}{NORMAL}\n");
                return;
            }
            _ => {
                let (text, error) = (self.t(Msg::AppsDisk), protocol::error_text(detail));
                out!(self, "{RED}{name}: {text}: {error}{NORMAL}\n");
                return;
            }
        };
        out!(self, "{RED}{name}: {}{NORMAL}\n", self.t(text));
    }
}
