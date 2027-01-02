// SPDX-License-Identifier: MIT OR Apache-2.0

//! The shell, in user mode: the kernel has no shell of its own (moved out in
//! five steps, docs/reports/kernel-size-2026-12.md C1).
//!
//! The kernel starts the boot module `shell` with:
//! - `console`: its key queue and console output (`crate::terminal`);
//! - `spawner`: the right to start programs (ADR-0030), a budget of
//!   [`CHILDREN`] live children;
//! - `tfs`: a transferable send capability to the file service, which it
//!   passes on to each `tfs-client` it starts (`fs::shell_grant`);
//! - `power`: power off and restart, the authority the old kernel shell's
//!   `shutdown` and `reboot` had;
//! - `system-info`: read-only system information (`sys_info`, ABI 0.28)
//!   for `ps`, `mem`, `cpu`, `irq`, `cap list`, `log`, `security`, `acpi`,
//!   `pools` and `hwinfo`; not transferable;
//! - `launcher`: the starts that stay in the kernel (`launch`, ABI 0.29):
//!   copies of boot programs for `run` and `pair`, drivers, `display`,
//!   `session`, and the keyboard layout; not transferable;
//! - `settings`: send-only, for `theme` and `settings` (ADR-0028), as the
//!   GUI terminal has it; not on the install boot, and never
//!   `settings-desktop`;
//! - `net`: send-only, the network capability for `net` and `ping`
//!   (`crate::net`); not on the install boot;
//! - `image-tfs-client`: the `tfs-client` boot file to start from.
//! - `block-ro` and `image-fsread`: the disk's read-only endpoint for its
//!   other partitions and the `fsread` boot file (`foreign`, docs/FOREIGN_FS.md),
//!   when a disk is served.
//! - `image-rhai`: the script runner's boot file (`rhai`, ADR-0040), when
//!   there is a file service.
//!
//! Its arguments carry what it cannot ask the kernel for yet: the language
//! (`lang=` from the boot line, passed on unread: only the shell knows the
//! languages), the version line, the image's exact length and whether this
//! is an install boot.
//!
//! This thread then only moves console keys into the shell's queue and
//! starts the shell again when it ends. It never parses a line. If the
//! shell cannot start, or fails [`MAX_QUICK_FAILS`] times in a row soon
//! after starting, the kernel shows the recovery screen ([`recovery`]):
//! one key, Enter starts the shell again, R restarts the computer, S powers
//! it off. Its text is English, like every kernel message.

use crate::cap::{Object, flags, rights};
use crate::process::ExitStatus;
use crate::programs::{BootModuleGrant, Grant, StartError, Target, find_any, start_module_with_boot_modules};
use crate::terminal::{self, Terminal};
use crate::{OS_COMMIT, OS_VERSION, arch, println};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};

/// The boot module.
pub const MODULE: &str = "shell";
/// The script runner the shell starts for `rhai` (user/rhai-runner, ADR-0040).
const RHAI: &str = "rhai-runner";
/// Live children the shell may have at once.
pub const CHILDREN: u32 = 16;
/// Live copies that the Linux programs of one shell may have made of themselves, all together
/// (`process_clone`, ADR-0050). An app limits itself to as many (`MAX_PROCESSES` in `linux/src/shared/group.rs`).
pub const LINUX_COPIES: u32 = 1024;
/// The largest program image the shell is given (a boot file is copied
/// into a memory object of the shell's own).
const IMAGE_MAX: usize = 4 * 1024 * 1024;
/// A shell that fails within this time of starting counts as a quick fail.
const QUICK_END_MS: u64 = 10_000;
const MAX_QUICK_FAILS: u32 = 3;

/// The boot line's `lang=` value, up to 8 bytes, for the shell's arguments.
static LANG: crate::sync::Mutex<([u8; 8], usize)> = crate::sync::Mutex::new(([0; 8], 0));

/// Keep `lang=<code>` from the boot line. A code that is not short ASCII
/// letters is ignored (the shell then speaks English).
pub fn set_lang(code: &str) {
    if (1..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-') {
        let mut lang = LANG.lock();
        lang.0[..code.len()].copy_from_slice(code.as_bytes());
        lang.1 = code.len();
    }
}

/// The language the user chose last (boot line, `toren/boot.conf`, or the
/// shell's `lang` when it runs `install`); empty = not set.
pub fn lang() -> alloc::string::String {
    let lang = LANG.lock();
    // Only ASCII went in (`set_lang`).
    alloc::string::String::from(core::str::from_utf8(&lang.0[..lang.1]).unwrap_or(""))
}

