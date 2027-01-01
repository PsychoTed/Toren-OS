// SPDX-License-Identifier: MIT OR Apache-2.0
//! The programs in the Apps menu: Toren's own and the installed ones together, in the groups of [`Kind`] and there by name. Whoever
//! made a program says what it is, and the user can move it. The group gives a program nothing.
#![forbid(unsafe_code)]

use toren_gui_proto::installed::Kind;

use crate::apps::{APPS, App};
use crate::installed::{Icon, List, MOST};

/// One program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// One of Toren's own, in [`APPS`].
    Own(usize),
    /// An installed one, by its place in the [`List`].
    Installed(usize),
}

impl Program {
    pub fn id(self, apps: &List) -> &str {
        match self {
            Self::Own(index) => APPS.get(index).map_or("", |app| app.id),
            Self::Installed(index) => apps.id(index),
        }
    }

    pub fn icon(self, apps: &List) -> Icon {
        match self {
            Self::Own(index) => u8::try_from(index).map_or(Icon::Missing, Icon::Own),
            Self::Installed(index) => apps.icon(index),
        }
    }

    pub fn name(self, apps: &List) -> &str {
        match self {
            Self::Own(index) => APPS
                .get(index)
                .map_or("", |app| crate::i18n::text(app.label)),
            Self::Installed(index) => apps.name(index),
        }
    }
}

const ROOM: usize = APPS.len() + MOST;
/// Set in a place for an installed program. The rest is its number.
const INSTALLED: u16 = 1 << 15;
const _: () = assert!(ROOM < INSTALLED as usize);

/// Where each program is.
pub struct Programs {
    places: [u16; ROOM],
    /// Where each group ends, and the next begins.
    ends: [usize; Kind::ALL.len()],
}

impl Programs {
    pub const EMPTY: Self = Self {
        places: [0; ROOM],
        ends: [0; Kind::ALL.len()],
    };

    /// Put those that are in the menu in their groups. `own`: the first of [`APPS`].
    pub fn arrange(&mut self, own: &[App], apps: &List, kind: impl Fn(Program) -> Kind) {
        let setup = crate::apps::setup();
        let own = (0..own.len().min(APPS.len())).filter(|&index| Some(index as u32) != setup);
        let own = own.map(Program::Own);
        let all = || own.clone().chain((0..apps.len()).map(Program::Installed));
        let mut end = 0;
        for (group, place) in Kind::ALL.into_iter().zip(&mut self.ends) {
            let start = end;
            for program in all().filter(|&program| kind(program) == group) {
                self.places[end] = match program {
                    Program::Own(index) => index as u16,
                    Program::Installed(index) => index as u16 | INSTALLED,
                };
                end += 1;
            }
            *place = end;
            self.places[start..end].sort_unstable_by(|&a, &b| {
                let (a, b) = (program(a), program(b));
                let lower = |own: Program| own.name(apps).chars().flat_map(char::to_lowercase);
                let names = lower(a).cmp(lower(b));
                names.then_with(|| a.id(apps).cmp(b.id(apps)))
            });
        }
    }

    fn places(&self, kind: Kind) -> &[u16] {
        let group = Kind::ALL.iter().position(|own| *own == kind).unwrap_or(0);
        let start = group.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.places[start..self.ends[group]]
    }

    /// How many a group has.
    pub fn count(&self, kind: Kind) -> usize {
        self.places(kind).len()
    }

    pub fn at(&self, kind: Kind, row: usize) -> Option<Program> {
        self.places(kind).get(row).copied().map(program)
    }

    pub fn row_of(&self, kind: Kind, own: Program) -> Option<usize> {
        self.places(kind)
            .iter()
            .position(|&place| program(place) == own)
    }
}

fn program(place: u16) -> Program {
    match place & INSTALLED {
        0 => Program::Own(place.into()),
        _ => Program::Installed((place & !INSTALLED).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toren_gui_proto::installed::Name;

    fn kind(program: Program) -> Kind {
        match program {
            Program::Own(index) => Kind::of(APPS[index].category),
            Program::Installed(index) => [Kind::Game, Kind::Program][index % 2],
        }
    }

    #[test]
    fn all_are_there_once_and_in_the_order_of_their_names() {
        let mut list = Box::new(List::EMPTY);
        for name in ["Zoo", "ahead", "Äpplet", "Mines"] {
            let id = format!("org.example.{name}");
            assert!(list.add(&id, &Name::clean(name).unwrap(), false, [0; 2]));
        }
        let mut programs = Programs::EMPTY;
        assert_eq!(programs.count(Kind::Game), 0);
        programs.arrange(APPS, &list, kind);
        let mut count = 0;
        for group in Kind::ALL {
            let names: Vec<_> = (0..programs.count(group))
                .map(|row| {
                    let program = programs.at(group, row).unwrap();
                    assert_eq!(kind(program), group);
                    assert_eq!(programs.row_of(group, program), Some(row));
                    program.name(&list).to_lowercase()
                })
                .collect();
            assert!(names.is_sorted(), "{names:?}");
            assert_eq!(programs.at(group, names.len()), None);
            count += names.len();
        }
        // The window that installs Toren has a place of its own.
        assert_eq!(count, APPS.len() - 1 + list.len());
        programs.arrange(&[], &list, kind);
        let of = |group| {
            let all = (0..programs.count(group)).filter_map(|row| programs.at(group, row));
            all.map(|program| program.name(&list)).collect::<Vec<_>>()
        };
        assert_eq!(of(Kind::Game), ["Zoo", "Äpplet"]);
        assert_eq!(of(Kind::Program), ["ahead", "Mines"]);
    }

    #[test]
    fn there_is_room_for_all() {
        let mut list = Box::new(List::EMPTY);
        for index in 0..MOST {
            let name = Name::clean("A").unwrap();
            assert!(list.add(&format!("a.b{index}"), &name, false, [0; 2]));
        }
        let mut programs = Programs::EMPTY;
        programs.arrange(APPS, &list, |_| Kind::Tool);
        assert_eq!(programs.count(Kind::Tool), ROOM - 1);
        assert_eq!(programs.count(Kind::Program), 0);
    }
}
