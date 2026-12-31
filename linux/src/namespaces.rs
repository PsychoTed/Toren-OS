// SPDX-License-Identifier: MIT OR Apache-2.0

//! Namespaces and Linux's capabilities (`namespaces(7)`, `capabilities(7)`), as far as programs use them to
//! lock themselves in: Chromium's sandbox gets a namespace for users first, and gives everything in it up again at the end.
//!
//! **Those for users are only bookkeeping, and protect nothing.** On Linux a new one gives a program rights over
//! itself, such as `chroot`. On Toren there is no user with more rights, so there is nothing to give: a program that "has all
//! capabilities" can do what it could before.
//!
//! One for the shared memory, semaphores and message queues of System V and POSIX (`ipc_namespaces(7)`) gives a program
//! those of its own. On Toren no program can share one with another, so every program has that already.
//!
//! Those for the numbers of programs are real: whoever keeps the programs ([`Processes`](crate::Processes)) decides whom a
//! program can name. Here are only the numbers that it sees. So are those for the network: a child does not get its parent's
//! network from the host. And so is `chroot`, but only to an empty folder: it locks the program in ([`Host::confine`]).
//! The other kinds are refused until Toren really does what they promise
//! (ADR-0063, point 2), so that no program believes in a lock that is not there.

use crate::calls::{Reply, int};
use crate::files::Object;
use crate::memory::PAGE;
use crate::shared::FileAccess;
use crate::system_files::NOWHERE;
use crate::{Errno, Files, Host, Node, Process, Processes};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;
use linux_raw_sys::{general as raw, prctl};

/// All that a Linux of this age knows, up to `CAP_CHECKPOINT_RESTORE`. From `linux/capability.h`, as the numbers below.
pub(crate) const ALL: u64 = (1 << 41) - 1;
const CAP_SETPCAP: u64 = 1 << 8;
const CAP_SYS_CHROOT: u64 = 1 << 18;
const CAP_SYS_ADMIN: u64 = 1 << 21;
/// The user and the group that a program sees while its namespace has no map.
const NOBODY: u32 = 65534;
/// A number that no program gets.
const UNUSED: u32 = i32::MAX as u32;
/// Namespaces in each other.
const MAX_DEPTH: u32 = 32;

/// The kinds that are not there. A program without them is not less locked in than it asked for: it gets an error.
const OTHER_NAMESPACES: u32 = raw::CLONE_NEWNS | raw::CLONE_NEWCGROUP | raw::CLONE_NEWUTS;

/// Whom the numbers of users or groups are for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Ids {
    Users,
    Groups,
}

/// What `capset` sets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Capabilities {
    pub effective: u64,
    pub permitted: u64,
    pub inheritable: u64,
}

/// What a program says about its rights. Its children start with the same.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rights {
    pub capabilities: Capabilities,
    /// How many namespaces for users it is in, with 0 for the one that every program starts in.
    depth: u32,
    /// Whether the namespace has a map.
    users: bool,
    groups: bool,
    /// `deny` in `/proc/self/setgroups`.
    no_setgroups: bool,
    /// `PR_SET_NO_NEW_PRIVS`. True of every program here, whether it asked or not.
    no_new_privileges: bool,
    /// `PR_SET_DUMPABLE`.
    dumpable: bool,
}

impl Default for Rights {
    fn default() -> Rights {
        Rights {
            capabilities: Capabilities::default(),
            depth: 0,
            users: true,
            groups: true,
            no_setgroups: false,
            no_new_privileges: false,
            dumpable: true,
        }
    }
}

impl Rights {
    /// Go into a new namespace.
    pub fn new_users(&mut self) -> Result<(), Errno> {
        if self.depth >= MAX_DEPTH {
            return Err(Errno::ENOSPC);
        }
        // Whoever is nobody outside cannot be somebody inside.
        if !self.users || !self.groups {
            return Err(Errno::EPERM);
        }
        self.depth = self.depth.saturating_add(1);
        (self.users, self.groups) = (false, false);
        self.capabilities = Capabilities {
            effective: ALL,
            permitted: ALL,
            inheritable: 0,
        };
        Ok(())
    }