#[derive(Debug)]
pub enum Error {
    NotInstalled,
    NoMemory,
    // Printed through `Debug` on the console.
    #[allow(dead_code)]
    Start(StartError),
}

/// Start the shell on `terminal`; `script` puts it in script mode
/// (`script=json`, the protocol of `test=json`).
#[cfg(feature = "test-support")]
pub fn start(terminal: &crate::mm::tryarc::TryArc<Terminal>, script: bool) -> Result<Arc<crate::process::Process>, Error> {
    start_module(MODULE, terminal, None, script)
}

/// Start a shell for a terminal window (ABI 0.33): on a new
/// pseudo-console, with the same capabilities as the screen's shell (the
/// same person uses both), and `windows`, if there is a desktop to ask for them. The window gets the returned `console-host`
/// object; closing its last capability kills this shell.
pub fn start_on_pty(windows: Option<Grant>) -> Result<(crate::mm::tryarc::TryArc<terminal::ConsoleHost>, Arc<crate::process::Process>), Error> {
    let (t, host) = Terminal::create_pty().ok_or(Error::NoMemory)?;
    let shell = start_module(MODULE, &t, windows, false)?;
    t.set_leader(&shell);
    Ok((host, shell))
}

/// `log-start` on the boot line: the shell writes the logs of this start to the USB stick by itself.
pub static LOG_START: AtomicBool = AtomicBool::new(false);

/// The arguments of a shell, and of the workers that are a shell without a console
/// (`crate::programs::log_worker` and `installed_apps`). `settings`: it can read the saved settings, so the first one
/// applies the choice about the hardware log.
pub fn common_args(settings: bool) -> alloc::string::String {
    let mut buf = [0u8; 48];
    alloc::format!(
        "lang={} version={} commit={} arch={} cpu={}{}",
        match lang().as_str() {
            "" => "en",
            l => l,
        },
        OS_VERSION,
        OS_COMMIT,
        arch::NAME,
        arch::cpu_model(&mut buf).replace(' ', "_"),
        if settings && crate::syslog::take_choice() { " hwlog=saved" } else { "" },
    )
}

