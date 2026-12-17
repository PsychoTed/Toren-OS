// SPDX-License-Identifier: MIT OR Apache-2.0

//! The shell in user mode (`shell=user` on the boot line; step 1 of moving
//! the shell out of the kernel, docs/reports/kernel-size-2026-12.md C1).
//!
//! The kernel starts the boot module `shell` with:
//! - `console`: its key queue and console output (`crate::terminal`);
//! - `spawner`: the right to start programs (ADR-0030), a budget of
//!   [`CHILDREN`] live children;
//! - `tfs`: a transferable send capability to the file service, which it
//!   passes on to each `tfs-client` it starts (`fs::shell_grant`);
//! - `power`: power off and restart, the authority the kernel shell's
//!   `shutdown` and `reboot` have;
//! - `system-info`: read-only system information (`sys_info`, ABI 0.28)
//!   for `ps`, `mem`, `cpu`, `irq`, `cap list`, `log`, `security`, `acpi`,
//!   `pools` and `hwinfo`; not transferable;
//! - `launcher`: the starts that stay in the kernel (`launch`, ABI 0.29):
//!   copies of boot programs for `run` and `pair`, drivers, `display`,
//!   `session`, and the keyboard layout; not transferable;
//! - `image-tfs-client`: the `tfs-client` boot file to start from.
//!
//! Its arguments carry what it cannot ask the kernel for yet: the language,
//! the version line and the image's exact length.
//!
//! This thread then only moves console keys into the shell's queue and
//! starts the shell again when it ends. It never parses a line. If the
//! shell cannot start, or ends [`MAX_QUICK_ENDS`] times in a row soon after
//! starting, the kernel shell takes over (until the user shell becomes the
//! default and the kernel shell is removed).

use crate::cap::{Object, rights};
use crate::process::ExitStatus;
use crate::programs::{BootModuleGrant, Grant, StartError, Target, find_any, start_module_with_boot_modules};
use crate::terminal::{self, Terminal};
use crate::{OS_COMMIT, OS_VERSION, arch, println};
use alloc::sync::Arc;

/// The boot module.
pub const MODULE: &str = "shell";
/// Live children the shell may have at once.
const CHILDREN: u32 = 16;
/// The largest program image the shell is given (a boot file is copied
/// into a memory object of the shell's own).
const IMAGE_MAX: usize = 4 * 1024 * 1024;
/// A shell that ends within this time of starting counts as a quick end.
const QUICK_END_MS: u64 = 10_000;
const MAX_QUICK_ENDS: u32 = 3;

#[derive(Debug)]
pub enum Error {
    NotInstalled,
    NoMemory,
    // Printed through `Debug` on the console.
    #[allow(dead_code)]
    Start(StartError),
}

/// Start the shell on `terminal`.
pub fn start(terminal: &crate::mm::tryarc::TryArc<Terminal>) -> Result<Arc<crate::process::Process>, Error> {
    let Some(Target::Module(module)) = find_any(MODULE) else { return Err(Error::NotInstalled) };
    let spawner = crate::programs::spawn::Spawner::create(CHILDREN).ok_or(Error::NoMemory)?;
    let power = crate::power::PowerCap::create().ok_or(Error::NoMemory)?;
    let mut grants = alloc::vec::Vec::new();
    let info = crate::sysinfo::SystemInfoCap::create().ok_or(Error::NoMemory)?;
    let launcher = crate::launcher::LauncherCap::create().ok_or(Error::NoMemory)?;
    grants.try_reserve_exact(6).map_err(|_| Error::NoMemory)?;
    grants.push(Grant { name: "console", object: Object::Console(terminal.clone()), rights: rights::READ | rights::WRITE, under: None, flags: 0 });
    grants.push(Grant { name: "spawner", object: Object::Spawner(spawner), rights: rights::SEND, under: None, flags: 0 });
    grants.push(Grant { name: crate::power::CAP, object: Object::Power(power), rights: rights::SEND, under: None, flags: 0 });
    grants.push(Grant { name: crate::sysinfo::CAP, object: Object::SystemInfo(info), rights: rights::READ, under: None, flags: 0 });
    grants.push(Grant { name: crate::launcher::CAP, object: Object::Launcher(launcher), rights: rights::SEND, under: None, flags: 0 });
    // Without a file service the shell still runs; its file commands say so.
    match crate::fs::shell_grant() {
        Ok(tfs) => grants.push(tfs),
        Err(e) => println!("Shell: no file service for the user shell ({e:?})"),
    }
    let image = BootModuleGrant::find(crate::fs::CLIENT, "image-tfs-client", IMAGE_MAX);
    let mut buf = [0u8; 48];
    let args = alloc::format!(
        "lang={} tfs-client={} version={} commit={} arch={} cpu={}",
        crate::i18n::lang().code(),
        image.as_ref().map_or(0, |i| i.len()),
        OS_VERSION,
        OS_COMMIT,
        arch::NAME,
        arch::cpu_model(&mut buf).replace(' ', "_"),
    );
    let files: &[BootModuleGrant] = match &image {
        Some(i) => core::slice::from_ref(i),
        None => &[],
    };
    start_module_with_boot_modules(module, &args, &grants, files).map_err(Error::Start)
}

