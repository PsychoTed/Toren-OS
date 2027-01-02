// SPDX-License-Identifier: MIT OR Apache-2.0
//! The shell without a console: the log worker (ADR-0046 section 5, `kernel/src/log_worker.rs`).
//! It turns the hardware log on or off, saves the logs and saves the settings of the clock
//! (ADR-0057), the language, the keyboard layout and the look for updates (ADR-0058) for the Settings app, which can do none of it and gets no line of the logs. A file it saves is the one of `log save`.

use super::{Shell, arg};
use libtoren::{Deadline, Endpoint, Error, Handle, Message, Notification, startup::Startup};
use libtoren::{clock_get, sysinfo::kind};
use toren_settings::logs::{Answer, MESSAGE_BYTES, Name, Protected, Request, Trouble};
use toren_settings::{
    Barrier, Batch, Branches, Client, ClientError, Key, NetworkCards, Status, Threads, Value,
};

/// As for the shell's own settings: a save writes a file and renames it.
const SETTINGS_NS: u64 = 9_000_000_000;

pub fn run(startup: &Startup<'_>, logs: Handle) -> u32 {
    let Ok(wake) = Notification::create() else {
        return 1;
    };
    let Some(mut shell) = Shell::new(startup, None, Notification(wake.handle())) else {
        return 1;
    };
    shell.apply_saved_log_choice(startup.args());
    // The app has ended when its sender is gone.
    u32::from(shell.serve(Endpoint(logs)) != Error::PeerDead)
}

impl Shell {
    /// Turn the hardware log off if that is the user's saved choice. The kernel asks one program
    /// per boot to do it (`hwlog=saved`).
    pub(super) fn apply_saved_log_choice(&mut self, args: &str) {
        if arg(args, "hwlog") == Some("saved")
            && let Some(settings) = self.settings
            && let Ok((Value::HardwareLog(false), _)) =
                Client(Endpoint(settings)).get(Key::HardwareLog, deadline())
        {
            let _ = self.hardware_log(false);
        }
    }

    /// Answer requests until receiving fails, and return why.
    fn serve(&mut self, endpoint: Endpoint) -> Error {
        loop {
            let mut buf = [0; MESSAGE_BYTES];
            let (mut token, request) = {
                let mut message = match Message::new(&mut buf) {
                    Ok(message) => message,
                    Err(error) => return error,
                };
                match endpoint.recv(&mut message, Deadline::Never) {
                    // The endpoint has no GRANT: a request never carries a capability.
                    Ok(token) => (token, Request::decode(message.bytes())),
                    Err(error) => return error,
                }
            };
            let (Some(request), true) = (request, token.capacity() >= MESSAGE_BYTES) else {
                // Not a request, or no room for its answer: do nothing silently.
                if let Ok(empty) = Message::new(&mut [0]) {
                    let _ = token.reply(empty);
                }
                continue;
            };
            let answer = self.answer(request);
            if let Ok(reply) = answer.message(&mut buf) {
                // An app that is gone does not stop the worker: the next `recv` does.
                let _ = token.reply(reply);
            }
        }
    }

    fn keep(&self, value: Value) -> bool {
        self.settings.is_some_and(|settings| {
            let settings = Client(Endpoint(settings));
            settings.set(value, deadline()).is_ok()
        })
    }

    /// Ask for the protections that are not `Unknown`. This worker cannot allow less protection: only the user can, in
    /// the compositor's own view.
    fn protect(
        &self,
        threads: Threads,
        barrier: Barrier,
        branches: Branches,
        cards: NetworkCards,
    ) -> Protected {
        let mut wanted = [Value::Threads(threads); 4];
        let mut count = 0;
        for (value, known) in [
            (Value::Threads(threads), threads != Threads::Unknown),
            (Value::Barrier(barrier), barrier != Barrier::Unknown),
            (Value::Branches(branches), branches != Branches::Unknown),
            (Value::NetworkCards(cards), cards != NetworkCards::Unknown),
        ] {
            if known {
                wanted[count] = value;
                count += 1;
            }
        }
        let (Some(settings), Ok(batch)) = (self.settings, Batch::new(&wanted[..count])) else {
            return Protected::No;
        };
        match Client(Endpoint(settings)).set_batch(batch, deadline()) {
            Ok(_) => Protected::Saved,
            Err(ClientError::Service(Status::Asks)) => Protected::Asks,
            Err(_) => Protected::No,
        }
    }

    fn answer(&mut self, request: Request) -> Answer {
        match request {
            Request::State => {
                Answer::State(self.log_totals(kind::HARDWARE_LOG).map(|(_, _, on)| on))
            }
            Request::Turn(on) => {
                let done = self.hardware_log(on).is_ok();
                let kept = done && self.keep(Value::HardwareLog(on));
                Answer::Turned { done, kept }
            }
            Request::Zone(zone) => Answer::Setting(self.keep(Value::TimeZone(zone))),
            Request::HardwareClock(clock) => {
                Answer::Setting(self.keep(Value::HardwareClock(clock)))
            }
            Request::Language(language) => Answer::Setting(self.keep(Value::Language(language))),
            Request::Keymap(keymap) => Answer::Setting(self.keep(Value::Keymap(keymap))),
            Request::Protection(threads, barrier, branches, cards) => {
                Answer::Protection(self.protect(threads, barrier, branches, cards))
            }
            Request::Updates(on) => Answer::Setting(self.keep(Value::UpdatesCheck(on))),
            Request::Security => Answer::Security(self.security_bits()),
            Request::Save => Answer::Save(match self.launcher.map(|l| self.write_log(l)) {
                Some(Ok((Ok(()), name))) => Name::new(name.bytes()).ok_or(Trouble::Other),
                Some(Ok((Err(reason), _))) => Err(Trouble::from_number(reason)),
                None | Some(Err(_)) => Err(Trouble::Other),
            }),
        }
    }
}

fn deadline() -> Deadline {
    clock_get().map_or(Deadline::Now, |now| {
        Deadline::At(now.saturating_add(SETTINGS_NS))
    })
}