fn start_module(name: &str, terminal: &crate::mm::tryarc::TryArc<Terminal>, windows: Option<Grant>, script: bool) -> Result<Arc<crate::process::Process>, Error> {
    let Some(Target::Module(module)) = find_any(name) else { return Err(Error::NotInstalled) };
    let spawner = crate::programs::spawn::Spawner::create(CHILDREN).ok_or(Error::NoMemory)?;
    let copier = crate::programs::spawn::Spawner::create(LINUX_COPIES).ok_or(Error::NoMemory)?;
    let power = crate::power::PowerCap::create().ok_or(Error::NoMemory)?;
    let mut grants = alloc::vec::Vec::new();
    let info = crate::sysinfo::SystemInfoCap::create().ok_or(Error::NoMemory)?;
    let launcher = crate::launcher::LauncherCap::create().ok_or(Error::NoMemory)?;
    grants.try_reserve_exact(16).map_err(|_| Error::NoMemory)?;
    grants.push(Grant { name: "console", object: Object::Console(terminal.clone()), rights: rights::READ | rights::WRITE, under: None, flags: flags::TRANSFERABLE });
    grants.push(Grant { name: "spawner", object: Object::Spawner(spawner), rights: rights::SEND, under: None, flags: 0 });
    grants.push(Grant { name: crate::power::CAP, object: Object::Power(power), rights: rights::SEND, under: None, flags: 0 });
    grants.push(Grant { name: crate::sysinfo::CAP, object: Object::SystemInfo(info), rights: rights::READ, under: None, flags: 0 });
    grants.push(Grant { name: crate::launcher::CAP, object: Object::Launcher(launcher), rights: rights::SEND, under: None, flags: 0 });
    // The shell hands it to the runtime of a Linux program (`linux`) and cannot
    // use it itself (ADR-0047).
    grants.push(Grant { name: "new-code", object: Object::NewCode, rights: rights::EXECUTE, under: None, flags: flags::TRANSFERABLE });
    // Also only for that runtime: it can make copies of itself, and start nothing else (ADR-0050).
    grants.push(Grant { name: "copier", object: Object::Spawner(copier), rights: rights::EXECUTE, under: None, flags: flags::TRANSFERABLE });
    // Also only for that runtime: it can ask the desktop for windows (ADR-0055).
    grants.extend(windows);
    // Without a file service the shell still runs; its file commands say so.
    let files = match crate::fs::shell_grant() {
        Ok(tfs) => {
            grants.push(tfs);
            true
        }
        Err(e) => {
            println!("Shell: no file service for the user shell ({e:?})");
            false
        }
    };
    let mut choice = false;
    // `theme` and `settings` (ADR-0028): the same send-only `settings`
    // grant as the GUI terminal, never `settings-desktop`. Not on the
    // install boot, whose files are the installer's, not the user's.
    if files && !crate::fs::install_boot() && let Some(settings) = crate::settings::client_grant() {
        grants.push(settings);
        choice = true;
    }
    if !crate::fs::install_boot() && let Some(net) = crate::net::client_grant() {
        grants.push(net);
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        grants.extend(crate::virtual_guest::host::wifi_grant());
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    grants.extend(crate::virtual_guest::host::sound_grant().into_iter().chain(crate::virtual_guest::host::graphics_grant()));
    // Without a served disk there is nothing foreign to read: no `foreign` command.
    let foreign = crate::fs::foreign_grant();
    let fsread = foreign.as_ref().and_then(|_| BootModuleGrant::find(crate::fs::FSREAD, "image-fsread", IMAGE_MAX));
    if let (Some(grant), Some(_)) = (foreign, &fsread) {
        grants.push(grant);
        // FAT/exFAT writing (`foreign put/mkdir/rm`): the shell hands it to `fsread` only for
        // those commands. Never in the install boot (`fat_grant` is `None` there).
        if let Some(fat) = crate::fs::fat_grant() {
            grants.push(fat);
        }
    }
    let image = BootModuleGrant::find(crate::fs::CLIENT, "image-tfs-client", IMAGE_MAX);
    // `rhai` (ADR-0040): only with a file service, where scripts are read from.
    let rhai = if files { BootModuleGrant::find(RHAI, "image-rhai", IMAGE_MAX) } else { None };
    let args = alloc::format!(
        "{} tfs-client={} fsread={} rhai={}{}{}",
        common_args(choice),
        image.as_ref().map_or(0, |i| i.len()),
        fsread.as_ref().map_or(0, |i| i.len()),
        rhai.as_ref().map_or(0, |i| i.len()),
        if script { " script=json" } else { "" },
        match (crate::fs::install_boot(), crate::fs::update_boot()) {
            (true, true) => " update",
            (true, false) => " install",
            // The first shell alone: each save stops the USB keyboard.
            _ if LOG_START.swap(false, Ordering::Relaxed) => " log-start",
            _ => "",
        },
    );
    let mut files = alloc::vec::Vec::new();
    files.try_reserve_exact(3).map_err(|_| Error::NoMemory)?;
    files.extend([image, fsread, rhai].into_iter().flatten());
    start_module_with_boot_modules(module, &args, &grants, &files).map_err(Error::Start)
}

/// The boot module that asks for the disk's password or recovery key.
pub const UNLOCK: &str = "unlock";

/// Before the shell or the desktop: if the file service found an encrypted
/// pool, let `unlock` ask for its password or recovery key on the console
/// (user/unlock) and wait until it ends. It ends at once when there is
/// nothing to unlock. Whatever it ends with, the boot goes on: a pool left
/// locked only makes file requests fail.
pub fn unlock_disk() {
    unlock_with(None);
}

/// `unlock_disk` for the test cases: type `lines` into `unlock` (`"\t"`
/// is the Tab key alone), then wait. The exit status, or `None` when it did
/// not start.
#[cfg(feature = "test-cases")]
pub fn unlock_disk_typed(lines: &[&str]) -> Option<ExitStatus> {
    unlock_with(Some(lines))
}

fn unlock_with(script: Option<&[&str]>) -> Option<ExitStatus> {
    let Some(Target::Module(module)) = find_any(UNLOCK) else { return None };
    let tfs = crate::fs::unlock_grant().ok()?;
    let Some(t) = Terminal::create() else {
        println!("Unlock: out of memory");
        return None;
    };
    let console = Grant { name: "console", object: Object::Console(t.clone()), rights: rights::READ | rights::WRITE, under: None, flags: flags::TRANSFERABLE };
    let status = match start_module_with_boot_modules(module, "", &[console, tfs], &[]) {
        Ok(p) => {
            for line in script.unwrap_or(&[]) {
                if *line == "\t" {
                    t.push(terminal::KEY_TAB);
                } else {
                    type_line(&t, line);
                }
            }
            let status = pump(&p, &t, &mut || {});
            if !matches!(status, ExitStatus::Exited(0 | 2)) {
                println!("Unlock: ended ({status:?}); the disk stays locked");
            }
            Some(status)
        }
        Err(e) => {
            println!("Unlock: cannot start ({e:?}); the disk stays locked");
            None
        }
    };
    t.unbind();
    status
}

/// Run the user shell for good: start it, move console keys to it, start
/// it again when it ends; the recovery screen when it keeps failing.
pub fn run() -> ! {
    let action = match supervise(MODULE, &mut wait_key) {
        Choice::Restart => crate::power::Action::Restart,
        Choice::PowerOff => crate::power::Action::PowerOff,
    };
    crate::power::shutdown(action)
}

/// What the recovery screen asks the kernel to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Restart,
    PowerOff,
}

