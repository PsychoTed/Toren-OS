// SPDX-License-Identifier: MIT OR Apache-2.0
//! Apps that stopped unexpectedly (DOS-202). The kernel's session launcher
//! hands the desktop a READ-only `process` handle with every app it starts
//! (ABI 0.40). The desktop binds each to [`APP_ENDED`] and, once the app
//! has ended with a fault, a bad return address or the panic exit code,
//! shows a short notice: "<App> stopped unexpectedly". The notice names the
//! app only; the addresses stay in the kernel's event log (`log`).
#![forbid(unsafe_code)]

use crate::slots::Slots;
use libtoren::ExitStatus;

/// The notice's message: `{ $app }` is the app's menu label.
pub const MESSAGE: &str = "app-stopped-unexpectedly";
/// Where the build script puts `{ $app }` in the compiled text.
pub const APP_MARK: char = '\u{1}';
/// The notice's text buffer: a label and a sentence, cut beyond it.
pub const TEXT_MAX: usize = 160;
/// How long the notice shows.
#[cfg_attr(test, allow(dead_code))]
pub const NOTICE_NS: u64 = 6_000_000_000;

/// Whether an app that ended this way crashed (a normal exit, an error exit
/// and a kill do not count).
pub fn unexpected(status: ExitStatus) -> bool {
    match status {
        ExitStatus::Faulted(_) | ExitStatus::BadReturnAddress => true,
        ExitStatus::Exited(code) => code == libtoren::PANIC_EXIT_CODE,
        ExitStatus::Killed | ExitStatus::Unknown(_) => false,
    }
}

/// The notice text: `template` (the message in the selected language) with
/// the app's label in place of [`APP_MARK`]. A template without the mark
/// shows as it is; text beyond [`TEXT_MAX`] bytes is cut at a character.
pub fn text<'a>(template: &str, app: &str, buf: &'a mut [u8; TEXT_MAX]) -> &'a str {
    let mut len = 0;
    let (head, tail) = template.split_once(APP_MARK).unwrap_or((template, ""));
    let parts: [&str; 3] = if template.contains(APP_MARK) {
        [head, app, tail]
    } else {
        [template, "", ""]
    };
    for part in parts {
        let mut n = part.len().min(TEXT_MAX - len);
        while !part.is_char_boundary(n) {
            n -= 1;
        }
        buf[len..len + n].copy_from_slice(&part.as_bytes()[..n]);
        len += n;
    }
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

/// The apps the desktop watches: a handle and the app's index in
/// `apps::APPS`. `H` is the handle type (a test uses plain numbers).
pub struct Watch<H> {
    entries: Slots<Option<(H, usize)>>,
}

impl<H> Default for Watch<H> {
    fn default() -> Self {
        Self {
            entries: Slots::new(),
        }
    }
}

impl<H> Watch<H> {
    /// Keep `handle` for app `app`. Returns it back when there is no memory
    /// for one more.
    pub fn add(&mut self, handle: H, app: usize) -> Result<(), H> {
        let free = self.entries.iter().position(Option::is_none);
        let free = free.unwrap_or(self.entries.len());
        if self.entries.make_room(free + 1).is_err() {
            return Err(handle);
        }
        self.entries[free] = Some((handle, app));
        Ok(())
    }

    /// Drop every app that has ended, as `status` reads it, and return the
    /// last one that crashed. An app whose status cannot be read is dropped
    /// too: its handle is no use any more.
    pub fn collect(
        &mut self,
        mut status: impl FnMut(&H) -> Result<Option<ExitStatus>, libtoren::Error>,
    ) -> Option<usize> {
        let mut crashed = None;
        for entry in self.entries.iter_mut() {
            let Some((handle, app)) = entry else {
                continue;
            };
            match status(handle) {
                Ok(None) => {}
                Ok(Some(ended)) => {
                    if unexpected(ended) {
                        crashed = Some(*app);
                    }
                    *entry = None;
                }
                Err(_) => *entry = None,
            }
        }
        crashed
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.iter().flatten().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libtoren::Error;

    #[test]
    fn only_faults_bad_returns_and_panics_are_crashes() {
        assert!(unexpected(ExitStatus::Faulted(14)));
        assert!(unexpected(ExitStatus::BadReturnAddress));
        assert!(unexpected(ExitStatus::Exited(101)));
        assert!(!unexpected(ExitStatus::Exited(0)));
        assert!(!unexpected(ExitStatus::Exited(1)));
        assert!(!unexpected(ExitStatus::Exited(2)));
        assert!(!unexpected(ExitStatus::Killed));
        assert!(!unexpected(ExitStatus::Unknown(9 << 32)));
    }

    #[test]
    fn the_label_takes_the_mark_and_long_text_is_cut_at_a_character() {
        let mut buf = [0; TEXT_MAX];
        assert_eq!(
            text("\u{1} stopped unexpectedly", "Calculator", &mut buf),
            "Calculator stopped unexpectedly"
        );
        assert_eq!(
            text("\u{1} avslutades oväntat", "Miniräknare", &mut buf),
            "Miniräknare avslutades oväntat"
        );
        assert_eq!(
            text("L'app \u{1} s'est arrêtée", "X", &mut buf),
            "L'app X s'est arrêtée"
        );
        assert_eq!(text("no mark", "X", &mut buf), "no mark");
        let long = "ä".repeat(TEXT_MAX);
        let cut = text("\u{1}!", &long, &mut buf);
        assert!(cut.len() <= TEXT_MAX && cut.chars().all(|c| c == 'ä'));
    }

    #[test]
    fn ended_apps_leave_the_watch_and_only_a_crash_is_reported() {
        let mut watch = Watch::default();
        for (handle, app) in [(10, 1), (11, 2), (12, 3), (13, 4)] {
            watch.add(handle, app).unwrap();
        }
        let status = |h: &u32| match h {
            10 => Ok(None),
            11 => Ok(Some(ExitStatus::Exited(0))),
            12 => Ok(Some(ExitStatus::Faulted(14))),
            _ => Err(Error::InvalidHandle),
        };
        assert_eq!(watch.collect(status), Some(3));
        assert_eq!(watch.len(), 1);
        assert_eq!(
            watch.collect(|_| Ok(Some(ExitStatus::Exited(101)))),
            Some(1)
        );
        assert_eq!(watch.len(), 0);
        assert_eq!(watch.collect(|_| unreachable!()), None);
    }

    #[test]
    fn the_message_has_the_app_mark_once() {
        let english = crate::i18n::text(MESSAGE);
        assert_eq!(english.matches(APP_MARK).count(), 1);
        let mut buf = [0; TEXT_MAX];
        assert_eq!(
            text(english, "Echo Grid", &mut buf),
            "Echo Grid stopped unexpectedly"
        );
    }

    #[test]
    fn many_apps_are_watched_and_an_ended_one_leaves_its_place() {
        let mut watch = Watch::default();
        for n in 0..100 {
            watch.add(n, n).unwrap();
        }
        let status = |h: &usize| Ok((*h < 50).then_some(ExitStatus::Exited(0)));
        assert_eq!(watch.collect(status), None);
        assert_eq!((watch.len(), watch.entries.len()), (50, 100));
        watch.add(200, 7).unwrap();
        assert_eq!((watch.len(), watch.entries.len()), (51, 100));
    }
}
