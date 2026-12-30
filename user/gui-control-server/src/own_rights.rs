// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the user lets each of Toren's own apps do (ADR-0065, "What an app may do"), and which of them are open. The worker for
//! installed apps ([`crate::installed_worker`]) keeps the choices on the disk and tells the services.
#![forbid(unsafe_code)]

use crate::apps::{APPS, asks};
use crate::slots::Slots;
use toren_gui_proto::installed::rights;

/// More than there are apps.
const MOST: usize = 64;
const _: () = assert!(APPS.len() <= MOST);

/// One that is open.
struct Runs {
    /// In [`APPS`].
    app: usize,
    /// Its process handle's number, by which the desktop knows that it has ended.
    process: u32,
    /// The numbers by which the network and the sound service know it.
    badges: [u64; 2],
    /// What the services think that it has when they are told nothing.
    begins: u8,
    /// What it has now.
    now: u8,
    ended: bool,
}

/// Something to tell the services: the app with these badges has these rights from now on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    at: usize,
    pub app: usize,
    pub badges: [u64; 2],
    pub has: u8,
}

pub struct OwnRights {
    /// What the user has chosen for each in [`APPS`]. `None`: not known yet.
    chosen: [Option<u8>; MOST],
    running: Slots<Option<Runs>>,
}

/// The place in [`APPS`] of the app `id`, if it is one of those and asks for something.
fn place(id: &str) -> Option<usize> {
    APPS.iter().position(|app| app.id == id && asks(app) != 0)
}

impl OwnRights {
    pub const fn new() -> Self {
        Self {
            chosen: [None; MOST],
            running: Slots::new(),
        }
    }

    /// What the app asks for, and what it has of that. Nothing until that is known. `None`: it is not one of those.
    pub fn of(&self, id: &str) -> Option<[u8; 2]> {
        let at = place(id)?;
        Some([asks(&APPS[at]), self.has(at)])
    }

    fn has(&self, at: usize) -> u8 {
        self.chosen[at].unwrap_or(0) & APPS.get(at).map_or(0, asks)
    }

    /// Whether the app at `at` in [`APPS`] is to begin without the internet that it asks for.
    pub fn is_without_internet(&self, at: usize) -> bool {
        let asks = APPS.get(at).map_or(0, asks);
        asks & !self.has(at) & rights::INTERNET != 0
    }

