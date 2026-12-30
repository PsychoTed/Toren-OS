// SPDX-License-Identifier: MIT OR Apache-2.0
//! Commands that start programs: `run`, `pair`, `driver`, `display`,
//! `session`, `install`, the keyboard layout (`keymap`, `locale`) and
//! `keytest`.
//!
//! `run` and `pair` are plain user space (ADR-0030): the kernel only hands
//! out a private copy of a boot program (`launch` IMAGE, ABI 0.29) and the
//! shell starts it with `process_spawn`, giving exactly the capabilities
//! named here. Drivers, the screen and sessions hold hardware or trusted
//! authority, so those starts stay in the kernel (ADR-0030 section 6): the
//! shell asks for them through its `launcher` capability and prints the
//! answer. All parsing and every word are here; the kernel sees only
//! checked names and numbers.

use super::info::json_flag;
use super::{Boot, DIM, NORMAL, RED, Shell};
use crate::text::Msg;
use core::fmt::Write;
use libtoren::{
    CAPTURE_OUTPUT, Endpoint, Error, ExitStatus, Handle, SpawnGrant, clock_get, launch, process_id,
    process_label, process_output, process_spawn, rights,
};
use libtoren::{Deadline, keys};
use toren_settings::{Key, Zone};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// Room for the program list (names of boot modules, zero-separated).
const LIST: usize = 1024;
/// How long `keytest` runs unless Ctrl+C ends it.
const KEYTEST_SECONDS: u64 = 30;
/// How long `run --json` waits for the program to end (as the kernel shell).
const RUN_JSON_WAIT_NS: u64 = 10_000_000_000;
/// The most program output `run --json` shows (what the kernel keeps).
const RUN_JSON_OUTPUT: usize = 4096;

/// Keyboard layouts the kernel knows, with their names here.
const KEYMAPS: [(&str, Msg); 2] = [("se", Msg::KeymapSe), ("us", Msg::KeymapUs)];

/// The boot programs, as the kernel lists them.
pub(super) struct Programs {
    buf: [u8; LIST],
    len: usize,
}

impl Programs {
    fn iter(&self) -> impl Iterator<Item = &str> {
        self.buf[..self.len]
            .split(|&b| b == 0)
            .filter_map(|s| core::str::from_utf8(s).ok())
            .filter(|s| !s.is_empty())
    }

    /// The exact name of program `name` (compared without case, like the
    /// kernel shell).
    pub(super) fn find(&self, name: &str) -> Option<&str> {
        self.iter().find(|p| p.eq_ignore_ascii_case(name))
    }
}

/// `<program> [arguments]`.
pub(super) fn program_and_args(args: &str) -> (&str, &str) {
    match args.split_once(' ') {
        Some((name, rest)) => (name, rest.trim()),
        None => (args, ""),
    }
}

/// `segment:bus:device.function`, all hexadecimal.
fn pci_address(s: &str) -> Option<(u16, u8, u8, u8)> {
    let (segment, rest) = s.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (device, function) = rest.split_once('.')?;
    let device = u8::from_str_radix(device, 16).ok().filter(|&d| d <= 31)?;
    let function = u8::from_str_radix(function, 16).ok().filter(|&f| f <= 7)?;
    Some((
        u16::from_str_radix(segment, 16).ok()?,
        u8::from_str_radix(bus, 16).ok()?,
        device,
        function,
    ))
}