/// Run the user shell for good: start it, move console keys to it, start
/// it again when it ends. Falls back to the kernel shell (module comment).
pub fn run() -> ! {
    let mut quick_ends = 0;
    loop {
        let Some(t) = Terminal::create() else {
            println!("Shell: out of memory for the user shell, using the kernel shell");
            break;
        };
        let shell = match start(&t) {
            Ok(p) => p,
            Err(e) => {
                println!("Shell: cannot start the user shell ({e:?}), using the kernel shell");
                break;
            }
        };
        let started = crate::time::uptime_ms();
        let status = pump(&shell, &t);
        t.unbind();
        if crate::time::uptime_ms().saturating_sub(started) < QUICK_END_MS {
            quick_ends += 1;
        } else {
            quick_ends = 0;
        }
        // An ordinary `exit` starts a fresh shell too: there is always one.
        if status != ExitStatus::Exited(0) {
            println!("Shell: the user shell ended ({status:?}), starting it again");
        }
        if quick_ends >= MAX_QUICK_ENDS {
            println!("Shell: the user shell keeps ending, using the kernel shell");
            break;
        }
    }
    crate::shell::run()
}

/// Move console keys to the shell until it has ended.
fn pump(shell: &crate::process::Process, t: &Terminal) -> ExitStatus {
    loop {
        while let Some(key) = crate::input::poll_console() {
            if let Some(k) = terminal::encode(key) {
                t.push(k);
            }
        }
        if let Some(status) = shell.status() {
            return status;
        }
        crate::sched::wait();
    }
}

