// SPDX-License-Identifier: MIT OR Apache-2.0
//! A cell for each connection's render process (DOS-329). It carries out commands that a program writes, in large libraries in C, so it counts as
//! taken over. Then it must not reach another program's.
//!
//! - **A user of its own**, which is never used again. Linux then lets it neither read, stop nor trace the others. It gets the card by a group.
//! - **No way to more rights:** programs that it starts get none, and there are limits on processes and threads.
//! - **Only the system calls it needs** ([`ALLOWED`]). What is left to attack is the card's driver and Linux's memory, files and threads.
//!
//! The guest's Linux has no namespaces and no network, so nothing there needs closing.

use crate::system::check;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Those of this group may use the card.
pub const CARD: u32 = 999;
/// Ends cells. None of a cell's processes may send this user a signal.
const KEEPER: u32 = 998;
const FIRST_USER: u32 = 1000;
/// Processes and threads. Mesa has some for each processor, Venus one for each ring.
const TASKS: u64 = 512;

/// All that a render process may ask of Linux. For the rest it hears that there is no such call, which libraries can live with.
/// Left out on purpose: `ptrace`, `process_vm_*`, `pidfd_*`, `kcmp`, `mount`, `bpf`, `io_uring_*`, `userfaultfd`, `socket`, `keyctl`, `syslog`,
/// `modify_ldt` and everything about modules, clocks that can be set, and users.
const ALLOWED: &[libc::c_long] = &[
    // Files and the card
    libc::SYS_access,
    libc::SYS_close,
    libc::SYS_close_range,
    libc::SYS_dup,
    libc::SYS_dup2,
    libc::SYS_dup3,
    libc::SYS_faccessat,
    libc::SYS_faccessat2,
    libc::SYS_fallocate,
    libc::SYS_fcntl,
    libc::SYS_flock,
    libc::SYS_fstat,
    libc::SYS_fstatfs,
    libc::SYS_ftruncate,
    libc::SYS_getcwd,
    libc::SYS_getdents64,
    libc::SYS_ioctl,
    libc::SYS_lseek,
    libc::SYS_lstat,
    libc::SYS_memfd_create,
    libc::SYS_mkdir,
    libc::SYS_mkdirat,
    libc::SYS_newfstatat,
    libc::SYS_open,
    libc::SYS_openat,
    libc::SYS_pread64,
    libc::SYS_pwrite64,
    libc::SYS_read,
    libc::SYS_readlink,
    libc::SYS_readlinkat,
    libc::SYS_readv,
    libc::SYS_stat,
    libc::SYS_statfs,
    libc::SYS_statx,
    libc::SYS_write,
    libc::SYS_writev,
    // Waiting and messages
    libc::SYS_epoll_create1,
    libc::SYS_epoll_ctl,
    libc::SYS_epoll_pwait,
    libc::SYS_epoll_wait,
    libc::SYS_eventfd2,
    libc::SYS_futex,
    libc::SYS_getsockopt,
    libc::SYS_pipe2,
    libc::SYS_poll,
    libc::SYS_ppoll,
    libc::SYS_pselect6,
    libc::SYS_recvfrom,
    libc::SYS_recvmsg,
    libc::SYS_select,
    libc::SYS_sendmsg,
    libc::SYS_sendto,
    libc::SYS_signalfd4,
    libc::SYS_socketpair,
    // Memory
    libc::SYS_brk,
    libc::SYS_madvise,
    libc::SYS_mmap,
    libc::SYS_mprotect,
    libc::SYS_mremap,
    libc::SYS_msync,
    libc::SYS_munmap,
    // Processes, threads and signals. Users keep them to their own.
    libc::SYS_clone,
    libc::SYS_clone3,
    libc::SYS_execve,
    libc::SYS_exit,
    libc::SYS_exit_group,
    libc::SYS_kill,
    libc::SYS_membarrier,
    libc::SYS_prctl,
    libc::SYS_restart_syscall,
    libc::SYS_rseq,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_rt_sigreturn,
    libc::SYS_rt_sigtimedwait,
    libc::SYS_sched_getaffinity,
    libc::SYS_sched_getparam,
    libc::SYS_sched_getscheduler,
    libc::SYS_sched_setaffinity,
    libc::SYS_sched_setscheduler,
    libc::SYS_sched_yield,
    libc::SYS_set_robust_list,
    libc::SYS_set_tid_address,
    libc::SYS_setpgid,
    libc::SYS_setpriority,
    libc::SYS_sigaltstack,
    libc::SYS_tgkill,
    libc::SYS_wait4,
    libc::SYS_waitid,
    // What it is and what time it is
    libc::SYS_arch_prctl,
    libc::SYS_clock_getres,
    libc::SYS_clock_gettime,
    libc::SYS_clock_nanosleep,
    libc::SYS_getcpu,
    libc::SYS_getegid,
    libc::SYS_geteuid,
    libc::SYS_getgid,
    libc::SYS_getpid,
    libc::SYS_getppid,
    libc::SYS_getpriority,
    libc::SYS_getrandom,
    libc::SYS_getrusage,
    libc::SYS_gettid,
    libc::SYS_gettimeofday,
    libc::SYS_getuid,
    libc::SYS_nanosleep,
    libc::SYS_prlimit64,
    libc::SYS_sysinfo,
    libc::SYS_time,
    libc::SYS_uname,
];

