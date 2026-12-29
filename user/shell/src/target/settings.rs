// SPDX-License-Identifier: MIT OR Apache-2.0
//! `theme` and `settings` (ADR-0028 section 7, item 5): typed values from
//! the settings service over the `settings` capability. The shell has the
//! same reach as the GUI terminal: it cannot write desktop layout keys,
//! which only the compositor's own endpoint accepts.

use super::{BRIGHT, DIM, GREEN, NORMAL, RED, Shell, YELLOW};
use crate::text::{Lang, Msg};
use core::fmt::Write;
use libtoren::{Deadline, Endpoint, clock_get, launch};
use toren_settings::{Batch, Client, ClientError, Key, MAX_BATCH, Scope, Status, Theme, Value};
use toren_settings::{HardwareClock, Language, Zone};
use toren_settings::{ThemeId, ThemeOp, ThemeResult};

macro_rules! out {
    ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
}

/// A save writes a file and renames it; leave room for a slow disk.
pub(super) const SAVE_NS: u64 = 9_000_000_000;
const GET_NS: u64 = 1_000_000_000;

impl Shell {
    fn settings_client(&mut self) -> Option<Client> {
        let client = self.settings.map(|handle| Client(Endpoint(handle)));
        if client.is_none() {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoSettings));
        }
        client
    }

    /// The user's time zone; UTC without the settings service.
    pub(super) fn zone(&self) -> Zone {
        match self.setting(Key::TimeZone) {
            Some(Value::TimeZone(zone)) => zone,
            _ => Zone::UTC,
        }
    }

    /// Whether the user says that the computer's own clock shows local time (ADR-0057).
    pub(super) fn local_rtc(&self) -> bool {
        self.setting(Key::HardwareClock) == Some(Value::HardwareClock(HardwareClock::Local))
    }

    fn setting(&self, key: Key) -> Option<Value> {
        let client = Client(Endpoint(self.settings?));
        let (value, _) = client.get(key, Self::deadline(GET_NS)).ok()?;
        Some(value)
    }

    pub(super) fn deadline(ns: u64) -> Deadline {
        clock_get().map_or(Deadline::Now, |now| Deadline::At(now.saturating_add(ns)))
    }

    fn save(&mut self, client: Client, value: Value, done: Msg) -> bool {
        self.save_values(client, core::slice::from_ref(&value), done)
    }

    fn save_values(&mut self, client: Client, values: &[Value], done: Msg) -> bool {
        if values.iter().any(|v| v.key().scope() == Scope::Desktop) {
            out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SettingsDesktopOnly));
            return false;
        }
        let result = match values {
            [value] => client.set(*value, Self::deadline(SAVE_NS)),
            _ => match Batch::new(values) {
                Ok(batch) => client.set_batch(batch, Self::deadline(SAVE_NS)),
                Err(_) => {
                    self.settings_usage();
                    return false;
                }
            },
        };
        match result {
            Ok(_) => {
                for value in values {
                    out!(
                        self,
                        "{GREEN}{}{NORMAL} {} = {value}\n",
                        self.t(done),
                        value.key().name()
                    );
                    if let Value::HardwareLog(on) = *value
                        && let Err(e) = self.hardware_log(on)
                    {
                        out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::HwLogFailed));
                    }
                }
                true
            }
            Err(ClientError::Service(status @ (Status::Contrast | Status::ReservedColour))) => {
                let msg = if status == Status::Contrast {
                    Msg::ThemeContrast
                } else {
                    Msg::ThemeReserved
                };
                out!(self, "{RED}{}{NORMAL}\n", self.t(msg));
                false
            }
            Err(ClientError::Service(Status::Asks)) => {
                out!(self, "{YELLOW}{}{NORMAL}\n", self.t(Msg::SettingsAsks));
                false
            }
            Err(e) => {
                out!(
                    self,
                    "{RED}{}: {e:?}{NORMAL}\n",
                    self.t(Msg::SettingsFailed)
                );
                false
            }
        }
    }

    fn theme_file(&mut self, op: ThemeOp, name: &str) {
        let Some(id) = ThemeId::new(name) else {
            out!(self, "{RED}{} {name}{NORMAL}\n", self.t(Msg::UnknownTheme));
            return;
        };
        let Some(client) = self.settings_client() else {
            return;
        };
        let report = match client.theme_file(op, id, Self::deadline(SAVE_NS)) {
            Ok(r) => r,
            Err(e) => {
                out!(
                    self,
                    "{RED}{}: {e:?}{NORMAL}\n",
                    self.t(Msg::SettingsFailed)
                );
                return;
            }
        };
        for (i, (section, key)) in toren_settings::RESERVED_FIELDS.iter().enumerate() {
            if report.unused & (1 << i) != 0 {
                out!(self, "{} {section}.{key}\n", self.t(Msg::ThemeUnused));
            }
        }
        for (key, value) in [
            Key::CornerRadius.name(),
            Key::GlassOpacity.name(),
            "shape.panel_height",
        ]
        .into_iter()
        .zip(report.clamped)
        {
            if let Some(value) = value {
                out!(self, "{} {} = {value}\n", self.t(Msg::ThemeClamped), key);
            }
        }
        for (fg, bg) in report.failures() {
            out!(self, "  {fg} / {bg}\n");
        }
        let msg = match report.result {
            ThemeResult::Ok => match op {
                ThemeOp::Apply => Msg::ThemeApplied,
                ThemeOp::Try => Msg::ThemeTried,
                ThemeOp::Check => Msg::ThemeChecked,
                ThemeOp::Export(_) => Msg::ThemeExported,
                ThemeOp::Delete => Msg::ThemeDeleted,
                ThemeOp::Replace => Msg::ThemeReplaced,
            },
            ThemeResult::Storage => Msg::SettingsFailed,
            ThemeResult::Invalid if report.line == 0 => Msg::ThemeMalformed,
            ThemeResult::Invalid => {
                out!(
                    self,
                    "{RED}{} {}{NORMAL}\n",
                    self.t(Msg::ThemeInvalid),
                    report.line
                );
                return;
            }
            ThemeResult::Missing if matches!(op, ThemeOp::Apply | ThemeOp::Try) => {
                Msg::UnknownTheme
            }
            ThemeResult::Missing => Msg::ThemeMissing,
            ThemeResult::Full => Msg::ThemeFull,
            ThemeResult::Exists => Msg::ThemeExists,
            ThemeResult::Reserved => Msg::ThemeReserved,
            ThemeResult::Contrast => Msg::ThemeContrast,
        };
        let colour = if report.result == ThemeResult::Ok {
            GREEN
        } else {
            RED
        };
        out!(self, "{colour}{}{NORMAL} {name}\n", self.t(msg));
    }

    pub(super) fn theme(&mut self, args: &str) {
        let mut words = args.split_whitespace();
        let value = match (words.next(), words.next(), words.next()) {
            (Some("export"), Some(id), None) => return self.theme_file(ThemeOp::Export(None), id),
            (Some("export"), Some(base), Some(id)) if words.next().is_none() => {
                let Some(Value::Theme(theme)) = Key::Theme.parse(base) else {
                    out!(self, "{RED}{} {base}{NORMAL}\n", self.t(Msg::UnknownTheme));
                    return;
                };
                return self.theme_file(ThemeOp::Export(Some(theme)), id);
            }
            (Some("delete"), Some(id), None) => return self.theme_file(ThemeOp::Delete, id),
            (Some("replace"), Some(id), None) => return self.theme_file(ThemeOp::Replace, id),
            (Some("check"), Some(id), None) => return self.theme_file(ThemeOp::Check, id),
            (None | Some("list"), None, None) => {
                let Some(client) = self.settings_client() else {
                    return;
                };
                let current = match client.get(Key::Theme, Self::deadline(GET_NS)) {
                    Ok((Value::Theme(theme), _)) => Some(theme),
                    _ => None,
                };
                for theme in Theme::ALL {
                    let mark = if Some(theme) == current { "*" } else { " " };
                    out!(self, "{mark} {BRIGHT}{}{NORMAL}\n", theme.name());
                }
                let deadline = Self::deadline(SAVE_NS);
                let mut start = 0;
                let mut printed = false;
                loop {
                    let Ok(page) = client.theme_list(start, deadline) else {
                        out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::SettingsFailed));
                        return;
                    };
                    for id in page.ids.iter().flatten() {
                        if !printed {
                            out!(self, "{}\n", self.t(Msg::ThemeSaved));
                            printed = true;
                        }
                        out!(self, "  {}\n", id.name());
                    }
                    if page.next == 0 {
                        break;
                    }
                    start = page.next;
                }
                return;
            }
            (Some("set"), Some(name), None) => match Key::Theme.parse(name) {
                Some(value) => value,
                None => return self.theme_file(ThemeOp::Apply, name),
            },
            // On trial for 15 seconds; the desktop asks whether to keep it.
            (Some("try"), Some(name), None) => {
                let Some(Value::Theme(theme)) = Key::Theme.parse(name) else {
                    return self.theme_file(ThemeOp::Try, name);
                };
                let Some(client) = self.settings_client() else {
                    return;
                };
                match client.try_theme(theme, Self::deadline(SAVE_NS)) {
                    Ok(_) => out!(self, "{GREEN}{}{NORMAL} {name}\n", self.t(Msg::ThemeTried)),
                    Err(e) => out!(
                        self,
                        "{RED}{}: {e:?}{NORMAL}\n",
                        self.t(Msg::SettingsFailed)
                    ),
                }
                return;
            }
            (Some("reset"), None, None) => {
                let Some(client) = self.settings_client() else {
                    return;
                };
                match client.reset_theme(Self::deadline(SAVE_NS)) {
                    Ok(_) => out!(
                        self,
                        "{GREEN}{}{NORMAL} theme.selected = night\n",
                        self.t(Msg::SettingsReset)
                    ),
                    Err(e) => out!(
                        self,
                        "{RED}{}: {e:?}{NORMAL}\n",
                        self.t(Msg::SettingsFailed)
                    ),
                }
                return;
            }
            _ => {
                out!(
                    self,
                    "{}: theme [list | set <name> | try <name> | reset | export [base] <id> | check <id> | replace <id> | delete <id>]\n",
                    self.t(Msg::Usage)
                );
                return;
            }
        };
        let Some(client) = self.settings_client() else {
            return;
        };
        self.save(client, value, Msg::SettingsSaved);
    }

    pub(super) fn settings_cmd(&mut self, args: &str) {
        let mut words = args.split_whitespace();
        if words.clone().next() == Some("set")
            && words.clone().nth(1).is_some_and(|s| s.contains('='))
        {
            let mut values = [Value::Theme(Theme::Night); MAX_BATCH];
            let mut count = 0;
            for pair in words.skip(1) {
                let Some((name, text)) = pair.split_once('=') else {
                    return self.settings_usage();
                };
                // All ten roles must fit the 200-byte interactive line.
                let Some(key) = Key::from_name(name).or_else(|| {
                    Key::ALL
                        .into_iter()
                        .find(|k| k.name().strip_prefix("theme.override.") == Some(name))
                }) else {
                    return self.settings_usage();
                };
                let Some(slot) = values.get_mut(count) else {
                    return self.settings_usage();
                };
                let Some(value) = parse_setting(key, text) else {
                    out!(self, "{RED}{} {text}{NORMAL}\n", self.t(Msg::InvalidValue));
                    return;
                };
                *slot = value;
                count += 1;
            }
            if let Some(client) = self.settings_client() {
                self.save_values(client, &values[..count], Msg::SettingsSaved);
            }
            return;
        }
        let (action, name, value) = (words.next(), words.next(), words.next());
        if words.next().is_some() {
            return self.settings_usage();
        }
        if matches!(action, None | Some("list")) && name.is_none() {
            let Some(client) = self.settings_client() else {
                return;
            };
            for key in Key::ALL {
                match client.get(key, Self::deadline(GET_NS)) {
                    Ok((value, _)) => {
                        let changed = value != key.default_value();
                        let mark = if changed { "*" } else { " " };
                        out!(self, "{mark} {} = {BRIGHT}{value}{NORMAL}\n", key.name());
                    }
                    Err(e) => out!(self, "  {} {RED}{e:?}{NORMAL}\n", key.name()),
                }
            }
            out!(self, "{DIM}{}{NORMAL}\n", self.t(Msg::SettingsChangedMark));
            return;
        }
        let (Some(action), Some(name)) = (action, name) else {
            return self.settings_usage();
        };
        let Some(key) = Key::from_name(name) else {
            out!(
                self,
                "{RED}{} {name}{NORMAL}\n",
                self.t(Msg::UnknownSetting)
            );
            return;
        };
        match (action, value) {
            ("get", None) => {
                let Some(client) = self.settings_client() else {
                    return;
                };
                match client.get(key, Self::deadline(GET_NS)) {
                    Ok((value, _)) => out!(self, "{value}\n"),
                    Err(e) => out!(
                        self,
                        "{RED}{}: {e:?}{NORMAL}\n",
                        self.t(Msg::SettingsFailed)
                    ),
                }
            }
            ("set", Some(text)) => {
                let Some(value) = parse_setting(key, text) else {
                    out!(self, "{RED}{} {text}{NORMAL}\n", self.t(Msg::InvalidValue));
                    return;
                };
                let Some(client) = self.settings_client() else {
                    return;
                };
                self.save(client, value, Msg::SettingsSaved);
            }
            ("reset", None) => {
                let Some(client) = self.settings_client() else {
                    return;
                };
                self.save(client, key.default_value(), Msg::SettingsReset);
            }
            _ => self.settings_usage(),
        }
    }

    fn settings_usage(&mut self) {
        out!(
            self,
            "{}: settings [list] | get <key> | set <key> <value> | set key=value [...] | reset <key>\n",
            self.t(Msg::Usage)
        );
    }

    /// Follow a language and a keyboard layout chosen elsewhere, such as in the Settings app. The
    /// layout is the kernel's, for the text console and for what starts from here.
    pub(super) fn follow_settings(&mut self) {
        let (Some(Value::Language(language)), Some(Value::Keymap(keymap))) =
            (self.setting(Key::Language), self.setting(Key::Keymap))
        else {
            return;
        };
        if language != self.followed.0 {
            self.followed.0 = language;
            match language {
                Language::English => self.lang = Lang::En,
                Language::Swedish => self.lang = Lang::Sv,
                Language::Auto => {}
            }
        }
        if keymap != self.followed.1 {
            self.followed.1 = keymap;
            if let (Some(launcher), Some(code)) = (self.launcher, keymap.code()) {
                let mut now = [0; 8];
                let len = launch::keymap(launcher, None, &mut now).unwrap_or(0);
                if &now[..len] != code.as_bytes() {
                    let _ = launch::keymap(launcher, Some(code), &mut now);
                }
            }
        }
    }

    /// `lang <code>` and `keymap <code>` also save the choice, quietly: a console
    /// without the service still switches for this session.
    pub(super) fn save_choice(&mut self, key: Key, code: &str) {
        let (Some(handle), Some(value)) = (self.settings, key.parse(code)) else {
            return;
        };
        if Client(Endpoint(handle))
            .set(value, Self::deadline(SAVE_NS))
            .is_err()
        {
            out!(self, "{DIM}{}{NORMAL}\n", self.t(Msg::SettingsFailed));
        }
    }
}

fn parse_setting(key: Key, text: &str) -> Option<Value> {
    let text = if key.quoted() {
        text.strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(text)
    } else {
        text
    };
    key.parse(text)
}