impl Shell {
    pub(super) fn launcher(&mut self) -> Option<Handle> {
        if self.launcher.is_none() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoLauncher));
        }
        self.launcher
    }

    pub(super) fn programs(&mut self, launcher: Handle) -> Programs {
        let mut p = Programs {
            buf: [0; LIST],
            len: 0,
        };
        if let Ok(needed) = launch::programs(launcher, &mut p.buf) {
            // A cut list ends at its last whole name.
            p.len = if needed <= LIST {
                needed
            } else {
                p.buf.iter().rposition(|&b| b == 0).unwrap_or(0)
            };
        }
        p
    }

    pub(super) fn list_programs(&mut self, programs: &Programs) {
        out!(self, "{DIM}{}:{NORMAL}\n", self.t(Msg::RunPrograms));
        for name in programs.iter() {
            out!(self, "  {name}\n");
        }
    }

    /// Check every name in `names` against the list; print the first that
    /// is unknown, and the list.
    pub(super) fn known(&mut self, programs: &Programs, names: &[&str]) -> bool {
        match names.iter().find(|n| programs.find(n).is_none()) {
            Some(n) => {
                out!(self, "{RED}{}: {n}{NORMAL}\n", self.t(Msg::RunUnknown));
                self.list_programs(programs);
                false
            }
            None => true,
        }
    }

    fn started(&mut self, pid: u64, name: &str) {
        out!(self, "{} {pid} ({name})\n", self.t(Msg::RunStarted));
    }

    fn start_failed(&mut self, e: Error) {
        let msg = match e {
            Error::WouldBlock => Msg::ScreenBusy,
            Error::NotSupported => Msg::NoScreen,
            _ => Msg::RunFailed,
        };
        out!(self, "{RED}{}{NORMAL} {DIM}({e:?}){NORMAL}\n", self.t(msg));
    }

    /// `run <program> [arguments]`: start a boot program as a child with no
    /// capabilities and return at once. Its output appears as it runs.
    /// With `--json`: wait for it (at most 10 s) and print its status and
    /// output as one object.
    pub(super) fn run_program(&mut self, args: &str) {
        let (json, args) = json_flag(args);
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let (name, rest) = program_and_args(args.trim());
        if json {
            return self.run_json(launcher, &programs, name, rest);
        }
        if name.is_empty() {
            out!(
                self,
                "{} run {}\n",
                self.t(Msg::Usage),
                self.t(Msg::ArgProgram)
            );
            self.list_programs(&programs);
            return;
        }
        if !self.known(&programs, &[name]) {
            return;
        }
        let name = programs.find(name).unwrap_or(name);
        match self.spawn(launcher, name, rest, &[]) {
            Ok(pid) => self.started(pid, name),
            Err(e) => self.start_failed(e),
        }
    }

    /// `run --json`: the kernel shell's object. A program still running
    /// after the wait keeps running; its later output is not shown.
    fn run_json(&mut self, launcher: Handle, programs: &Programs, name: &str, args: &str) {
        let Some(name) = programs.find(name) else {
            return self.json(|j| {
                j.begin_obj()
                    .field_bool("ok", false)
                    .field_str("error", "unknown_program")
                    .key("programs")
                    .begin_arr();
                for p in programs.iter() {
                    j.str(p);
                }
                j.end_arr().end_obj();
            });
        };
        let started = self.spawner.ok_or(Error::CapDenied).and_then(|spawner| {
            let (image, len) = launch::image(launcher, name)?;
            let child = process_spawn(spawner, image.handle(), len, CAPTURE_OUTPUT, &[], args)?;
            let _ = process_label(child.handle(), name);
            Ok((process_id(child.handle())?, child))
        });
        let Ok((pid, child)) = started else {
            return self.json(|j| {
                j.begin_obj()
                    .field_bool("ok", false)
                    .field_str("error", "spawn_failed")
                    .end_obj();
            });
        };
        let deadline = clock_get()
            .ok()
            .and_then(|now| now.checked_add(RUN_JSON_WAIT_NS));
        let status = deadline.and_then(|d| self.wait_status(child.handle(), Some(d)));
        // The answer buffer, not the stack.
        let Some(buf) = self.info_buf.take() else {
            return;
        };
        let output = &mut buf[..RUN_JSON_OUTPUT];
        let (n, cut) = process_output(child.handle(), output).unwrap_or((0, false));
        // A full buffer may end inside a character: show the whole ones.
        let text = match core::str::from_utf8(&output[..n]) {
            Ok(t) => t,
            Err(e) => core::str::from_utf8(&output[..e.valid_up_to()]).unwrap_or(""),
        };
        self.json(|j| {
            j.begin_obj()
                .field_bool("ok", true)
                .field_u64("pid", pid)
                .field_str("program", name);
            match status {
                None => j.field_str("status", "running"),
                Some(ExitStatus::Exited(c)) => {
                    j.field_str("status", "exited").field_u64("code", c.into())
                }
                Some(ExitStatus::Faulted(v)) => j
                    .field_str("status", "faulted")
                    .field_u64("vector", v.into()),
                Some(ExitStatus::BadReturnAddress) => j.field_str("status", "bad_return_address"),
                Some(ExitStatus::Killed) => j.field_str("status", "killed"),
                Some(ExitStatus::Unknown(_)) => j.field_str("status", "unknown"),
            };
            j.field_str("output", text);
            if cut {
                j.field_bool("output_cut", true);
            }
            j.end_obj();
        });
        self.info_buf = Some(buf);
    }

    /// `install [code]`: the kernel runs the installer with this boot's
    /// code and the typed text and waits for it; the installer prints the
    /// disk, the code and every outcome itself. The shell never sees the
    /// code, so no script can confirm for the person at the screen.
    pub(super) fn install(&mut self, args: &str) {
        match self.boot {
            Boot::Install => self.run_installer(args),
            Boot::Update => out!(self, "{}\n", self.t(Msg::InstallElsewhere)),
            // The installer is not in this boot (DOS-231).
            Boot::Normal => out!(self, "{}\n", self.t(Msg::InstallFromStick)),
        }
    }

    /// `update [code]`: as `install`, in the "Update Toren OS" boot, where the same installer
    /// replaces only the system. In an ordinary boot it installs the update file on a USB stick
    /// (`updater`, ADR-0058 step 3), with `check` asks whether there is a newer version, and with `get` downloads and installs that. Refused in the install boot, so that typing it there never
    /// leads to a code that erases the disk.
    pub(super) fn update(&mut self, args: &str) {
        match self.boot {
            Boot::Update => self.run_installer(args),
            Boot::Normal if args.trim() == "check" => self.update_check(),
            Boot::Normal => self.update_from(args.trim() == "get"),
            Boot::Install => {
                let text = self.t(Msg::UpdateElsewhere);
                out!(self, "{text}\n");
            }
        }
    }

    /// From the network, or from a USB stick.
    fn update_from(&mut self, net: bool) {
        // The desktop's terminal has none to lend for the question.
        let Some(console) = self.out.console else {
            return out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoLauncher));
        };
        if net {
            return self.update_get(console);
        }
        out!(self, "{}\n", self.t(Msg::UpdateLooking));
        self.install_update(console, None);
    }

    /// Let `updater` install the update in `file`, or without one that on a USB stick.
    pub(super) fn install_update(&mut self, console: Handle, file: Option<Handle>) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        self.out.flush();
        let mut why = [0u8; 160];
        match launch::update(launcher, console, file, &mut why) {
            // `updater` explained a refusal itself.
            Ok(Ok(ExitStatus::Exited(_))) => {}
            Ok(Ok(other)) => out!(
                self,
                "{RED}{} {other:?}{NORMAL}\n",
                self.t(Msg::ProgramEnded)
            ),
            // No USB stick has the file.
            Ok(Err((7, _))) => out!(self, "{}\n", self.t(Msg::UpdateNoFile)),
            Ok(Err((_, len))) => out!(
                self,
                "{RED}{}: {}{NORMAL}\n",
                self.t(Msg::UpdateFailed),
                core::str::from_utf8(&why[..len]).unwrap_or("?")
            ),
            // A Toren without `updater`.
            Err(Error::NotSupported) => out!(self, "{}\n", self.t(Msg::UpdateElsewhere)),
            Err(e) => out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::UpdateFailed)),
        }
    }

    fn run_installer(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        self.out.flush();
        // The installer asks its questions on this console while the shell waits.
        match launch::install(launcher, args.trim(), self.lang.code(), self.out.console) {
            // The installer explained a refusal itself.
            Ok(ExitStatus::Exited(_)) => {}
            Ok(other) => out!(
                self,
                "{RED}{} {other:?}{NORMAL}\n",
                self.t(Msg::ProgramEnded)
            ),
            Err(e) => out!(
                self,
                "{RED}{}{NORMAL} {DIM}({e:?}){NORMAL}\n",
                self.t(Msg::InstallFailed)
            ),
        }
    }

    /// Start boot program `name` as a child (it keeps running when the
    /// shell drops its handle); its process id.
    fn spawn(
        &mut self,
        launcher: Handle,
        name: &str,
        args: &str,
        grants: &[SpawnGrant<'_>],
    ) -> Result<u64, Error> {
        let spawner = self.spawner.ok_or(Error::CapDenied)?;
        let (image, len) = launch::image(launcher, name)?;
        let child = process_spawn(spawner, image.handle(), len, 0, grants, args)?;
        let _ = process_label(child.handle(), name);
        process_id(child.handle())
    }

    /// `pair <service> <server> <client>`: a new endpoint, named
    /// `<service>` in both startup blocks; the server may receive on it,
    /// the client send and pass capabilities. The shell keeps its own copy
    /// until both run, so the server never sees "no sender" too early.
    pub(super) fn pair(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let mut w = args.split_whitespace();
        let (Some(service), Some(server), Some(client), None) =
            (w.next(), w.next(), w.next(), w.next())
        else {
            out!(
                self,
                "{} pair {}\n",
                self.t(Msg::Usage),
                self.t(Msg::ArgPair)
            );
            self.list_programs(&programs);
            return;
        };
        if !self.known(&programs, &[server, client]) {
            return;
        }
        let server = programs.find(server).unwrap_or(server);
        let client = programs.find(client).unwrap_or(client);
        let endpoint = match Endpoint::create() {
            Ok(e) => e,
            Err(e) => return self.start_failed(e),
        };
        let ep = endpoint.handle();
        let grant = |r| {
            [SpawnGrant {
                name: service,
                handle: ep,
                rights: r,
                flags: 0,
            }]
        };
        match self.spawn(launcher, server, "", &grant(rights::RECEIVE)) {
            Ok(pid) => self.started(pid, server),
            Err(e) => return self.start_failed(e),
        }
        match self.spawn(launcher, client, "", &grant(rights::SEND | rights::GRANT)) {
            Ok(pid) => self.started(pid, client),
            Err(e) => self.start_failed(e),
        }
    }

    /// `driver <segment:bus:device.function> <module>` or
    /// `driver revoke <segment:bus:device.function>`.
    pub(super) fn driver(&mut self, args: &str) {
        const USAGE: &str =
            "<segment:bus:device.function> <module> | revoke <segment:bus:device.function>";
        let mut w = args.split_whitespace();
        let (Some(first), Some(second), None) = (w.next(), w.next(), w.next()) else {
            out!(self, "{} driver {USAGE}\n", self.t(Msg::Usage));
            return;
        };
        let Some(launcher) = self.launcher() else {
            return;
        };
        if first == "revoke" {
            let Some(bdf) = pci_address(second) else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::PciInvalid));
                return;
            };
            match launch::revoke(launcher, bdf) {
                Ok(true) => out!(self, "{}\n", self.t(Msg::PciRevoked)),
                Ok(false) => out!(self, "{}\n", self.t(Msg::PciNoAssignment)),
                Err(e) => self.start_failed(e),
            }
            return;
        }
        let Some(bdf) = pci_address(first) else {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::PciInvalid));
            return;
        };
        let programs = self.programs(launcher);
        if !self.known(&programs, &[second]) {
            return;
        }
        let module = programs.find(second).unwrap_or(second);
        match launch::driver(launcher, bdf, module) {
            Ok(pid) => self.started(pid, module),
            Err(e @ (Error::WouldBlock | Error::CapDenied)) => {
                out!(
                    self,
                    "{RED}{}{NORMAL} {DIM}({e:?}){NORMAL}\n",
                    self.t(Msg::PciBusy)
                )
            }
            Err(e) => self.start_failed(e),
        }
    }

    /// `display <program> [arguments]`: the program owns the screen until it
    /// ends; the kernel starts it.
    pub(super) fn display(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let (name, rest) = program_and_args(args.trim());
        if name.is_empty() {
            out!(
                self,
                "{} display {}\n",
                self.t(Msg::Usage),
                self.t(Msg::ArgProgram)
            );
            self.list_programs(&programs);
            return;
        }
        if !self.known(&programs, &[name]) {
            return;
        }
        let name = programs.find(name).unwrap_or(name);
        self.out.flush();
        match launch::display(launcher, name, rest) {
            Ok(pid) => self.started(pid, name),
            Err(e) => self.start_failed(e),
        }
    }

    /// `session [--desktop] <compositor> <client>...`: the kernel starts the
    /// compositor with the screen and one endpoint per client.
    pub(super) fn session(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let programs = self.programs(launcher);
        let mut w = args.split_whitespace().peekable();
        let managed = w.peek() == Some(&"--desktop");
        if managed {
            w.next();
        }
        let mut names = [""; 9];
        let mut n = 0;
        for word in w {
            if n == names.len() {
                out!(
                    self,
                    "{RED}{}{NORMAL} {DIM}(> 8){NORMAL}\n",
                    self.t(Msg::RunFailed)
                );
                return;
            }
            names[n] = word;
            n += 1;
        }
        if n == 0 {
            out!(
                self,
                "{} session {}\n",
                self.t(Msg::Usage),
                self.t(Msg::ArgSession)
            );
            self.list_programs(&programs);
            return;
        }
        if !self.known(&programs, &names[..n]) {
            return;
        }
        for name in &mut names[..n] {
            *name = programs.find(name).unwrap_or(name);
        }
        let mut pids = [0u64; 9];
        self.out.flush();
        match launch::session(launcher, managed, &names[..n], &mut pids) {
            Ok(started) => {
                for (pid, name) in pids.iter().zip(&names[..n]).take(started) {
                    self.started(*pid, name);
                }
            }
            Err(e) => self.start_failed(e),
        }
    }

    fn print_keymap(&mut self, code: &str) {
        let name = KEYMAPS
            .iter()
            .find(|(c, _)| *c == code)
            .map_or(code, |(_, m)| self.t(*m));
        out!(self, "{} {name} ({code})\n", self.t(Msg::Keyboard));
    }

    /// The layout's code from the kernel, or why not.
    fn current_keymap(&mut self, launcher: Handle, set: Option<&str>) -> Option<([u8; 8], usize)> {
        let mut code = [0u8; 8];
        match launch::keymap(launcher, set, &mut code) {
            Ok(n) => Some((code, n)),
            Err(e) => {
                out!(
                    self,
                    "{RED}{}{NORMAL} {DIM}({e:?}){NORMAL}\n",
                    self.t(Msg::NoLauncher)
                );
                None
            }
        }
    }

    /// `keymap [se|us]`: set the keyboard layout, or show the console's.
    pub(super) fn keymap(&mut self, args: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let args = args.trim();
        let wanted = KEYMAPS.iter().find(|(c, _)| c.eq_ignore_ascii_case(args));
        if wanted.is_none() && !args.is_empty() {
            out!(self, "{RED}{} {args}{NORMAL}\n", self.t(Msg::UnknownKeymap));
        }
        let Some((code, n)) = self.current_keymap(launcher, wanted.map(|(c, _)| *c)) else {
            return;
        };
        if let Some((code, _)) = wanted {
            self.save_choice(Key::Keymap, code);
        }
        self.print_keymap(core::str::from_utf8(&code[..n]).unwrap_or("?"));
        if wanted.is_none() {
            out!(self, "{}", self.t(Msg::Available));
            for (c, m) in KEYMAPS {
                out!(self, " {c} ({})", self.t(m));
            }
            out!(self, "\n");
        }
    }

    /// `keytest` (DOS-206): the kernel logs each key the text console
    /// routes (set-1 code, Num Lock, the console key it became; launcher
    /// op 9), and the shell prints the record it gets for it, if any. Keys
    /// that never show up at all do not reach the console from the
    /// keyboard driver.
    pub(super) fn keytest(&mut self, _: &str) {
        let Some(launcher) = self.launcher() else {
            return;
        };
        let end = match clock_get() {
            Ok(now) => now.saturating_add(KEYTEST_SECONDS * 1_000_000_000),
            Err(e) => return out!(self, "{RED}clock{NORMAL} {DIM}({e:?}){NORMAL}\n"),
        };
        if let Err(e) = launch::keytest(launcher, KEYTEST_SECONDS) {
            let msg = self.t(Msg::NoLauncher);
            return out!(self, "{RED}{msg}{NORMAL} {DIM}({e:?}){NORMAL}\n");
        }
        out!(self, "{}\n", self.t(Msg::KeytestStart));
        self.out.flush();
        while clock_get().is_ok_and(|now| now < end) {
            if let Err(Error::TimedOut) = self.wake.wait(Deadline::At(end)) {
                break;
            }
            let ctrl_c = self.read_keys_with(true).1;
            while self.count > 0 {
                let key = self.pending[self.head];
                self.head = (self.head + 1) % self.pending.len();
                self.count -= 1;
                out!(self, "{DIM}{}:{NORMAL} ", self.t(Msg::KeytestKey));
                match key {
                    keys::ENTER => out!(self, "Enter"),
                    keys::BACKSPACE => out!(self, "Backspace"),
                    keys::TAB => out!(self, "Tab"),
                    keys::CTRL_D => out!(self, "Ctrl+D"),
                    keys::CTRL_L => out!(self, "Ctrl+L"),
                    keys::UP => out!(self, "Up"),
                    keys::DOWN => out!(self, "Down"),
                    keys::LEFT => out!(self, "Left"),
                    keys::RIGHT => out!(self, "Right"),
                    keys::ESCAPE => out!(self, "Esc"),
                    keys::HOME => out!(self, "Home"),
                    keys::END => out!(self, "End"),
                    keys::INSERT => out!(self, "Insert"),
                    keys::DELETE => out!(self, "Delete"),
                    k if (1..=26).contains(&k.wrapping_sub(keys::CTRL)) => {
                        let letter = char::from(b'@' + (k - keys::CTRL) as u8);
                        out!(self, "Ctrl+{letter}");
                    }
                    k => match char::from_u32(k) {
                        Some(c) => out!(self, "'{c}' U+{k:04X}"),
                        None => out!(self, "{k:#x}"),
                    },
                }
                out!(self, "\n");
            }
            self.out.flush();
            if ctrl_c {
                break;
            }
        }
        let _ = launch::keytest(launcher, 0);
        out!(self, "{}\n", self.t(Msg::KeytestEnd));
    }

    /// `locale`: the shell's language, the keyboard layout and the time zone.
    pub(super) fn locale(&mut self, args: &str) {
        let zone = self.zone();
        if json_flag(args).0 {
            let mut code = [0u8; 8];
            let n = self
                .launcher
                .and_then(|l| launch::keymap(l, None, &mut code).ok())
                .unwrap_or(0);
            let keymap = core::str::from_utf8(&code[..n]).unwrap_or("");
            let lang = self.lang.code();
            return self.json(|j| {
                j.begin_obj()
                    .field_str("lang", lang)
                    .field_str("keymap", keymap)
                    .field_str("timezone", zone.name())
                    .end_obj();
            });
        }
        out!(
            self,
            "{} {} ({})\n",
            self.t(Msg::Language),
            self.lang.native_name(),
            self.lang.code()
        );
        if let Some(launcher) = self.launcher()
            && let Some((code, n)) = self.current_keymap(launcher, None)
        {
            self.print_keymap(core::str::from_utf8(&code[..n]).unwrap_or("?"));
        }
        let name = match zone {
            Zone::UTC => self.t(Msg::TimeZoneUtc),
            zone => zone.name(),
        };
        out!(self, "{} {name}\n", self.t(Msg::TimeZone));
    }
}