/// The filter as Linux reads it: the call's number is compared with each that is allowed.
fn filter() -> Vec<libc::sock_filter> {
    const X86_64: u32 = 0xC000_003E;
    let step = |code: u32, jt: u8, jf: u8, k: u32| libc::sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    let load = |at| step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, at);
    let equals = |k, jt, jf| step(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, jt, jf, k);
    let answer = |k| step(libc::BPF_RET | libc::BPF_K, 0, 0, k);
    let mut steps = vec![
        // `struct seccomp_data`: the number, then the kind of processor that it is meant for.
        load(4),
        equals(X86_64, 1, 0),
        answer(libc::SECCOMP_RET_KILL_PROCESS),
        load(0),
    ];
    for &number in ALLOWED {
        // Never the numbers of x32, which have a bit of their own.
        steps.extend([equals(number as u32, 0, 1), answer(libc::SECCOMP_RET_ALLOW)]);
    }
    steps.push(answer(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32));
    steps
}

/// Hands out users.
pub struct Users(u32);

impl Users {
    pub fn new() -> Self {
        Self(FIRST_USER)
    }

    pub fn next(&mut self) -> io::Result<u32> {
        let user = self.0;
        // Nobody has made four thousand million connections. If somebody does, the guest starts again.
        self.0 = user.checked_add(1).ok_or(io::ErrorKind::QuotaExceeded)?;
        Ok(user)
    }
}

/// Everything that runs as one user.
pub struct Cell {
    user: u32,
}

impl Cell {
    /// Starts `program` in a cell of its own, with `input` as descriptor 0 and no other but those for messages.
    pub fn start(program: &mut Command, user: u32, input: OwnedFd) -> io::Result<Self> {
        let steps = filter();
        let confine = move || {
            let limit = |what, most| {
                let limit = libc::rlimit {
                    rlim_cur: most,
                    rlim_max: most,
                };
                // SAFETY: a valid limit.
                check(unsafe { libc::setrlimit(what, &raw const limit) })
            };
            limit(libc::RLIMIT_NPROC, TASKS)?;
            limit(libc::RLIMIT_CORE, 0)?;
            let filter = libc::sock_fprog {
                len: steps.len() as u16,
                filter: steps.as_ptr().cast_mut(),
            };
            // SAFETY: one group, no other pointers but `filter`, which lives until the call returns.
            unsafe {
                check(libc::setgroups(1, [CARD].as_ptr()))?;
                check(libc::setresgid(user, user, user))?;
                check(libc::setresuid(user, user, user))?;
                check(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
                check(libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &raw const filter,
                ))?;
            }
            Ok(())
        };
        // SAFETY: only system calls between the fork and the new program.
        unsafe { program.pre_exec(confine) };
        // Its number is not kept: `reap` may have taken it, and Linux given it to another. The user is never another's.
        drop(program.env_clear().stdin(input).spawn()?);
        Ok(Self { user })
    }
}

impl Drop for Cell {
    /// Kills everything in it, also what a render process that was taken over has started and hidden.
    fn drop(&mut self) {
        let user = self.user;
        let kill = move || {
            // SAFETY: no pointers. The signal goes to all that this process may send one to: `user`'s, and no one else is `KEEPER`. As its real
            // user is `KEEPER`, they cannot kill it first. Linux leaves out the sender, and starts no process that would slip away.
            unsafe {
                check(libc::setresuid(KEEPER, user, KEEPER))?;
                libc::kill(-1, libc::SIGKILL);
            }
            // There is nothing to start.
            Err(io::Error::from_raw_os_error(libc::EINTR))
        };
        // SAFETY: only system calls after the fork.
        let error = unsafe { Command::new("/").pre_exec(kill).spawn() }.err();
        // Then something may be left of it, and only a new start of the guest is sure to end that.
        assert_eq!(
            error.and_then(|error| error.raw_os_error()),
            Some(libc::EINTR),
            "a render process could not be ended"
        );
    }
}