    /// Get the rights in these new namespaces. All but the first kind are only for administrators, who a program can be with
    /// a new one of that at the same time.
    pub fn enter(&mut self, new: Namespaces) -> Result<(), Errno> {
        if new.users {
            self.new_users()?;
        }
        if (new.numbers || new.network || new.messages) && !self.is_administrator() {
            return Err(Errno::EPERM);
        }
        Ok(())
    }

    /// For the program that `execve` starts. It is not the administrator of its namespace, so it has nothing of this.
    pub fn after_exec(&mut self) {
        self.capabilities.effective = 0;
        self.capabilities.permitted = 0;
        self.dumpable = true;
    }

    /// Whether other programs may look into it, if they may at all.
    pub fn is_dumpable(&self) -> bool {
        self.dumpable
    }

    /// Whether the program may put a filter on its system calls.
    pub fn may_filter(&self) -> bool {
        self.no_new_privileges || self.is_administrator()
    }

    fn is_administrator(&self) -> bool {
        self.capabilities.effective & CAP_SYS_ADMIN != 0
    }

    pub fn set_capabilities(&mut self, new: Capabilities) -> Result<(), Errno> {
        let old = self.capabilities;
        let more = |new: u64, old: u64| new & !old != 0;
        let inheritable = match old.effective & CAP_SETPCAP {
            0 => old.inheritable | old.permitted,
            _ => ALL,
        };
        if more(new.permitted, old.permitted)
            || more(new.effective, new.permitted)
            || more(new.inheritable, inheritable)
        {
            return Err(Errno::EPERM);
        }
        self.capabilities = new;
        Ok(())
    }

    fn map(&mut self, ids: Ids) -> &mut bool {
        match ids {
            Ids::Users => &mut self.users,
            Ids::Groups => &mut self.groups,
        }
    }

    /// `uid_map` and `gid_map`.
    pub fn map_text(mut self, ids: Ids, user: u32) -> String {
        match (*self.map(ids), self.depth) {
            (false, _) => String::new(),
            (true, 0) => format!("{:10} {:10} {:10}\n", 0, 0, u32::MAX),
            (true, _) => format!("{user:10} {user:10} {:10}\n", 1),
        }
    }

    pub fn setgroups_text(&self) -> &'static str {
        if self.no_setgroups {
            "deny\n"
        } else {
            "allow\n"
        }
    }

    /// Give the namespace its map, once. The only one that a program without rights outside can choose is for itself, and
    /// here it keeps its number: Linux would also let it take another.
    pub fn set_map(&mut self, ids: Ids, user: u32, text: &[u8]) -> Result<(), Errno> {
        if *self.map(ids) || !self.is_administrator() {
            return Err(Errno::EPERM);
        }
        let text = core::str::from_utf8(text).map_err(|_| Errno::EINVAL)?;
        let mut lines = 0u32;
        let mut own = false;
        for line in text.strip_suffix('\n').unwrap_or(text).split('\n') {
            let mut numbers = line.split_ascii_whitespace().map(str::parse::<u32>);
            let (Some(Ok(inside)), Some(Ok(outside)), Some(Ok(count @ 1..)), None) = (
                numbers.next(),
                numbers.next(),
                numbers.next(),
                numbers.next(),
            ) else {
                return Err(Errno::EINVAL);
            };
            lines = u32::saturating_add(lines, 1);
            own = [inside, outside, count] == [user, user, 1];
        }
        // Otherwise a program could leave a group that takes rights away from it.
        let may = ids == Ids::Users || self.no_setgroups;
        if lines != 1 || !own || !may {
            return Err(Errno::EPERM);
        }
        *self.map(ids) = true;
        Ok(())
    }

    pub fn set_setgroups(&mut self, text: &[u8]) -> Result<(), Errno> {
        let deny = match text.trim_ascii_end() {
            b"deny" => true,
            b"allow" => false,
            _ => return Err(Errno::EINVAL),
        };
        // Never back to `allow`, and not after the groups have a map.
        if deny != self.no_setgroups && (!deny || self.groups) {
            return Err(Errno::EPERM);
        }
        self.no_setgroups = deny;
        Ok(())
    }
}

