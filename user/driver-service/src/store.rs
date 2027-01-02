// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the service keeps in its folder:
//!
//! * `fetch`: `1` or `0`, whether the user wants drivers to be fetched. The installer and Settings write it. Without it nobody was asked;
//! * `tries`: the package that is being started, a line for each. What is there when the service begins stopped the computer, and keeps its line until it has been started and the computer survived it;
//! * `now` and `before`: the packages that this system runs, and those that it or the system in the other slot ran before them;
//! * a folder for each package, with its files.
//!
//! That a file is the right one is decided by its SHA-384 each time, so nothing here has to be believed.

use alloc::string::String;
use alloc::vec::Vec;
use toren_packages::{Disk, Kind, Node, Result};

const FETCH: &str = "fetch";
const TRIES: &str = "tries";
const NOW: &str = "now";
const BEFORE: &str = "before";
/// What a file's name ends with until it is whole.
const NEW: &str = ".new";
/// None of the small files is longer.
const SHORT: usize = 4096;

/// Whether drivers may be fetched. `None`: nobody was asked.
pub fn choice(disk: &mut impl Disk) -> Result<Option<bool>> {
    Ok(match read(disk, FETCH)?.as_str() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    })
}

pub fn choose(disk: &mut impl Disk, fetch: bool) -> Result<()> {
    let root = disk.root();
    put(disk, root, FETCH, if fetch { b"1" } else { b"0" })
}

/// What the user says now. "No" is so at once, also when it cannot be kept: `now` hears it first. Whether it was kept.
pub fn decide(disk: Option<&mut impl Disk>, fetch: bool, mut now: impl FnMut(bool)) -> bool {
    if !fetch {
        now(false);
    }
    let kept = disk.is_some_and(|disk| choose(disk, fetch).is_ok());
    if fetch && kept {
        now(true);
    }
    kept
}

/// One start at a time, so that it is known which one stopped the computer.
#[derive(Default)]
pub struct Trial {
    /// What stopped the computer before, and is not started again by itself.
    stopped_by: Vec<String>,
    /// What was started last, and when it is known that the computer has survived it.
    last: Option<(String, u64)>,
    /// It had its line already before it was started.
    had_line: bool,
}

impl Trial {
    /// As the computer left it.
    pub fn read(disk: &mut impl Disk) -> Result<Self> {
        Ok(Self {
            stopped_by: read(disk, TRIES)?.lines().map(String::from).collect(),
            last: None,
            had_line: false,
        })
    }

    pub fn is_blocked(&self, package: &str) -> bool {
        self.stopped_by.iter().any(|one| one == package)
    }

    /// The user wants to try all of them again. Their lines stay until the computer has survived that.
    pub fn again(&mut self) {
        self.stopped_by.clear();
    }

    /// When `end` is due.
    pub fn until(&self) -> Option<u64> {
        self.last.as_ref().map(|one| one.1)
    }

    /// `end` is due at another time.
    pub fn set_until(&mut self, until: u64) {
        if let Some(one) = &mut self.last {
            one.1 = until;
        }
    }

    /// `package` is about to be started, if this is `true`. Else another one was a moment ago: that has to be over first.
    pub fn begin(&mut self, disk: &mut impl Disk, package: &str, until: u64) -> Result<bool> {
        if self.last.is_some() {
            return Ok(false);
        }
        self.had_line = read(disk, TRIES)?.lines().any(|one| one == package);
        mark(disk, package, true)?;
        self.last = Some((package.into(), until));
        Ok(true)
    }

    /// A blocked package runs all the same: this service ended soon after the start, and not the computer.
    pub fn runs(&mut self, package: &str, until: u64) {
        if self.last.is_none() && self.is_blocked(package) {
            self.stopped_by.retain(|one| one != package);
            self.last = Some((package.into(), until));
        }
    }

    /// It was not started after all. What stopped the computer before has not shown that it is better.
    pub fn refused(&mut self, disk: &mut impl Disk) -> Result<()> {
        if self.had_line {
            self.last = None;
            return Ok(());
        }
        self.end(disk)
    }

    /// The computer has survived it. An error: its line is still there, and this has to be asked for again.
    pub fn end(&mut self, disk: &mut impl Disk) -> Result<()> {
        if let Some((package, _)) = &self.last {
            mark(disk, package, false)?;
        }
        self.last = None;
        Ok(())
    }
}

/// Writes or takes away the line of `package`, and no other.
fn mark(disk: &mut impl Disk, package: &str, is_tried: bool) -> Result<()> {
    let old = read(disk, TRIES)?;
    let mut all: Vec<&str> = old.lines().filter(|one| *one != package).collect();
    if is_tried {
        all.push(package);
    }
    let all = all.join("\n");
    let root = disk.root();
    if all == old {
        Ok(())
    } else if all.is_empty() {
        disk.remove(root, TRIES)?;
        disk.save()
    } else {
        put(disk, root, TRIES, all.as_bytes())
    }
}