/// Start `module` as the shell again and again. Returns only when it has
/// failed [`MAX_QUICK_FAILS`] times in a row and the person chose restart
/// or power off on the recovery screen. An ordinary `exit` starts a fresh
/// shell and is never a failure.
fn supervise(module: &str, next_key: &mut dyn FnMut() -> crate::arch::Key) -> Choice {
    let mut quick_fails = 0;
    loop {
        let started = crate::time::uptime_ms();
        let failed = match Terminal::create() {
            None => {
                println!("Shell: out of memory for the shell");
                true
            }
            Some(t) => match start_module(module, &t, None, false) {
                Err(e) => {
                    println!("Shell: cannot start the shell ({e:?})");
                    true
                }
                Ok(shell) => {
                    let mut steady = Steady::new();
                    let status = pump(&shell, &t, &mut || steady.look());
                    t.unbind();
                    if status != ExitStatus::Exited(0) {
                        println!("Shell: the shell ended ({status:?}), starting it again");
                    }
                    status != ExitStatus::Exited(0)
                }
            },
        };
        if !failed || crate::time::uptime_ms().saturating_sub(started) >= QUICK_END_MS {
            quick_fails = 0;
        } else {
            quick_fails += 1;
        }
        if quick_fails < MAX_QUICK_FAILS {
            continue;
        }
        match recovery(next_key) {
            Some(choice) => return choice,
            None => quick_fails = 0,
        }
    }
}

/// The recovery screen: one key at a time, never a line (no parsing in
/// ring 0). None = start the shell again.
fn recovery(next_key: &mut dyn FnMut() -> crate::arch::Key) -> Option<Choice> {
    use crate::arch::Key;
    use crate::console::Color;
    crate::cprint!(Color::Red, "\nThe shell keeps failing.\n");
    crate::cprint!(Color::Bright, "Enter: start the shell again   R: restart   S: power off\n");
    loop {
        match next_key() {
            Key::Enter => return None,
            Key::Char('r' | 'R') => return Some(Choice::Restart),
            Key::Char('s' | 'S') => return Some(Choice::PowerOff),
            _ => {}
        }
    }
}

/// The next console key, sleeping until one comes.
fn wait_key() -> crate::arch::Key {
    loop {
        if let Some(key) = crate::input::poll_console() {
            return key;
        }
        crate::input::wait();
    }
}

/// How long the shell, and in a desktop boot the desktop, must have run without
/// ending before the system counts as working (ADR-0058 section 2).
const STEADY_MS: u64 = 60_000;

/// The system was started with the desktop (`gui-desktop`).
static DESKTOP_BOOT: AtomicBool = AtomicBool::new(false);

pub fn set_desktop_boot() {
    DESKTOP_BOOT.store(true, Ordering::Relaxed);
}

/// Watches that the running shell and the program that holds the display stay
/// the same for [`STEADY_MS`], then tells the file service once.
struct Steady {
    since: u64,
    display: u64,
    done: bool,
}

impl Steady {
    fn new() -> Steady {
        Steady { since: crate::time::uptime_ms(), display: crate::display::holder(), done: false }
    }

    fn look(&mut self) {
        if self.done {
            return;
        }
        let (now, display) = (crate::time::uptime_ms(), crate::display::holder());
        let missing = DESKTOP_BOOT.load(Ordering::Relaxed) && display == 0;
        if display != self.display || missing {
            (self.since, self.display) = (now, display);
        } else if now.saturating_sub(self.since) >= STEADY_MS {
            self.done = true;
            crate::fs::system_works();
        }
    }
}