/// The new namespaces that a child gets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Namespaces {
    pub users: bool,
    /// For the numbers of programs: the child gets the number 1, and can name nobody but those that it starts.
    pub numbers: bool,
    /// The child has no network, and does not find the sockets that others have named without a file.
    pub network: bool,
    /// For the shared memory, semaphores and message queues that have names or numbers. No host has any.
    pub messages: bool,
}

impl Namespaces {
    pub(crate) const FLAGS: u32 =
        raw::CLONE_NEWUSER | raw::CLONE_NEWPID | raw::CLONE_NEWNET | raw::CLONE_NEWIPC;
}

/// Whose numbers the next child uses, after `unshare` with `CLONE_NEWPID`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ChildNumbers {
    /// Those that this program uses.
    #[default]
    Same,
    /// Its own: it is the first of a new namespace.
    New,
    /// There are no more children. Linux puts them into the namespace of the first until that one ends, and refuses them
    /// from then on.
    Gone,
}

/// What these flags of `clone` or `unshare` ask for.
pub(crate) fn wanted(flags: u32) -> Result<Namespaces, Errno> {
    if flags & OTHER_NAMESPACES != 0 {
        // As from a Linux that was built without them.
        return Err(Errno::EINVAL);
    }
    Ok(Namespaces {
        users: flags & raw::CLONE_NEWUSER != 0,
        numbers: flags & raw::CLONE_NEWPID != 0,
        network: flags & raw::CLONE_NEWNET != 0,
        messages: flags & raw::CLONE_NEWIPC != 0,
    })
}

impl Process {
    pub(crate) fn unshare(&mut self, flags: u64) -> Reply {
        let flags = int(flags);
        let new = wanted(flags)?;
        // A program with one thread shares none of this with anybody.
        let alone = raw::CLONE_FS
            | raw::CLONE_FILES
            | raw::CLONE_SYSVSEM
            | raw::CLONE_THREAD
            | raw::CLONE_SIGHAND
            | raw::CLONE_VM;
        if flags & !(alone | raw::CLONE_NEWUSER | raw::CLONE_NEWPID) != 0
            || flags != 0 && !self.threads.is_empty()
            || new.numbers && self.child_numbers != ChildNumbers::Same
        {
            return Err(Errno::EINVAL);
        }
        self.rights.enter(new)?;
        if new.numbers {
            self.child_numbers = ChildNumbers::New;
        }
        Ok(0)
    }

    /// The number that the program sees for one that the host has given to a program, thread, group or session: 1 for the
    /// first of its namespace, and 0 for those from before it, which are outside. The others keep theirs, where Linux
    /// counts from 1 again.
    pub(crate) fn shown(&self, number: u32) -> u32 {
        match number.cmp(&self.first) {
            _ if self.first == 0 => number,
            Ordering::Less => 0,
            Ordering::Equal => 1,
            Ordering::Greater => number,
        }
    }

    /// The other way round, for a number from the program. The host knows whom the program can name.
    pub(crate) fn meant(&self, number: u32) -> u32 {
        match number {
            0 => 0,
            _ if self.first == 0 => number,
            1 => self.first,
            _ if number <= self.first => UNUSED,
            _ => number,
        }
    }

    /// Only to lock itself in for good: the new root has to be an empty folder, and the program loses everything but what it
    /// has open ([`Host::confine`]), and the network, which it keeps on Linux too if it has not given it up. Other root
    /// folders are refused, because a program could believe that they protect something. The empty folder is then one that
    /// nobody can put a file in.
    ///
    /// A program can also have a helper for this in another process that shares its root folder (`CLONE_FS`), as Firefox
    /// does. This cannot change another process. So the helper hears yes only if all that share the folder have locked
    /// themselves in, with a filter ([`Process::add_filter`]).
    pub(crate) fn chroot(&mut self, host: &mut impl Host, path: u64) -> Reply {
        let path = self.path(host, path)?;
        let folder = self
            .find(host, u64::from(raw::AT_FDCWD as u32), &path, true)?
            .into_folder()?;
        self.allowed(&host.files().metadata(folder.node())?, raw::X_OK)?;
        if folder.node() == NOWHERE {
            return Err(Errno::ESRCH);
        }
        if self.rights.capabilities.effective & CAP_SYS_CHROOT == 0
            || !host.files().list(folder.node())?.is_empty()
        {
            return Err(Errno::EPERM);
        }
        if self.root == NOWHERE {
            return Ok(0);
        }
        // Another thread would lose its files in the middle of something.
        if !self.threads.is_empty() || !host.processes().sharers_are_confined() {
            return Err(Errno::EPERM);
        }
        self.lock_in(host)
    }