/// `test=user_shell`: type lines into the user shell and check what it
/// prints, then that it ends cleanly on `exit` and leaves nothing behind
/// (children ended, budget back). Uses the file service in RAM.
pub fn test_case() -> bool {
    use crate::test::line;
    const STEPS: &[(&str, &str)] = &[
        ("echo hello user mode", "hello user mode\n"),
        ("ver", "Toren OS"),
        ("ls /", "readme.txt"),
        ("mkdir /u", ""),
        ("write /u/a.txt typed in ring 3", ""),
        ("cat /u/a.txt", "typed in ring 3\n"),
        ("cat /u/none", "no such file"),
        ("nosuchcmd", "Unknown command: nosuchcmd"),
        ("lang sv", "svenska"),
        ("help", "Visar den här listan"),
        ("lang en", "English"),
        ("history", "echo hello user mode"),
        // System information (`sys_info`, ABI 0.28): text and `--json`.
        ("ps", " shell"),
        ("ps --json", "\"processes\":[{"),
        ("mem", "Physical RAM (managed):"),
        ("mem -v", "regions in the memory map"),
        ("mem --json", "\"phys_total\":"),
        ("cpu", "Architecture:"),
        ("cpu --json", "\"cores\":[{\"cpu\":0"),
        ("irq", "timer"),
        ("irq --json", "\"timer\":"),
        ("cap list", "system-info"),
        ("cap list 99999", "No such process: 99999"),
        ("cap list --json", "\"kind\":\"console\""),
        ("log", "Events since start:"),
        ("log --json", "\"events\":["),
        ("security", "NX (data cannot be executed)"),
        ("security --json", "\"nx\":true"),
        ("acpi", "ACPI tables:"),
        ("acpi --json", "\"tables\":["),
        ("pools", "System RAM"),
        ("pools --json", "\"kind\":\"system\""),
        ("lang sv", "svenska"),
        ("mem", "Fysiskt RAM (hanterat):"),
        ("lang en", "English"),
        ("hwinfo", "Firmware  "),
        // Starting programs (`launcher`, ABI 0.29): `run` and `pair` spawn
        // copies of boot programs; the rest asks the kernel.
        ("cap list", "launcher"),
        ("run", "elftest"),
        ("run nosuch", "Unknown program: nosuch"),
        ("run elftest from-user-shell", "Started process"),
        ("pair ipc-demo ipc-demo-server ipc-demo-client", "(ipc-demo-client)"),
        ("pair only-two elftest", "Usage: pair"),
        ("display", "Usage: display"),
        ("session nosuch", "Unknown program: nosuch"),
        ("driver revoke 0000:00:1f.7", "No active PCI assignment"),
        ("driver 0000:00:20.0 elftest", "Invalid PCI address"),
        ("keymap us", "US English (us)"),
        ("keymap xx", "Unknown keyboard layout: xx"),
        ("lang sv", "svenska"),
        ("locale", "Tangentbord: amerikanskt (us)"),
        ("lang en", "English"),
        ("keymap se", "Swedish (se)"),
        ("whoami", "root"),
    ];
    if let Err(e) = crate::fs::start() {
        line(format_args!("user_shell fail fs {e:?}"));
        return false;
    }
    let Some(t) = Terminal::create() else { return false };
    let info_ok = crate::sysinfo::test_cap_and_records();
    line(format_args!("user_shell {} sys_info cap and records", if info_ok { "ok" } else { "FAIL" }));
    let launch_ok = crate::launcher::test_cap_and_requests();
    line(format_args!("user_shell {} launcher cap and requests", if launch_ok { "ok" } else { "FAIL" }));
    let keymap = arch::keymap();
    let mut pass = info_ok && launch_ok;
    let mut shell = None;
    let out = crate::syscall::capture_debug_write(|| {
        let p = match start(&t) {
            Ok(p) => p,
            Err(e) => {
                line(format_args!("user_shell fail start {e:?}"));
                return;
            }
        };
        // Type as a person would: never more than the queue holds.
        let type_key = |k: u32| {
            let deadline = crate::time::uptime_ms() + 10_000;
            while t.pending() > 0 && crate::time::uptime_ms() < deadline {
                crate::sched::sleep_ms(1);
            }
            t.push(k);
        };
        let lines = STEPS.iter().map(|s| s.0).chain(["exit"]);
        for cmd in lines {
            if cmd == "exit" {
                // Up arrow brings back the last line; Ctrl+C drops it.
                type_key(terminal::KEY_UP);
                type_key(terminal::KEY_CTRL_C);
            }
            cmd.chars().for_each(|c| type_key(c as u32));
            type_key(terminal::KEY_ENTER);
        }
        shell = p.wait(30_000);
    });
    let out = alloc::string::String::from_utf8_lossy(&out);
    // Each step's output follows its prompt and echoed line and comes
    // before the next prompt. A program that `run` or `pair` started may
    // print between a prompt and the echo of the next line.
    const PROMPT: &str = "toren:/> \x1b[0m";
    let mut rest: &str = &out;
    for &(cmd, want) in STEPS {
        let typed = alloc::format!("{cmd}\n");
        let echoed = rest.find(PROMPT).and_then(|p| {
            let after = &rest[p + PROMPT.len()..];
            let at = after.find(&typed)?;
            // Only the echo itself, never a later line's text.
            (!after[..at].contains(PROMPT)).then_some(p + PROMPT.len() + at)
        });
        let ok = match echoed {
            Some(at) => {
                rest = &rest[at + typed.len()..];
                let end = rest.find(PROMPT).unwrap_or(rest.len());
                rest[..end].contains(want)
            }
            None => false,
        };
        line(format_args!("user_shell {} {cmd:?} -> {want:?}", if ok { "ok" } else { "FAIL" }));
        pass &= ok;
    }
    // The programs `run` and `pair` started did their work (their output
    // comes while the shell reads the next lines).
    for want in ["elftest: OK args=from-user-shell", "ipc-demo: OK"] {
        let ok = out.contains(want);
        line(format_args!("user_shell {} started program printed {want:?}", if ok { "ok" } else { "FAIL" }));
        pass &= ok;
    }
    arch::set_keymap(keymap);
    // Up brought back `whoami`, Ctrl+C dropped it.
    let cancelled = rest.contains("whoami\x1b[90m^C");
    line(format_args!("user_shell {} up+ctrl-c", if cancelled { "ok" } else { "FAIL" }));
    pass &= cancelled;
    let ended = shell == Some(ExitStatus::Exited(0));
    line(format_args!("user_shell {} exit -> {shell:?}", if ended { "ok" } else { "FAIL" }));
    pass &= ended;
    if !pass {
        line(format_args!("user_shell output {:?}", out));
    }
    t.unbind();
    pass
}