/// The file `what` of `package`, if it is there.
pub fn find(disk: &mut impl Disk, package: &str, what: &str) -> Result<Option<Node>> {
    let root = disk.root();
    match disk.lookup(root, package)? {
        Some(folder) => disk.lookup(folder, what),
        None => Ok(None),
    }
}

/// Keeps the file `what` of `package`. It is there only when all of it is.
pub fn keep(disk: &mut impl Disk, package: &str, what: &str, data: &[u8]) -> Result<()> {
    let root = disk.root();
    let folder = match disk.lookup(root, package)? {
        Some(folder) => folder,
        None => disk.create(root, package, Kind::Folder)?,
    };
    put(disk, folder, what, data)
}

/// This system runs these packages. What neither it nor the one before needs goes.
pub fn settle(disk: &mut impl Disk, packages: &[&str]) -> Result<()> {
    if packages.is_empty() {
        return Ok(());
    }
    let all = packages.join("\n");
    let now = read(disk, NOW)?;
    let root = disk.root();
    if now != all {
        put(disk, root, BEFORE, now.as_bytes())?;
        put(disk, root, NOW, all.as_bytes())?;
    }
    let before = read(disk, BEFORE)?;
    let needed = |name: &str| packages.contains(&name) || before.lines().any(|one| one == name);
    for (name, is_folder) in disk.list(root)? {
        if !is_folder || needed(&name) {
            continue;
        }
        if let Some(folder) = disk.lookup(root, &name)? {
            for (file, _) in disk.list(folder)? {
                disk.remove(folder, &file)?;
            }
        }
        disk.remove(root, &name)?;
    }
    disk.save()
}

fn read(disk: &mut impl Disk, name: &str) -> Result<String> {
    let root = disk.root();
    let bytes = match disk.lookup(root, name)? {
        Some(file) => disk.read(file, SHORT)?,
        None => Vec::new(),
    };
    Ok(String::from_utf8(bytes).unwrap_or_default())
}