    /// Take away all but what the process has open or in memory, and its network. From all its threads, so they must have
    /// asked for that too.
    pub(crate) fn lock_in(&mut self, host: &mut impl Host) -> Reply {
        // All that run in this process are locked in with it.
        let others_run = self
            .with_lenders()
            .skip(1)
            .any(|lender| !lender.threads.is_empty());
        if others_run || !self.all_share_folder() {
            return Err(Errno::EPERM);
        }
        host.confine(self.usable_files())
            .map_err(|_| Errno::EPERM)?;
        self.root = NOWHERE;
        // Not for programs that have locked themselves in.
        for thread in self.threads.values_mut() {
            thread.data32 = None;
        }
        self.thread.data32 = None;
        Ok(0)
    }

    /// The files that this process has open or in memory, and what it can do with each.
    fn usable_files(&self) -> Vec<FileAccess> {
        let mut files = BTreeMap::<Node, (bool, bool)>::new();
        let mut allow = |file, read, write| {
            let access = files.entry(file).or_default();
            *access = (access.0 || read, access.1 || write);
        };
        for process in self.with_lenders() {
            for open in process.files.all() {
                if let Object::File(file) = open.object {
                    allow(file, open.readable(), open.writable());
                }
            }
            for (file, write) in process.memory.files() {
                allow(file, true, write);
            }
        }
        let access = |(file, (read, write))| FileAccess { file, read, write };
        files.into_iter().map(access).collect()
    }

    /// The number of the user or group that the program sees.
    pub(crate) fn id(&self, ids: Ids) -> u32 {
        let mut rights = self.rights;
        if *rights.map(ids) {
            self.config.user
        } else {
            NOBODY
        }
    }

    /// `prctl` about rights. `None` if `option` is about something else.
    pub(crate) fn rights_control(&mut self, option: u32, args: [u64; 4]) -> Option<Reply> {
        let rights = &mut self.rights;
        Some(match (option, args) {
            (prctl::PR_SET_NO_NEW_PRIVS, [1, 0, 0, 0]) => {
                rights.no_new_privileges = true;
                Ok(0)
            }
            (prctl::PR_GET_NO_NEW_PRIVS, [0, 0, 0, 0]) => Ok(rights.no_new_privileges.into()),
            (prctl::PR_GET_DUMPABLE, _) => Ok(rights.dumpable.into()),
            (prctl::PR_SET_DUMPABLE, [wanted @ (0 | 1), ..]) => {
                rights.dumpable = wanted == 1;
                Ok(0)
            }
            (
                prctl::PR_SET_NO_NEW_PRIVS | prctl::PR_GET_NO_NEW_PRIVS | prctl::PR_SET_DUMPABLE,
                _,
            ) => Err(Errno::EINVAL),
            _ => return None,
        })
    }

    /// Write to `path`, a file of this program in `/proc`.
    pub(crate) fn write_rights(
        &mut self,
        path: &str,
        offset: u64,
        text: &[u8],
    ) -> Result<usize, Errno> {
        // Only as a whole.
        if offset != 0 || text.len() as u64 >= PAGE {
            return Err(Errno::EINVAL);
        }
        let user = self.config.user;
        match path {
            "#/uid_map" => self.rights.set_map(Ids::Users, user, text)?,
            "#/gid_map" => self.rights.set_map(Ids::Groups, user, text)?,
            "#/setgroups" => self.rights.set_setgroups(text)?,
            _ => return Err(Errno::EINVAL),
        }
        Ok(text.len())
    }

    /// Linux asks this already when the file is opened to write.
    pub(crate) fn may_open_to_write(&self, path: &str) -> Result<(), Errno> {
        if path == "#/setgroups" && !self.rights.is_administrator() {
            return Err(Errno::EACCES);
        }
        Ok(())
    }
}
