// SPDX-License-Identifier: MIT OR Apache-2.0

//! What programs use `bwrap` for: to start a helper that works on something from a stranger, so that a fault in the helper
//! harms nobody. GTK's programs load each picture that way (glycin).
//!
//! `bwrap` builds a new tree of files for the helper from parts of the old one. Toren has no such trees. It has a lock
//! that takes more away ([`Process::chroot`]): a program that is in it finds no files at all, only what it has open or in
//! memory. But a program needs its libraries first. So the library does the work of `bwrap` itself: it starts the
//! helper in place of `bwrap`, lets the loader (`ld.so`) put the libraries in memory, and locks the program in before
//! its first own instruction. For that the loader is told another entry point ([`load`]).
//!
//! If the lock fails, the helper does not run, and ends as `bwrap` does when it cannot do its work. What asks for
//! something else than this, such as a network or files to write to, does not get it: there is no `bwrap` then.

use crate::calls::Reply;
use crate::files::Object;
use crate::memory::{AddressSpace, PAGE, Place};
use crate::paths::Location;
use crate::process::Process;
use crate::system_files::NOWHERE;
use crate::{Errno, Files, Host, HostError, LoadError, Outcome, Protection, Stream};
use alloc::vec::Vec;

/// Where programs find it, whether the runtime has one or not. That one would not work here.
pub(crate) const PATH: &[u8] = b"/usr/bin/bwrap";

/// The number of the system call that only [`load`]'s code makes. Linux has none like it.
pub(crate) const LOCK: u32 = 0x746f_7265;

/// `mov eax, LOCK; syscall; jmp [rip]`, and then the address of the program. All registers that a program looks at when it
/// starts stay as they are.
const CODE: [u8; 13] = {
    let [a, b, c, d] = LOCK.to_le_bytes();
    [0xb8, a, b, c, d, 0x0f, 0x05, 0xff, 0x25, 0, 0, 0, 0]
};

/// What to start in place of `bwrap`.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Helper {
    /// Its first is the program.
    pub args: Vec<Vec<u8>>,
    pub env: Vec<Vec<u8>>,
    /// End it with the program that started it.
    pub ends_with_parent: bool,
}

/// `args` as for `bwrap`. `None` if they ask for more than the lock gives, or for something that is not known here.
pub(crate) fn helper(args: &[Vec<u8>], mut env: Vec<Vec<u8>>) -> Option<Helper> {
    let mut args = args.iter().skip(1);
    let (mut unshares, mut ends_with_parent) = (false, false);
    let program = loop {
        let arg = args.next()?;
        match arg.as_slice() {
            b"--unshare-all" => unshares = true,
            b"--die-with-parent" => ends_with_parent = true,
            b"--clearenv" => env.clear(),
            b"--setenv" => {
                let (name, value) = (args.next()?, args.next()?);
                let is_it = |var: &Vec<u8>| {
                    let rest = var.strip_prefix(name.as_slice());
                    rest.is_some_and(|rest| rest.first() == Some(&b'='))
                };
                env.retain(|var| !is_it(var));
                env.push([name.as_slice(), value].join(&b'='));
            }
            // The helper finds none of these files, which takes more away than was asked for.
            b"--ro-bind" | b"--ro-bind-try" | b"--bind-try" | b"--symlink" => {
                args.next()?;
                args.next()?;
            }
            b"--dev" | b"--tmpfs" => {
                args.next()?;
            }
            // There is only one folder afterwards.
            b"--chdir" if args.next()? == b"/" => {}
            // A filter for system calls. There is something of Toren's own for the same (ADR-0063, point 6).
            b"--seccomp" => {
                args.next()?;
            }
            // Only programs with their whole path: the names in `PATH` would be those of the new tree.
            path if path.starts_with(b"/") => break arg,
            _ => return None,
        }
    };
    let args = core::iter::once(program).chain(args).cloned().collect();
    unshares.then_some(Helper {
        args,
        env,
        ends_with_parent,
    })
}