    /// An app of which nothing is known yet.
    pub fn unknown(&self) -> Option<&'static str> {
        let mut apps = APPS.iter().zip(&self.chosen);
        let unknown = apps.find(|(app, chosen)| asks(app) != 0 && chosen.is_none());
        unknown.map(|(app, _)| app.id)
    }

    /// The user has chosen this for the app `id`. `false`: it is not one of those here.
    pub fn choose(&mut self, id: &str, has: u8) -> bool {
        let at = place(id);
        if let Some(at) = at {
            self.chosen[at] = Some(has);
        }
        at.is_some()
    }

    /// The app at `app` in [`APPS`] has started. `false`: there is no memory to follow it.
    pub fn starts(
        &mut self,
        app: usize,
        process: u32,
        badges: [u64; 2],
        without_internet: bool,
    ) -> bool {
        if badges == [0; 2] {
            return true;
        }
        let free = self.running.iter().position(Option::is_none);
        let free = free.unwrap_or(self.running.len());
        if self.running.make_room(free + 1).is_err() {
            return false;
        }
        let off = if without_internet {
            rights::INTERNET
        } else {
            0
        };
        let begins = APPS.get(app).map_or(0, asks) & !off;
        self.running[free] = Some(Runs {
            app,
            process,
            badges,
            begins,
            now: begins,
            ended: false,
        });
        true
    }

    pub fn ends(&mut self, process: u32) {
        let mut running = self.running.iter_mut().flatten();
        if let Some(runs) = running.find(|runs| runs.process == process && !runs.ended) {
            runs.ended = true;
        }
    }

    /// The next that the services are to be told. After an app's end they are told that it is as in the beginning, which has them
    /// forget it.
    pub fn next(&mut self) -> Option<Change> {
        for at in 0..self.running.len() {
            let Some(runs) = &self.running[at] else {
                continue;
            };
            let has = match runs.ended {
                true => runs.begins,
                // Until it is known what the user has chosen, it has what it began with.
                false if self.chosen[runs.app].is_none() => runs.now,
                false => self.has(runs.app),
            };
            if has != runs.now {
                return Some(Change {
                    at,
                    app: runs.app,
                    badges: runs.badges,
                    has,
                });
            }
            if runs.ended {
                self.running[at] = None;
            }
        }
        None
    }

    /// They have been told. Also if they did not take it: then the user is told so, and it is not tried for ever.
    pub fn told(&mut self, change: Change) {
        if let Some(Some(runs)) = self.running.get_mut(change.at) {
            runs.now = change.has;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rights::{INTERNET, SOUND};

    /// The app that asks for this alone in its manifest.
    fn app(right: u8) -> &'static str {
        APPS.iter().find(|app| asks(app) == right).unwrap().id
    }

    fn at(id: &str) -> usize {
        place(id).unwrap()
    }

    #[test]
    fn only_apps_that_ask_are_looked_up_and_have_nothing_until_then() {
        let mut own = OwnRights::new();
        assert_eq!(own.of(app(0)), None);
        assert_eq!(own.of(app(INTERNET)), Some([INTERNET, 0]));
        assert!(own.is_without_internet(at(app(INTERNET))));
        assert!(!own.is_without_internet(at(app(SOUND))));
        let mut looked = 0;
        while let Some(id) = own.unknown() {
            assert!(own.choose(id, INTERNET | SOUND));
            looked += 1;
        }
        assert_eq!(looked, APPS.iter().filter(|app| asks(app) != 0).count());
        assert_eq!(own.of(app(INTERNET)), Some([INTERNET, INTERNET]));
        assert_eq!(own.of(app(SOUND)), Some([SOUND, SOUND]));
        assert!(!own.is_without_internet(at(app(INTERNET))) && !own.choose(app(0), 0));
    }

    #[test]
    fn an_open_app_follows_every_choice_and_is_forgotten_at_its_end() {
        let mut own = OwnRights::new();
        own.choose(app(INTERNET), INTERNET);
        assert!(own.starts(at(app(INTERNET)), 1, [5, 0], false));
        assert!(own.starts(at(app(INTERNET)), 2, [6, 0], true));
        // The one that began without gets it.
        let change = own.next().unwrap();
        assert_eq!((change.badges, change.has), ([6, 0], INTERNET));
        own.told(change);
        assert_eq!(own.next(), None);

        own.choose(app(INTERNET), 0);
        for badge in [5, 6] {
            let change = own.next().unwrap();
            assert_eq!((change.badges, change.has), ([badge, 0], 0));
            own.told(change);
        }
        assert_eq!(own.next(), None);

        // The services forget one that has what it began with.
        own.ends(1);
        let change = own.next().unwrap();
        assert_eq!((change.badges, change.has), ([5, 0], INTERNET));
        own.told(change);
        assert_eq!(own.next(), None);
        own.ends(2);
        assert_eq!(own.next(), None);
        assert!(own.running.iter().all(Option::is_none));
    }

    #[test]
    fn an_app_that_starts_before_the_choice_is_known_waits_for_it() {
        let mut own = OwnRights::new();
        let is_without = own.is_without_internet(at(app(INTERNET)));
        assert!(own.starts(at(app(INTERNET)), 1, [5, 0], is_without));
        assert!(own.starts(at(app(SOUND)), 2, [0, 7], false));
        assert_eq!(own.next(), None);
        own.choose(app(SOUND), 0);
        let change = own.next().unwrap();
        assert_eq!((change.badges, change.has), ([0, 7], 0));
        own.told(change);
        own.choose(app(INTERNET), INTERNET);
        assert_eq!(own.next().map(|change| change.has), Some(INTERNET));
    }
}