/// Move console keys to the shell until it has ended. `look` is called at every turn.
fn pump(shell: &crate::process::Process, t: &Terminal, look: &mut dyn FnMut()) -> ExitStatus {
    loop {
        look();
        while let Some(key) = crate::input::poll_console() {
            if let Some(k) = terminal::encode(key) {
                t.push(k);
            }
        }
        if let Some(status) = shell.status() {
            return status;
        }
        crate::input::wait();
    }
}

/// Type `line` into the shell as a person would: never more keys than the
/// queue holds at once.
fn type_line(t: &Terminal, line: &str) {
    let type_key = |k: u32| {
        let deadline = crate::time::uptime_ms() + 10_000;
        while t.pending() > 0 && crate::time::uptime_ms() < deadline {
            crate::sched::sleep_ms(1);
        }
        t.push(k);
    };
    line.chars().for_each(|c| type_key(c as u32));
    type_key(terminal::KEY_ENTER);
}

/// [`type_line`] for the install test case (`crate::test`).
#[cfg(feature = "test-cases")]
pub fn type_into(t: &Terminal, line: &str) {
    type_line(t, line);
}

/// Wait until the shell has started a child (a process named
/// `spawn::CHILD_NAME`) and every such child has ended, at most 10 s.
#[cfg(feature = "test-cases")]
fn wait_spawned_done() {
    let spawned = || crate::sched::processes().iter().any(|p| p.name() == crate::programs::spawn::CHILD_NAME);
    let now = crate::time::uptime_ms();
    let (appear, deadline) = (now + 2_000, now + 10_000);
    // A child that already printed and ended is never seen: then this
    // waits the 2 s.
    while !spawned() && crate::time::uptime_ms() < appear {
        crate::sched::sleep_ms(1);
    }
    while spawned() && crate::time::uptime_ms() < deadline {
        crate::sched::sleep_ms(5);
    }
}

/// How many crashes of programs the event log holds.
#[cfg(feature = "test-cases")]
fn faults_logged() -> usize {
    let mut faults = 0;
    crate::event::for_each(&mut |event| faults += usize::from(event.id == crate::event::EventId::UserFault));
    faults
}

/// Test cases (`test.rs`): start the user shell, type `lines` and `exit`,
/// and wait for it to end, at most 30 s. Its output goes to the console
/// (and serial port), where tests/run.sh checks it. `reboot` and
/// `shutdown` never come back here. None if the shell could not start.
#[cfg(feature = "test-support")]
pub fn run_lines(lines: &[&str]) -> Option<ExitStatus> {
    use crate::test::line;
    let t = Terminal::create()?;
    let shell = match start(&t, false) {
        Ok(p) => p,
        Err(e) => {
            line(format_args!("user shell start failed {e:?}"));
            return None;
        }
    };
    for cmd in lines.iter().copied().chain(["exit"]) {
        type_line(&t, cmd);
    }
    let status = shell.wait(30_000);
    t.unbind();
    status
}

/// `test=json`: run `commands` with `--json` in the user shell's script
/// mode, then `exit`. The shell prints the `TEST: json-begin`/`json-end`
/// markers and the JSON itself on the console (serial port), which
/// tests/check_json.py checks. True if the shell ended with 0.
#[cfg(feature = "test-support")]
pub fn script_json(commands: &[&str]) -> bool {
    use crate::test::line;
    let Some(t) = Terminal::create() else { return false };
    let shell = match start(&t, true) {
        Ok(p) => p,
        Err(e) => {
            line(format_args!("json fail user shell start {e:?}"));
            return false;
        }
    };
    for cmd in commands.iter().copied().chain(["exit"]) {
        type_line(&t, cmd);
    }
    // `run hello --json` waits up to 10 s; the rest is quick.
    let status = shell.wait(60_000);
    t.unbind();
    let ok = status == Some(ExitStatus::Exited(0));
    if !ok {
        line(format_args!("json fail user shell ended {status:?}"));
    }
    ok
}