/// Put code into the program's memory that asks for the lock and goes on at `entry`. Returns its address.
pub(crate) fn load(
    host: &mut impl Host,
    memory: &mut AddressSpace,
    entry: u64,
) -> Result<u64, LoadError> {
    let start = memory
        .map(host, Place::Any(0), PAGE, Protection::ReadWrite)
        .map_err(|_| LoadError::NoSpace)?;
    let code = [CODE.as_slice(), &entry.to_le_bytes()].concat();
    host.write_memory(start, &code)?;
    memory
        .protect(host, start, PAGE, Protection::ReadExecute)
        .map_err(|_| LoadError::Host(HostError::NotSupported))?;
    Ok(start)
}

impl Process {
    /// The call of [`load`]'s code.
    pub(crate) fn lock_helper(&mut self, host: &mut impl Host) -> Outcome {
        self.locks_at_start = false;
        match self.lock_without_network(host) {
            Ok(_) => Outcome::Continue,
            Err(_) => {
                let text = b"bwrap: Toren could not lock the program in\n";
                let _ = host.write_console(Stream::Error, text);
                Outcome::Exit(1)
            }
        }
    }

    fn lock_without_network(&mut self, host: &mut impl Host) -> Reply {
        let is_inet = |object: &Object| matches!(object, Object::Inet(_));
        if self.files.all().any(|open| is_inet(&open.object)) {
            return Err(Errno::EPERM);
        }
        host.leave_network();
        host.files().hold(NOWHERE);
        host.files().release(self.folder.node());
        self.folder = Location::root(NOWHERE);
        self.lock_in(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::ToOwned;
    use std::string::String;

    fn words(text: &str) -> Vec<Vec<u8>> {
        let words = text.split_whitespace();
        words.map(|word| word.to_owned().into_bytes()).collect()
    }

    /// As glycin 2 asks for it.
    const PICTURE: &str = "bwrap --unshare-all --die-with-parent --chdir / --ro-bind /usr /usr --dev /dev \
        --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --tmpfs /tmp-home --clearenv --setenv HOME /tmp-home \
        --symlink /usr/lib /lib --bind-try /home/.cache/glycin /home/.cache/glycin --setenv HOME /other \
        --seccomp 11 /usr/libexec/loader --dbus-fd 10";

    #[test]
    fn a_helper_for_pictures() {
        let helper = helper(&words(PICTURE), words("LD_PRELOAD=/x HOME=/home")).unwrap();
        assert_eq!(helper.args, words("/usr/libexec/loader --dbus-fd 10"));
        assert_eq!(helper.env, words("HOME=/other"));
        assert!(helper.ends_with_parent);
    }

    #[test]
    fn more_than_the_lock_gives() {
        let refused = [
            // It would have more than it asks to have.
            "bwrap --ro-bind /usr /usr /usr/bin/true",
            "bwrap --unshare-all --share-net /usr/bin/true",
            "bwrap --unshare-all --bind /home /home /usr/bin/true",
            "bwrap --unshare-all --chdir /home /usr/bin/true",
            "bwrap --unshare-all --args 5 /usr/bin/true",
            "bwrap --unshare-all true",
            // Cut short.
            "bwrap --unshare-all",
            "bwrap --unshare-all --setenv A",
            "bwrap --unshare-all --ro-bind /usr",
            "bwrap",
            "",
        ];
        for line in refused {
            assert_eq!(helper(&words(line), Vec::new()), None, "{line}");
        }
        // Only a whole name is replaced.
        let line = "bwrap --unshare-all --setenv A 1 /usr/bin/true";
        let env = helper(&words(line), words("AB=2 A=3 B=A=4")).unwrap().env;
        let env: Vec<String> = env
            .into_iter()
            .map(|v| String::from_utf8(v).unwrap())
            .collect();
        assert_eq!(env, ["AB=2", "B=A=4", "A=1"]);
    }
}