fn put(disk: &mut impl Disk, folder: Node, name: &str, data: &[u8]) -> Result<()> {
    // Of its own: the user's choice comes from another thread than the rest.
    let new = [name, NEW].concat();
    if disk.lookup(folder, &new)?.is_some() {
        disk.remove(folder, &new)?;
    }
    let file = disk.create(folder, &new, Kind::File(false))?;
    disk.write(file, 0, data)?;
    disk.save()?;
    disk.rename(folder, &new, folder, name)?;
    disk.save()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use toren_packages::Error;

    type Entry = (Node, Option<Vec<u8>>);

    /// A folder by its number, and the number and content of everything in it. `None`: it is a folder.
    #[derive(Default)]
    struct Memory {
        files: BTreeMap<(Node, String), Entry>,
        last: Node,
        /// So many changes work, and then the computer stops.
        left: Option<u32>,
    }

    impl Memory {
        fn change(&mut self) -> Result<()> {
            match &mut self.left {
                Some(0) => Err(Error::Disk(0)),
                Some(left) => {
                    *left -= 1;
                    Ok(())
                }
                None => Ok(()),
            }
        }

        fn names(&mut self) -> Vec<String> {
            let all = self.list(0).unwrap();
            all.into_iter().map(|(name, _)| name).collect()
        }

        fn content(&mut self, package: &str, what: &str) -> Option<Vec<u8>> {
            let file = find(self, package, what).unwrap()?;
            Some(self.read(file, 100).unwrap())
        }
    }

    impl Disk for Memory {
        fn root(&self) -> Node {
            0
        }
        fn lookup(&mut self, folder: Node, name: &str) -> Result<Option<Node>> {
            Ok(self.files.get(&(folder, name.into())).map(|one| one.0))
        }
        fn list(&mut self, folder: Node) -> Result<Vec<(String, bool)>> {
            let inside = self.files.iter().filter(|(key, _)| key.0 == folder);
            Ok(inside
                .map(|(key, one)| (key.1.clone(), one.1.is_none()))
                .collect())
        }
        fn create(&mut self, folder: Node, name: &str, kind: Kind) -> Result<Node> {
            self.change()?;
            self.last += 1;
            let content = (kind != Kind::Folder).then(Vec::new);
            let old = self
                .files
                .insert((folder, name.into()), (self.last, content));
            assert!(old.is_none(), "{name} was there");
            Ok(self.last)
        }
        fn write(&mut self, file: Node, offset: u64, data: &[u8]) -> Result<()> {
            self.change()?;
            let mut all = self.files.values_mut();
            let content = all.find(|one| one.0 == file).unwrap().1.as_mut().unwrap();
            assert_eq!(content.len() as u64, offset);
            content.extend_from_slice(data);
            Ok(())
        }
        fn read(&mut self, file: Node, most: usize) -> Result<Vec<u8>> {
            let found = self.files.values().find(|one| one.0 == file).unwrap();
            let content = found.1.clone().unwrap();
            assert!(content.len() <= most);
            Ok(content)
        }
        fn rename(&mut self, from: Node, name: &str, to: Node, new: &str) -> Result<()> {
            self.change()?;
            let one = self.files.remove(&(from, name.into())).unwrap();
            self.files.insert((to, new.into()), one);
            Ok(())
        }
        fn remove(&mut self, folder: Node, name: &str) -> Result<()> {
            self.change()?;
            let (node, _) = self.files.remove(&(folder, name.into())).unwrap();
            assert!(self.list(node)?.is_empty(), "{name} was not empty");
            Ok(())
        }
        fn save(&mut self) -> Result<()> {
            Ok(())
        }
        fn create_link(&mut self, _: Node, _: &str, _: &str) -> Result<()> {
            unreachable!()
        }
        fn make_program(&mut self, _: Node) -> Result<()> {
            unreachable!()
        }
        fn add_name(&mut self, _: Node, _: Node, _: &str) -> Result<()> {
            unreachable!()
        }
        fn is_used(&mut self, _: Node) -> Result<bool> {
            unreachable!()
        }
        fn free(&mut self) -> Result<u64> {
            unreachable!()
        }
        fn make_room(&mut self) -> Result<bool> {
            unreachable!()
        }
    }

    #[test]
    fn what_the_user_wants() {
        let mut disk = Memory::default();
        assert_eq!(choice(&mut disk), Ok(None));
        for wish in [true, false, false, true] {
            choose(&mut disk, wish).unwrap();
            assert_eq!(choice(&mut disk), Ok(Some(wish)));
        }
        // What the installer writes, and something else.
        let root = disk.root();
        put(&mut disk, root, "fetch", b"0").unwrap();
        assert_eq!(choice(&mut disk), Ok(Some(false)));
        put(&mut disk, root, "fetch", b"yes\xff").unwrap();
        assert_eq!(choice(&mut disk), Ok(None));
    }

    /// Two systems on one disk, each with its own list: going back and forth fetches nothing again.
    #[test]
    fn the_other_slot_keeps_its_packages() {
        let mut disk = Memory::default();
        let run = |disk: &mut Memory, name: &str| {
            if find(disk, name, "linux").unwrap().is_none() {
                keep(disk, name, "linux", name.as_bytes()).unwrap();
            }
            settle(disk, &[name]).unwrap();
        };
        let old = |disk: &mut Memory, name: &str| disk.content(name, "linux").is_some();
        run(&mut disk, "one");
        assert_eq!(disk.names(), ["before", "now", "one"]);
        run(&mut disk, "two");
        run(&mut disk, "two");
        assert!(old(&mut disk, "one"));
        run(&mut disk, "one");
        assert!(old(&mut disk, "two"));
        run(&mut disk, "two");
        run(&mut disk, "three");
        assert_eq!(disk.names(), ["before", "now", "three", "two"]);
        assert_eq!(disk.content("two", "linux").unwrap(), b"two");
    }

    /// Wherever the computer stops, a file is whole or not there, and the next start goes on.
    #[test]
    fn stopped_anywhere() {
        for changes in 0..30 {
            let mut disk = Memory::default();
            keep(&mut disk, "one", "linux", b"old").unwrap();
            settle(&mut disk, &["one"]).unwrap();
            disk.left = Some(changes);
            let _ = (|| {
                keep(&mut disk, "two", "linux", b"new")?;
                settle(&mut disk, &["two"])?;
                keep(&mut disk, "three", "linux", b"newest")?;
                settle(&mut disk, &["three"])
            })();
            disk.left = None;
            let now = read(&mut disk, NOW).unwrap();
            let has = [("one", &b"old"[..]), ("two", b"new"), ("three", b"newest")];
            for (name, content) in has {
                let found = disk.content(name, "linux");
                assert!(found.as_deref().is_none_or(|found| found == content));
                assert!(now != name || found.is_some(), "{changes} {name}");
            }
            keep(&mut disk, "four", "linux", b"last").unwrap();
            settle(&mut disk, &["four"]).unwrap();
            assert!(disk.content("four", "linux").is_some());
            assert!(disk.content(&now, "linux").is_some(), "{changes} {now}");
        }
    }

    #[test]
    fn no_is_so_at_once_also_when_it_cannot_be_kept() {
        let mut disk = Memory::default();
        let mut said = Vec::new();
        assert!(decide(Some(&mut disk), true, |on| said.push(on)));
        disk.left = Some(0);
        assert!(!decide(Some(&mut disk), false, |on| said.push(on)));
        assert!(!decide(None::<&mut Memory>, false, |on| said.push(on)));
        assert_eq!(said, [true, false, false]);
        // "Yes" only when it is kept.
        assert!(!decide(Some(&mut disk), true, |on| said.push(on)));
        assert_eq!(said.len(), 3);
        // The disk still has the old answer, as the user is told.
        assert_eq!(choice(&mut disk), Ok(Some(true)));
    }

    /// What a start of the computer now would not start by itself.
    fn blocked(disk: &mut Memory) -> Vec<&'static str> {
        let trial = Trial::read(disk).unwrap();
        let all = ["one", "two"].into_iter();
        all.filter(|name| trial.is_blocked(name)).collect()
    }

    #[test]
    fn only_what_was_being_started_is_blamed() {
        let (mut disk, mut trial) = (Memory::default(), Trial::default());
        assert!(blocked(&mut disk).is_empty());
        assert_eq!(trial.begin(&mut disk, "one", 20), Ok(true));
        assert_eq!(blocked(&mut disk), ["one"]);
        // The kernel said no: nobody is to blame for what comes now.
        trial.refused(&mut disk).unwrap();
        assert!(blocked(&mut disk).is_empty());
        // A second one waits until the first has shown that it is good.
        assert_eq!(trial.begin(&mut disk, "one", 20), Ok(true));
        assert_eq!(trial.begin(&mut disk, "two", 21), Ok(false));
        assert_eq!(
            (blocked(&mut disk), trial.until()),
            (["one"].into(), Some(20))
        );
        // A line that cannot be taken away is not forgotten.
        disk.left = Some(0);
        assert!(trial.end(&mut disk).is_err());
        trial.set_until(40);
        assert_eq!(trial.until(), Some(40));
        disk.left = None;
        trial.end(&mut disk).unwrap();
        assert_eq!(trial.begin(&mut disk, "two", 41), Ok(true));
        assert_eq!(blocked(&mut disk), ["two"]);
    }

    #[test]
    fn what_stopped_the_computer_stays_blocked_when_another_is_good() {
        let mut disk = Memory::default();
        let mut trial = Trial::default();
        trial.begin(&mut disk, "one", 20).unwrap();
        // The computer stopped. Now "two" is started and is good, and "one" waits for the user.
        let mut trial = Trial::read(&mut disk).unwrap();
        assert!(trial.is_blocked("one"));
        assert_eq!(trial.begin(&mut disk, "two", 20), Ok(true));
        assert_eq!(blocked(&mut disk), ["one", "two"]);
        trial.end(&mut disk).unwrap();
        assert_eq!(blocked(&mut disk), ["one"]);
        // The user tries again: if the computer stops, it is blocked as before.
        trial.again();
        assert!(!trial.is_blocked("one"));
        assert_eq!(trial.begin(&mut disk, "one", 60), Ok(true));
        // It was not even started, so it is not better than before.
        trial.refused(&mut disk).unwrap();
        assert_eq!(blocked(&mut disk), ["one"]);
        assert_eq!(trial.begin(&mut disk, "one", 60), Ok(true));
        assert_eq!(blocked(&mut disk), ["one"]);
        trial.end(&mut disk).unwrap();
        assert!(blocked(&mut disk).is_empty());
    }

    #[test]
    fn a_service_that_begins_again_does_not_blame_what_runs() {
        let mut disk = Memory::default();
        let mut trial = Trial::default();
        trial.runs("one", 20);
        assert_eq!(trial.until(), None);
        trial.begin(&mut disk, "one", 20).unwrap();
        let mut trial = Trial::read(&mut disk).unwrap();
        trial.runs("one", 30);
        assert_eq!((trial.is_blocked("one"), trial.until()), (false, Some(30)));
        trial.end(&mut disk).unwrap();
        assert!(blocked(&mut disk).is_empty());
    }

    #[test]
    fn an_empty_list_removes_nothing() {
        let mut disk = Memory::default();
        keep(&mut disk, "one", "linux", b"old").unwrap();
        settle(&mut disk, &["one"]).unwrap();
        settle(&mut disk, &[]).unwrap();
        settle(&mut disk, &[]).unwrap();
        assert_eq!(read(&mut disk, NOW).unwrap(), "one");
        assert!(disk.content("one", "linux").is_some());
    }
}