/// `test=user_shell`: type lines into the user shell and check what it
/// prints, then that it ends cleanly on `exit` and leaves nothing behind
/// (children ended, budget back). Uses the file service in RAM.
#[cfg(feature = "test-cases")]
pub fn test_case() -> bool {
    use crate::test::line;
    /// What the same line answers on x86-64 and on aarch64, where nothing reads PCI, a clock or
    /// ACPI (QEMU gives a device tree instead) and there is no installer yet.
    const fn on(x86: &'static str, arm: &'static str) -> &'static str {
        if cfg!(target_arch = "aarch64") { arm } else { x86 }
    }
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
        // Scripts (ADR-0040): output, arguments, exit code, errors with their place, and the
        // call depth limit on the real stack (the operation limit takes too long under TCG;
        // user/rhai-runner's host tests cover it). After `history`, which keeps 16 lines.
        ("write /u/t.rhai let x = 6; print(x * 7); print(ARGS[1]);", ""),
        ("rhai /u/t.rhai a b", "42\nb\n"),
        ("write /u/e.rhai print(1); exit(3);", ""),
        ("rhai /u/e.rhai", "Exited(3)"),
        ("write /u/bad.rhai let = 1;", ""),
        ("rhai /u/bad.rhai", "/u/bad.rhai, line 1, column 5: syntax error"),
        ("write /u/deep.rhai fn f(n) { f(n + 1) } f(0);", ""),
        ("rhai /u/deep.rhai", "more than 48 levels deep"),
        ("rhai /u/none.rhai", "/u/none.rhai: no such file"),
        ("rhai", "Usage: rhai"),
        // System information (`sys_info`, ABI 0.28): text and `--json`.
        ("ps", " shell"),
        ("ps --json", "\"processes\":[{"),
        ("mem", "Physical RAM (managed):"),
        ("mem", "reserved for Toren"),
        ("mem --json", "\"system_programs\":"),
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
        // A crash with all of its fields: the reason is the last of six.
        ("run crash fault", ""),
        ("log", " reason=null"),
        // The lines of programs are there, with the program (ADR-0046).
        ("log system", on("ahci-driver[", "tfs-server[")),
        ("log system 1", "\n\x1b[90m1/"),
        ("log system all", "every line kept"),
        ("log system 5 --json", "\"lines\":[{\"number\":"),
        ("log system 0", "Usage: log"),
        // On from the start, and its first lines are still there.
        ("log hw all", "hardware log on"),
        ("log hw --json", "\"on\":true"),
        ("log hw off --json", "{\"ok\":true,\"on\":false}"),
        ("log hw", "hardware log off"),
        ("log hw on", "Hardware log on."),
        ("log hw on off", "Usage: log"),
        ("security", "NX (data cannot be executed)"),
        ("security --json", "\"nx\":true"),
        ("acpi", on("ACPI tables:", "No ACPI found.")),
        ("acpi --json", "\"tables\":["),
        ("pools", "System RAM"),
        ("pools --json", "\"kind\":\"system\""),
        ("lang sv", "svenska"),
        ("mem", "Fysiskt RAM (hanterat):"),
        ("lang en", "English"),
        ("hwinfo", "Firmware  "),
        // The network service without a driver (docs/NETWORK.md).
        ("net", "No network device"),
        ("ping 10.0.2.2", "10.0.2.2: not connected"),
        ("ping example.org", "example.org: not connected"),
        ("ping", "Usage: ping"),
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
        // Step 4 (ABI 0.30): `--json` for the rest of `test=json`, `run`
        // with the program's captured output, `install` through the
        // kernel, and the kernel's own tests as boot-line cases.
        ("ver --json", "\"os\":\"Toren OS\""),
        ("date", on(" UTC", "No real-time clock reading.")),
        ("date --json", on("\"utc\":\"", "\"utc\":null")),
        ("uptime", "Up:"),
        ("uptime --json", "\"uptime_ms\":"),
        ("locale --json", "\"keymap\":\"se\",\"timezone\":\"UTC\""),
        ("run hello --json", "\"program\":\"hello\",\"status\":\"exited\",\"code\":0,\"output\":\"Hello from user mode (ring 3).\\n\"}"),
        ("run nosuch --json", "\"error\":\"unknown_program\""),
        ("install", "Toren is installed from its USB stick or CD: start the computer from it and choose \"Install Toren OS\" in the boot menu."),
        ("selftest", "test=selftest"),
        ("crash", "test=crash:"),
        // Settings (ADR-0028 section 7): the same `settings` grant as the
        // GUI terminal; desktop layout keys stay the compositor's.
        ("theme", "* \x1b[1;97mnight"),
        ("theme set day", "theme.selected = day"),
        ("theme list", "* \x1b[1;97mday"),
        ("settings get theme.selected", "day"),
        ("settings", "theme.selected = \x1b[1;97mday"),
        ("theme set pink", "Unknown theme"),
        ("settings set desktop.layout_locked true", "changed on the desktop"),
        ("settings set no.such 1", "Unknown setting"),
        ("settings set input.repeat_delay_ms 5", "Invalid value: 5"),
        ("settings reset theme.selected", "theme.selected = night"),
        ("whoami", "root"),
    ];
    /// Steps that start programs which print and end on their own.
    const STARTS: &[&str] = &["run elftest from-user-shell", "pair ipc-demo ipc-demo-server ipc-demo-client"];
    /// `run` returns when the program has started; the next line looks for its crash.
    const CRASHES: &str = "run crash fault";
    if let Err(e) = crate::fs::start() {
        line(format_args!("user_shell fail fs {e:?}"));
        return false;
    }
    let Some(t) = Terminal::create() else { return false };
    let info_ok = crate::sysinfo::test_cap_and_records();
    line(format_args!("user_shell {} sys_info cap and records", if info_ok { "ok" } else { "FAIL" }));
    let launch_ok = crate::launcher::test_cap_and_requests();
    line(format_args!("user_shell {} launcher cap and requests", if launch_ok { "ok" } else { "FAIL" }));
    let recovery_ok = test_recovery();
    line(format_args!("user_shell {} recovery screen", if recovery_ok { "ok" } else { "FAIL" }));
    let pty_unit = terminal::test_pty_unit();
    line(format_args!("user_shell {} pseudo-console", if pty_unit { "ok" } else { "FAIL" }));
    let pty_ok = test_pty();
    let keymap = arch::keymap();
    let mut pass = info_ok && launch_ok && recovery_ok && pty_unit && pty_ok;
    let mut shell = None;
    const PROMPT: &str = "toren:/> \x1b[0m";
    let out = crate::syscall::capture_debug_write(|| {
        let p = match start(&t, false) {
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
        for (typed, cmd) in lines.enumerate() {
            // At most one line ahead of the shell, as a quick person would: while a
            // command runs it keeps 64 keys, and no line here is longer.
            let deadline = crate::time::uptime_ms() + 10_000;
            while crate::syscall::capture_count(PROMPT) < typed && crate::time::uptime_ms() < deadline {
                crate::sched::sleep_ms(1);
            }
            if cmd == "exit" {
                // Up arrow brings back the last line; Ctrl+C drops it.
                type_key(terminal::KEY_UP);
                type_key(terminal::KEY_CTRL_C);
            }
            let faults = faults_logged();
            type_line(&t, cmd);
            if cmd == CRASHES {
                let deadline = crate::time::uptime_ms() + 10_000;
                while faults_logged() == faults && crate::time::uptime_ms() < deadline {
                    crate::sched::sleep_ms(1);
                }
            }
            // Let the programs these lines start finish printing before
            // the next line is typed: output that lands inside an echoed
            // line hides it from the matcher below.
            if STARTS.contains(&cmd) {
                wait_spawned_done();
            }
        }
        shell = p.wait(30_000);
    });
    let out = alloc::string::String::from_utf8_lossy(&out);
    // Each step's output follows its prompt and echoed line and comes
    // before the next prompt. A program that `run` or `pair` started may
    // print between a prompt and the echo of the next line.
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

/// The recovery screen with keys from a list: only Enter, R and S act, in
/// either case; a shell that cannot start reaches the screen after
/// [`MAX_QUICK_FAILS`] tries, and Enter tries that many again.
#[cfg(feature = "test-cases")]
fn test_recovery() -> bool {
    use crate::arch::Key;
    use crate::test::line;
    let keys = |list: &'static [Key]| {
        let mut i = 0;
        move || {
            let k = list.get(i).copied().unwrap_or(Key::Char('s'));
            i += 1;
            k
        }
    };
    let cases: [(&[Key], Option<Choice>); 4] = [
        (&[Key::Char('x'), Key::Up, Key::CtrlC, Key::Char('r')], Some(Choice::Restart)),
        (&[Key::Char('R')], Some(Choice::Restart)),
        (&[Key::Tab, Key::Char('S')], Some(Choice::PowerOff)),
        (&[Key::Char('q'), Key::Enter], None),
    ];
    let mut ok = true;
    for (list, want) in cases {
        let got = recovery(&mut keys(list));
        if got != want {
            line(format_args!("user_shell recovery {list:?} gave {got:?}, want {want:?}"));
            ok = false;
        }
    }
    // A shell that is not there: three failed starts, the screen; Enter,
    // three more, the screen again; S.
    let mut shown = 0;
    let mut next = |list: &[Key]| {
        let k = list[shown.min(list.len() - 1)];
        shown += 1;
        k
    };
    let starts = crate::time::uptime_ms();
    let choice = supervise("no-such-shell", &mut || next(&[Key::Enter, Key::Char('s')]));
    let quick = crate::time::uptime_ms().saturating_sub(starts) < QUICK_END_MS;
    if choice != Choice::PowerOff || shown != 2 || !quick {
        line(format_args!("user_shell recovery missing shell gave {choice:?} after {shown} screens"));
        ok = false;
    }
    ok
}