/// Lets go of the processes that have ended. This program is the parent of all who have lost theirs.
pub fn reap() {
    // SAFETY: no pointer to write to.
    while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// The processes of `user` that have not ended.
    fn processes(user: u32) -> HashSet<i32> {
        let unit = |unit: fs::DirEntry| {
            let number = unit.file_name().to_str()?.parse().ok()?;
            let status = fs::read_to_string(unit.path().join("status")).ok()?;
            let is = |start: &str| status.lines().any(|line| line.starts_with(start));
            (is(&format!("Uid:\t{user}\t")) && !is("State:\tZ")).then_some(number)
        };
        let all = fs::read_dir("/proc").unwrap();
        all.filter_map(|one| unit(one.unwrap())).collect()
    }

    fn until(what: &str, is_so: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            reap();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Two render processes, one of them taken over. Run as root: `cargo test -- --ignored --exact cell::tests::are_apart`.
    #[test]
    #[ignore = "needs root"]
    fn are_apart() {
        // Everybody may read this copy. A home directory may be closed.
        let place = std::env::temp_dir().join(format!("driver-vm-cell-{}", std::process::id()));
        fs::create_dir(&place).unwrap();
        fs::set_permissions(&place, fs::Permissions::from_mode(0o755)).unwrap();
        let program = place.join("test");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let start = |user| {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let arguments = [
                "--ignored",
                "--exact",
                "--nocapture",
                "cell::tests::render_process",
            ];
            let cell = Cell::start(Command::new(&program).args(arguments), user, theirs.into());
            (cell.unwrap(), ours)
        };
        // Users that nobody has on the computer that builds, and others each time: what an earlier run left may still count.
        let first = 100_000 + 2 * std::process::id();
        let second = first + 1;
        let (victim, mut victims) = start(first);
        let (attacker, mut attackers) = start(second);
        let mut ready = [0];
        victims.read_exact(&mut ready).unwrap();
        attackers.read_exact(&mut ready).unwrap();
        let [target] = processes(first).into_iter().collect::<Vec<_>>()[..] else {
            panic!("not one process");
        };

        attackers.write_all(&target.to_le_bytes()).unwrap();
        let mut found = [0; 512];
        let mut length = 0;
        while !found[..length].ends_with(b"done\n") {
            let more = attackers.read(&mut found[length..]).unwrap();
            assert_ne!(more, 0, "{}", String::from_utf8_lossy(&found[..length]));
            length += more;
        }
        assert_eq!(String::from_utf8_lossy(&found[..length]), "done\n");
        assert_eq!(processes(first), [target].into());

        // Its first process ends, and its children replace themselves all the time, too fast to be seen in `/proc`. But each has
        // the socket, which ends with the last of them.
        let mut wait = |time| {
            attackers.set_read_timeout(Some(time)).unwrap();
            attackers.read(&mut [0]).map_err(|error| error.kind())
        };
        let alive = Err(io::ErrorKind::WouldBlock);
        assert_eq!(wait(Duration::from_secs(1)), alive, "no children");
        drop(attacker);
        assert_eq!(wait(Duration::from_secs(20)), Ok(0), "something is left");
        assert_eq!(processes(first), [target].into());
        drop(victim);
        until("the victim is left", || processes(first).is_empty());
        fs::remove_dir_all(place).unwrap();
    }

    /// Not a test of its own: what runs in the cells above.
    #[test]
    #[ignore = "started by the test above"]
    fn render_process() {
        // SAFETY: descriptor 0 is the socket from `are_apart`, and nothing else here uses it.
        let mut socket = unsafe { UnixStream::from_raw_fd(0) };
        socket.write_all(&[1]).unwrap();
        let mut target = [0; 4];
        // The victim is only told something when it ends.
        socket.read_exact(&mut target).unwrap();
        let target = i32::from_le_bytes(target);

        let mut found = String::new();
        let mut expect = |what: &str, result: i64, error| {
            let got = io::Error::last_os_error();
            if result != -1 || got.raw_os_error() != Some(error) {
                found += &format!("{what}: {result} {got}\n");
            }
        };
        let none = std::ptr::null_mut::<libc::c_void>();
        // SAFETY: none of these calls gets a pointer that it can write to.
        unsafe {
            expect(
                "kill",
                libc::kill(target, libc::SIGKILL).into(),
                libc::EPERM,
            );
            expect(
                "ptrace",
                libc::ptrace(libc::PTRACE_ATTACH, target, none, none),
                libc::ENOSYS,
            );
            let read = libc::process_vm_readv(target, none.cast(), 0, none.cast(), 0, 0);
            expect("process_vm_readv", read as i64, libc::ENOSYS);
            let open = libc::syscall(libc::SYS_pidfd_open, target, 0);
            expect("pidfd_open", open, libc::ENOSYS);
            let socket = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            expect("socket", socket.into(), libc::ENOSYS);
            expect("setuid", libc::setuid(0).into(), libc::ENOSYS);
            expect(
                "unshare",
                libc::unshare(libc::CLONE_NEWUSER).into(),
                libc::ENOSYS,
            );
        }
        for file in ["mem", "environ", "maps", "fd/0", "root/etc"] {
            if fs::File::open(format!("/proc/{target}/{file}")).is_ok() {
                found += &format!("opened its {file}\n");
            }
        }
        let own = fs::read_to_string("/proc/self/status").unwrap();
        for line in [
            &format!("Groups:\t{CARD} "),
            "NoNewPrivs:\t1",
            "Seccomp:\t2",
            "CapEff:\t0000000000000000",
        ] {
            if !own.lines().any(|own| own == line) {
                found += &format!("not {line}\n");
            }
        }
        // SAFETY: the child only makes system calls.
        unsafe {
            if libc::fork() == 0 {
                loop {
                    if libc::fork() > 0 {
                        libc::_exit(0);
                    }
                }
            }
        }
        found += "done\n";
        socket.write_all(found.as_bytes()).unwrap();
    }
}