/// A shell on a pseudo-console, as a terminal window drives it: typed keys
/// reach it, its output and its children's come back through the host and
/// never on the screen's console, `exit` ends it and the host then reads
/// `PEER_DEAD`; closing the host kills a running shell.
#[cfg(feature = "test-cases")]
fn test_pty() -> bool {
    use crate::test::line;
    let check = |what: &str, ok: bool| {
        line(format_args!("user_shell {} pty {what}", if ok { "ok" } else { "FAIL" }));
        ok
    };
    let type_text = |host: &terminal::ConsoleHost, text: &str| {
        for k in text.chars().map(|c| c as u32).chain([terminal::KEY_ENTER]) {
            let deadline = crate::time::uptime_ms() + 10_000;
            while host.terminal().host_push(&[k]) == Err(crate::syscall::WOULD_BLOCK) && crate::time::uptime_ms() < deadline {
                crate::sched::sleep_ms(1);
            }
        }
    };
    // Read output until `want` appeared (true) or 10 s passed; `PEER_DEAD`
    // ends the read too.
    let read_until = |host: &terminal::ConsoleHost, out: &mut alloc::string::String, want: &str| -> Result<bool, u64> {
        let deadline = crate::time::uptime_ms() + 10_000;
        let mut buf = [0u8; 512];
        while !out.contains(want) && crate::time::uptime_ms() < deadline {
            match host.terminal().pty_read(&mut buf)? {
                0 => crate::sched::sleep_ms(2),
                n => out.push_str(core::str::from_utf8(&buf[..n]).unwrap_or("\u{fffd}")),
            }
        }
        Ok(out.contains(want))
    };
    let mut ok = true;
    let mut screen = alloc::vec::Vec::new();
    let mut out = alloc::string::String::new();
    let started = crate::syscall::capture_debug_write(|| {
        let (host, shell) = match start_on_pty(None) {
            Ok(s) => s,
            Err(e) => {
                ok = check(&alloc::format!("start {e:?}"), false);
                return;
            }
        };
        ok &= check("prompt", read_until(&host, &mut out, "toren:/> ") == Ok(true));
        type_text(&host, "echo through the window");
        ok &= check("echo", read_until(&host, &mut out, "\nthrough the window\n") == Ok(true));
        // A child without captured output writes to its parent's window.
        type_text(&host, "run hello");
        ok &= check("child output", read_until(&host, &mut out, "Hello from user mode") == Ok(true));
        ok &= check("same capabilities", {
            type_text(&host, "cap list");
            read_until(&host, &mut out, "launcher") == Ok(true)
        });
        type_text(&host, "exit");
        let deadline = crate::time::uptime_ms() + 10_000;
        let mut buf = [0u8; 512];
        let ended = loop {
            match host.terminal().pty_read(&mut buf) {
                Err(crate::syscall::PEER_DEAD) => break true,
                _ if crate::time::uptime_ms() >= deadline => break false,
                _ => crate::sched::sleep_ms(2),
            }
        };
        ok &= check("exit reads PEER_DEAD", ended && shell.wait(5_000) == Some(ExitStatus::Exited(0)));
        ok &= check("keys after exit", host.terminal().host_push(&['x' as u32]) == Err(crate::syscall::PEER_DEAD));
        // Hangup: the window closes while its shell runs.
        match start_on_pty(None) {
            Ok((host, shell)) => {
                let mut prompt = alloc::string::String::new();
                ok &= check("second prompt", read_until(&host, &mut prompt, "toren:/> ") == Ok(true));
                drop(host);
                ok &= check("hangup kills", shell.wait(5_000) == Some(ExitStatus::Killed));
            }
            Err(e) => ok = check(&alloc::format!("second start {e:?}"), false),
        }
        screen = crate::syscall::capture_drain();
    });
    screen.extend_from_slice(&started);
    let quiet = !alloc::string::String::from_utf8_lossy(&screen).contains("through the window");
    ok &= check("nothing on the screen", quiet);
    if !ok {
        line(format_args!("user_shell pty output {out:?}"));
    }
    ok
}
