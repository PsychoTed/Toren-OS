//! The cases that drive the whole system: the shell, the file service, foreign
//! file systems, the installer, power. Only with the cargo feature
//! `test-cases`, never in the kernel that ships (docs/TESTING.md, "Three
//! kernels"); `tests/check-shipped-kernel.py` holds that.

use super::{exit, line};
use crate::arch;

pub(super) const USB_KEYBOARD_SHELL: u8 = 238;
/// The file service: TFS in RAM through `tfs-server` and `tfs-client`.
const TFS: u8 = 237;
/// The file service on a virtio-blk disk, across two boots (tests/run.sh).
const TFS_DISK: u8 = 235;
/// Programs that use more memory than there is, with a disk to swap to (tests/run.sh makes it).
const SWAP: u8 = 177;
/// A sector of the disk cannot be read.
const UNREADABLE: u8 = 175;
/// The same with a disk that fails while they run.
const SWAP_FAILS: u8 = 176;
/// The driver VM ends without a word and is started again (tests/driver_vm_restart.py).
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
const DRIVER_VM_RESTART: u8 = 218;
const INSTALL: u8 = 232;
/// An encrypted pool on a virtio-blk disk unlocked at boot by `unlock`
/// (tests/run.sh makes the disk): with the password, or the recovery key.
const TFS_UNLOCK: u8 = 228;
const TFS_UNLOCK_RECOVERY: u8 = 227;
/// `shutdown` with the file service on a disk, across two boots (tests/run.sh).
const POWEROFF: u8 = 231;
/// `reboot`: the ACPI reset register restarts the machine (tests/run.sh).
const REBOOT: u8 = 230;
/// The shell in user mode (`crate::user_shell`): typed lines and output.
const USER_SHELL: u8 = 229;
/// Foreign file systems on the disk's other partitions through `fsread` (tests/run.sh makes
/// the disk): a GPT disk with a Toren partition, and an MBR disk with logical partitions.
const FOREIGN_FS: u8 = 226;
const FOREIGN_FS_MBR: u8 = 225;
/// A network card lent to the driver VM, whose program is killed (ADR-0067).
const DRIVER_VM_LEND: u8 = 180;
/// A network card that is not lent.
const DRIVER_VM_REFUSED: u8 = 179;
/// The choice of network cards, while the driver VM runs.
const DRIVER_VM_CARDS: u8 = 178;
/// A driver package, with the sound guest as what it consists of.
const DRIVER_VM_PACKAGE: u8 = 174;
/// `test=install_*`: how to type the confirmation code, and the exit code
/// the installer must give for it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallTyping {
    /// The code as shown.
    Code,
    /// The code in lower case with spaces between the characters.
    CodeLoose,
    /// The code with its first character changed.
    WrongCode,
    /// The code as shown, then a disk that is not encrypted (choice 2).
    Plain,
    /// The code as shown, in the "Update Toren OS" boot: no questions.
    Update,
}
static INSTALL_CASE: crate::sync::Mutex<(InstallTyping, u32)> = crate::sync::Mutex::new((InstallTyping::Code, 0));
/// The case that the value of `test=` names, 0 if it is none of these.
pub(super) fn set(value: &str) -> u8 {
    match value {
        "usb_keyboard_shell" => USB_KEYBOARD_SHELL,
        "tfs" => TFS,
        "driver_vm_lend" | "driver_vm_lend_sound" => DRIVER_VM_LEND,
        "driver_vm_refused" | "driver_vm_refused_list" | "driver_vm_refused_sound" => DRIVER_VM_REFUSED,
        "driver_vm_cards" => DRIVER_VM_CARDS,
        "driver_vm_package_sound" => DRIVER_VM_PACKAGE,
        "tfs_disk" => TFS_DISK,
        "swap" => SWAP,
        "unreadable" => UNREADABLE,
        "swap_fails" => SWAP_FAILS,
        "tfs_unlock" => TFS_UNLOCK,
        "tfs_unlock_recovery" => TFS_UNLOCK_RECOVERY,
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        "driver_vm_restart" => DRIVER_VM_RESTART,
        "poweroff" => POWEROFF,
        "reboot" => REBOOT,
        "user_shell" => USER_SHELL,
        "foreign_fs" => FOREIGN_FS,
        "foreign_fs_mbr" => FOREIGN_FS_MBR,
        "install_virtio" | "install_ahci" | "install_cancel" | "install_refused" | "install_plain" | "update" | "update_cancel" | "update_refused" => {
            *INSTALL_CASE.lock() = match value {
                "install_virtio" => (InstallTyping::Code, 0),
                "install_plain" => (InstallTyping::Plain, 0),
                // Case and spaces do not matter.
                "install_ahci" => (InstallTyping::CodeLoose, 0),
                "install_cancel" | "update_cancel" => (InstallTyping::WrongCode, 2),
                "update" => (InstallTyping::Update, 0),
                "update_refused" => (InstallTyping::Update, 1),
                _ => (InstallTyping::Code, 2),
            };
            INSTALL
        }
        _ => 0,
    }
}

/// Run `case` if it is one of these.
pub(super) fn run(case: u8) {
    if case == TFS {
        exit(tfs_case());
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == DRIVER_VM_LEND {
        let ok = crate::virtual_guest::host::test_lend();
        line(format_args!("driver_vm_lend {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == DRIVER_VM_REFUSED {
        let ok = crate::virtual_guest::host::test_refused();
        line(format_args!("driver_vm_refused {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == DRIVER_VM_CARDS {
        let ok = crate::virtual_guest::host::test_cards();
        line(format_args!("driver_vm_cards {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == DRIVER_VM_PACKAGE {
        let ok = crate::virtual_guest::packages::test();
        line(format_args!("driver_vm_package {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    if case == TFS_DISK {
        exit(tfs_disk_case());
    }
    if case == UNREADABLE {
        exit(unreadable_case());
    }
    if case == SWAP || case == SWAP_FAILS {
        exit(swap_case(case == SWAP_FAILS));
    }
    if case == USER_SHELL {
        exit(crate::user_shell::test_case());
    }
    if case == FOREIGN_FS || case == FOREIGN_FS_MBR {
        exit(foreign_fs_case(case == FOREIGN_FS_MBR));
    }
    if case == TFS_UNLOCK || case == TFS_UNLOCK_RECOVERY {
        exit(tfs_unlock_case(case == TFS_UNLOCK_RECOVERY));
    }
    if case == INSTALL {
        exit(install_case());
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == DRIVER_VM_RESTART {
        driver_vm_restart_case();
    }
    if case == POWEROFF {
        exit(poweroff_case());
    }
    if case == REBOOT {
        // As a normal boot: the file service runs, and `reboot` stops it.
        if let Err(e) = crate::fs::start() {
            line(format_args!("reboot file service not started: {e:?}"));
        }
        line(format_args!("reboot requested"));
        crate::user_shell::run_lines(&["reboot"]);
        line(format_args!("result fail reason=still_running"));
        exit(false);
    }
}

/// The default-boot USB keyboard: start the persistent driver as a normal
/// boot does, then read console keys the way the shell does until Enter.
/// tests/xhci_input.py types "toren", Shift+a, holds k (key repeat),
/// unplugs and plugs the keyboard back in, then types "ok" and Enter. Then
/// the test takes the screen, as the compositor would, and the script
/// moves the USB mouse and clicks: pointer events reach the owner's queue.
pub(super) fn usb_keyboard_shell() -> bool {
    use crate::arch::Key;
    if arch::pci::start_usb_input() == 0 {
        line(format_args!("usb_keyboard_shell fail no_driver"));
        return false;
    }
    let deadline = crate::sched::deadline_after_ms(60_000);
    let mut typed = [0u8; 64];
    let mut len = 0;
    let done = loop {
        if crate::time::ticks() >= deadline {
            break false;
        }
        match crate::input::poll_console() {
            Some(Key::Enter) => break true,
            Some(Key::Char(c)) if c.is_ascii() && len < typed.len() => {
                typed[len] = c as u8;
                len += 1;
            }
            Some(_) => {}
            None => crate::sched::sleep_ms(1),
        }
    };
    let typed = core::str::from_utf8(&typed[..len]).unwrap_or("");
    let repeats = typed.strip_prefix("torenA").and_then(|rest| rest.strip_suffix("ok"))
        .filter(|held| held.bytes().all(|b| b == b'k'))
        .map_or(0, str::len);
    // Holding k for 1.5 s: one press, then about 10 repeats (500 ms delay,
    // 92 ms period). Five or more (a press and four repeats) leaves room
    // for a slow CI host.
    let pass = done && repeats >= 5;
    line(format_args!("usb_keyboard_shell {} typed={typed} held={repeats}", if pass { "pass" } else { "fail" }));
    pass && usb_pointer()
}

fn usb_pointer() -> bool {
    use crate::input::{AXIS_X, AXIS_Y, BUTTON_LEFT, Event, KIND_BUTTON, KIND_MOVE};
    let Ok(_claimed) = crate::display::claim() else {
        line(format_args!("usb_pointer fail claim"));
        return false;
    };
    // A pid no process has: the test thread itself reads the queue.
    crate::display::bind(u64::MAX >> 1);
    let Some(queue) = crate::display::input_owner() else { return false };
    line(format_args!("usb_pointer ready"));
    let deadline = crate::sched::deadline_after_ms(30_000);
    let (mut x, mut y, mut pressed, mut released) = (0i64, 0i64, false, false);
    let mut announced = false;
    let mut events = [Event { kind: 0, code: 0, value: 0, time_ms: 0 }; 16];
    while !(released && x > 0 && y > 0) && crate::time::ticks() < deadline {
        let n = queue.read(&mut events);
        for e in &events[..n] {
            match (e.kind, e.code) {
                (KIND_MOVE, AXIS_X) => x += i64::from(e.value),
                (KIND_MOVE, AXIS_Y) => y += i64::from(e.value),
                (KIND_BUTTON, BUTTON_LEFT) if e.value == 1 => pressed = true,
                (KIND_BUTTON, BUTTON_LEFT) if pressed => released = true,
                _ => {}
            }
        }
        if !announced && x > 0 && y > 0 {
            announced = true;
            line(format_args!("usb_pointer moved"));
        }
        if n == 0 {
            crate::sched::sleep_ms(1);
        }
    }
    let pass = released && x > 0 && y > 0;
    line(format_args!("usb_pointer {} x={x} y={y} pressed={pressed} released={released}", if pass { "pass" } else { "fail" }));
    pass
}

/// `test=tfs`: the shell's file commands against the RAM volume, each run
/// through `tfs-client` as the shell does: (command, exit code, text the
/// output must contain). Ends with a failed request, then checks that the
/// volume still works after it (the server remounts on errors).
fn tfs_case() -> bool {
    const STEPS: &[(&str, u32, &str)] = &[
        ("ls /", 0, "readme.txt"),
        ("cat /readme.txt", 0, "Welcome to Toren OS"),
        ("mkdir /docs", 0, ""),
        ("mkdir /docs", 1, "already exists"),
        ("write /docs/a.txt hello from tfs", 0, ""),
        ("cat docs/a.txt", 0, "hello from tfs\n"),
        ("ls /docs", 0, "a.txt"),
        ("ls --json /docs", 0, "{\"path\":\"/docs\",\"entries\":[{\"name\":\"a.txt\",\"kind\":\"file\",\"size\":15}]}"),
        ("rm /docs", 1, "not empty"),
        ("rm /docs/a.txt", 0, ""),
        ("rm /docs", 0, ""),
        ("cat /docs/a.txt", 1, "no such file"),
        ("write /readme.txt/x y", 1, "not a directory"),
        // The folder is `system`, with the files that come with Toren (`tfs-server/src/shipped.rs`).
        ("ls /", 0, "1 file(s), 1 dir(s)"),
    ];
    // ADR-0028: the settings directories, through the two endpoints. `true`:
    // with the settings service's rights (`tfs-settings`), else an ordinary
    // client's. A save is a write to a temporary file and a rename over the
    // old file.
    const SETTINGS_STEPS: &[(bool, &str, u32, &str)] = &[
        (false, "mkdir /system/settings", 1, "permission denied"),
        (true, "mkdir /system", 0, ""),
        (true, "mkdir /system/settings", 0, ""),
        (true, "write /system/settings/a.tmp v=1", 0, ""),
        (true, "mv /system/settings/a.tmp /system/settings/a.conf", 0, ""),
        (true, "write /system/settings/a.tmp v=2", 0, ""),
        (true, "mv /system/settings/a.tmp /system/settings/a.conf", 0, ""),
        (true, "cat /system/settings/a.conf", 0, "v=2\n"),
        (true, "ls /system/settings", 0, "1 file(s), 0 dir(s)"),
        (false, "cat /system/settings/a.conf", 1, "permission denied"),
        (false, "cat /docs/../system/./settings/a.conf", 1, "permission denied"),
        (false, "write /system/settings/a.conf x", 1, "permission denied"),
        (false, "mv /system /old", 1, "permission denied"),
        (false, "rm /system", 1, "not empty"),
        (false, "ls /system", 0, "settings"),
        (true, "cat /readme.txt", 1, "permission denied"),
        (true, "write /evil.txt x", 1, "permission denied"),
        (true, "mv /system/settings/a.conf /a.conf", 1, "permission denied"),
        (true, "lsblk", 1, "permission denied"),
        (false, "write /b.tmp hi", 0, ""),
        (false, "mv /b.tmp /b.txt", 0, ""),
        (false, "cat /b.txt", 0, "hi\n"),
        (true, "cat /system/settings/a.conf", 0, "v=2\n"),
    ];
    if let Err(e) = crate::fs::start() {
        line(format_args!("tfs fail start {:?}", e));
        return false;
    }
    let mut pass = true;
    let steps = STEPS.iter().map(|&(cmd, code, want)| (false, cmd, code, want)).chain(SETTINGS_STEPS.iter().copied());
    for (settings, cmd, want_code, want) in steps {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| {
            result = Some(if settings { crate::fs::run_as_settings(cmd) } else { crate::fs::run(cmd) })
        });
        let output = alloc::string::String::from_utf8_lossy(&output);
        let ok = matches!(result, Some(Ok(crate::process::ExitStatus::Exited(c))) if c == want_code) && output.contains(want);
        let who = if settings { "settings " } else { "" };
        line(format_args!("tfs {} {who}{cmd} -> {:?} {:?}", if ok { "ok" } else { "FAIL" }, result, output));
        pass &= ok;
    }
    // ADR-0037: the powerbox endpoint. Unbadged it is an ordinary client
    // (never the settings); `powerbox-check` grants a folder and then works
    // only through the badged capabilities the server minted.
    const POWERBOX_STEPS: &[(bool, &str, u32, &str)] = &[
        (false, "mkdir /pb", 0, ""),
        (true, "powerbox-check /pb", 0, "powerbox-check pass"),
        (false, "cat /pb/picked.txt", 0, "saved through a grant"),
        (true, "cat /system/settings/a.conf", 1, "permission denied"),
        (true, "powerbox-check /system/settings", 1, "permission denied"),
        (false, "rm /pb/picked.txt", 0, ""),
        (false, "rm /pb", 0, ""),
    ];
    for &(powerbox, cmd, want_code, want) in POWERBOX_STEPS {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| {
            result = Some(if powerbox { crate::fs::run_as_powerbox(cmd) } else { crate::fs::run(cmd) })
        });
        let output = alloc::string::String::from_utf8_lossy(&output);
        let ok = matches!(result, Some(Ok(crate::process::ExitStatus::Exited(c))) if c == want_code) && output.contains(want);
        let who = if powerbox { "powerbox " } else { "" };
        line(format_args!("tfs {} {who}{cmd} -> {:?} {:?}", if ok { "ok" } else { "FAIL" }, result, output));
        pass &= ok;
    }
    // ADR-0028 section 6: the compositor's layout endpoint is not the one
    // every desktop process gets.
    let grants = crate::settings::test_grants();
    line(format_args!("tfs {} settings grants -> {:?}", if grants == Some(true) { "ok" } else { "FAIL" }, grants));
    pass &= grants == Some(true);
    line(format_args!("result {}", if pass { "pass" } else { "fail" }));
    pass
}

/// `test=swap`: three programs at once use more memory than the computer has, while files are written and read on the same disk. Each
/// finds in its memory what it wrote. With `fails` the disk stops working for the swap partition: then programs may end, but only
/// because of that, the others find what they wrote, and the system goes on, though one of the programs sleeps and never comes back to
/// what it has lost.
fn swap_case(fails: bool) -> bool {
    use crate::process::ExitStatus;
    const EACH: u64 = 200;
    let started = crate::fs::start().is_ok();
    let from = crate::time::uptime_ms();
    while crate::mm::stow::stats().disk == 0 && crate::time::uptime_ms() - from < 10_000 {
        crate::sched::sleep_ms(20);
    }
    let stats = crate::mm::stats();
    let there = crate::mm::stow::stats().disk * crate::mm::PAGE_SIZE >> 20;
    line(format_args!("swap total={} free={} disk={there} MiB", stats.phys_total >> 20, stats.phys_free >> 20));
    let Some(probe) = crate::programs::find_any("elftest") else { return false };
    let args = alloc::format!("swap {EACH}");
    let mut programs: alloc::vec::Vec<_> = (0..3).filter_map(|_| crate::programs::start_any(probe.clone(), &args).ok()).collect();
    // It ends only if its memory is needed for what others were promised.
    let mut sleeps = fails.then(|| crate::programs::start_any(probe.clone(), &alloc::format!("{args} stay")).ok()).flatten();
    // The partition is larger than what the computer's memory has room for the records of.
    let bounded = there <= crate::mm::stow::MOST_TIMES * (stats.phys_total >> 20);
    let mut ok = started && there > 0 && bounded && programs.len() == 3 && sleeps.is_some() == fails && 3 * EACH > stats.phys_total >> 20;
    let mut files = 0;
    while !programs.is_empty() && crate::time::uptime_ms() - from < 400_000 {
        // Who holds a program that has ended holds its memory too.
        programs.retain(|p| {
            let Some(status) = p.status() else { return true };
            line(format_args!("swap program {status:?}"));
            // Never that a page is wrong.
            ok &= status == ExitStatus::Exited(0) || fails && !matches!(status, ExitStatus::Exited(_));
            false
        });
        sleeps = sleeps.filter(|p| p.status().is_none());
        let text = alloc::format!("number {files} while the memory is full");
        let mut back = alloc::vec::Vec::new();
        let written = crate::fs::run(&alloc::format!("write /swap.txt {text}"));
        let mut read = None;
        back.extend(crate::syscall::capture_debug_write(|| {
            read = Some(crate::fs::run("cat /swap.txt"));
        }));
        // What any program said meanwhile was taken, also that `swap-service` has lost its disk (`tests/run.sh` looks for it).
        if fails && !back.is_empty() {
            line(format_args!("swap meanwhile {}", alloc::string::String::from_utf8_lossy(&back).trim_end()));
        }
        // The driver gives the whole disk up at the first error, and the files are on the same one.
        if !fails && !(matches!(written, Ok(ExitStatus::Exited(0))) && alloc::string::String::from_utf8_lossy(&back).contains(&text)) {
            line(format_args!("swap file {files} {written:?} {read:?} {:?}", alloc::string::String::from_utf8_lossy(&back)));
            ok = false;
        }
        files += 1;
        crate::sched::sleep_ms(300);
    }
    ok &= programs.is_empty();
    drop(programs);
    if fails {
        let until = crate::time::uptime_ms() + 20_000;
        while crate::mm::frame::owes() && crate::time::uptime_ms() < until {
            sleeps = sleeps.filter(|p| p.status().is_none());
            crate::sched::sleep_ms(50);
        }
        let left = crate::mm::frame::available(crate::mm::frame::Account::Kernel);
        let failed = crate::mm::stow::stats().disk == 0;
        line(format_args!("swap failed={failed} left for the kernel={left} pages, one still sleeps={}", sleeps.is_some()));
        ok &= failed && left > 0;
        if let Some(p) = sleeps {
            p.kill();
        }
    }
    // The system goes on, whatever became of the disk, with the memory that there is.
    let small = crate::programs::start_any(probe, "swap 20").ok().and_then(|p| p.wait(20_000));
    line(format_args!("swap afterwards {small:?}"));
    ok &= small == Some(ExitStatus::Exited(0));
    let after = crate::mm::stow::stats();
    line(format_args!(
        "swap files={files} written={} read={} MiB, left: stowed={} in_memory={} on_disk={} free={} MiB, {} ms",
        after.written >> 20,
        after.read >> 20,
        after.stowed,
        after.in_memory,
        after.on_disk,
        crate::mm::stats().phys_free >> 20,
        crate::time::uptime_ms() - from
    ));
    ok &= after.written > 0 && (fails || after.read > 0) && files > 0;
    line(format_args!("result {}", if ok { "pass" } else { "fail" }));
    ok
}

/// `test=unreadable`: the first boot writes three files. In the second one the disk cannot read what the one in the middle holds
/// (tests/run.sh). Only that file is lost: the others can be read, and more can be written.
fn unreadable_case() -> bool {
    let start = crate::fs::start().is_ok();
    let run = |cmd: &str| {
        let mut done = false;
        let output = crate::syscall::capture_debug_write(|| done = matches!(crate::fs::run(cmd), Ok(crate::process::ExitStatus::Exited(0))));
        (done, alloc::string::String::from_utf8_lossy(&output).into_owned())
    };
    // Large enough to have blocks of their own.
    let text = |name: &str| {
        let mut text = alloc::format!("This is {name}.");
        for n in 0..300u32 {
            text += &alloc::format!(" {}", n.wrapping_mul(2_654_435_761));
        }
        text
    };
    let files = ["the first one", "the one in the middle", "the last one"].map(text);
    let holds = |n: usize| {
        let (done, output) = run(&alloc::format!("cat /{n}.txt"));
        // The drivers' messages are in it too.
        for message in output.lines().filter(|l| l.contains(": WARNING ") || l.contains("refusing further requests")) {
            line(format_args!("{message}"));
        }
        done && output.contains(files[n].as_str())
    };
    let first = run("cat /0.txt").1.contains("no such file");
    let ok = if first {
        (0..3).all(|n| run(&alloc::format!("write /{n}.txt {}", files[n])).0 && holds(n))
    } else {
        // Again after it, and it stays lost.
        let bad = (0..3).all(|_| !holds(1) && holds(0) && holds(2));
        bad && run("write /3.txt written afterwards").0 && run("cat /3.txt").1.contains("written afterwards")
    };
    line(format_args!("unreadable phase={} start={start} ok={ok}", if first { "write" } else { "read" }));
    line(format_args!("result {}", if start && ok { "pass" } else { "fail" }));
    start && ok
}

/// `test=tfs_disk`: boot twice on the same disk image (tests/run.sh). The
/// first boot finds no `/a.txt` and writes it; the second must read it back.
/// The script checks which boot did what from the server's console lines, so
/// a pool that was formatted again on the second boot fails the case.
/// The recovery key of the test disk tests/run.sh makes (key bytes 0x42),
/// four letters per word, as a person may type it.
const TEST_RECOVERY_WORDS: &str = "dras bamb moun loya cate canc anim emba dras bamb moun loya \
    cate canc anim emba dras bamb moun loya cate canc anim emba";

/// `test=tfs_unlock[_recovery]`: an encrypted pool (tests/run.sh writes it
/// into the disk's Toren partition; password `test`) is locked after the
/// file service starts, so file commands fail and nothing is kept in RAM;
/// `unlock` refuses a wrong password (a full Argon2id run, so its memory is
/// mapped and given back) and then opens the pool with the password or,
/// after Tab, the recovery words; files then read and write, and `unlock`
/// run again ends at once (nothing to unlock).
fn tfs_unlock_case(recovery: bool) -> bool {
    let run = |cmd: &str| {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| result = Some(crate::fs::run(cmd)));
        let code = match result {
            Some(Ok(crate::process::ExitStatus::Exited(c))) => Some(c),
            _ => None,
        };
        (code, alloc::string::String::from_utf8_lossy(&output).into_owned())
    };
    if let Err(e) = crate::fs::start() {
        line(format_args!("tfs_unlock fail start {:?}", e));
        return false;
    }
    let (code, out) = run("cat /readme.txt");
    let locked = code == Some(1) && out.contains("locked");
    line(format_args!("tfs_unlock locked {} {code:?}", if locked { "pass" } else { "fail" }));
    let script: &[&str] = if recovery { &["nope", "\t", TEST_RECOVERY_WORDS] } else { &["nope", "test"] };
    let status = crate::user_shell::unlock_disk_typed(script);
    let unlocked = status == Some(crate::process::ExitStatus::Exited(0));
    line(format_args!("tfs_unlock unlocked {} {status:?}", if unlocked { "pass" } else { "fail" }));
    let (code, out) = run("cat /readme.txt");
    let read = code == Some(0) && out.contains("Welcome to Toren OS");
    let written = run("write /a.txt unlocked").0 == Some(0) && run("cat /a.txt").1.contains("unlocked");
    line(format_args!("tfs_unlock files {}", if read && written { "pass" } else { "fail" }));
    let again = crate::user_shell::unlock_disk_typed(&[]) == Some(crate::process::ExitStatus::Exited(0));
    line(format_args!("tfs_unlock again {}", if again { "pass" } else { "fail" }));
    let pass = locked && unlocked && read && written && again;
    line(format_args!("result {}", if pass { "pass" } else { "fail" }));
    pass
}

fn tfs_disk_case() -> bool {
    const TEXT: &str = "persisted across reboot";
    let run = |cmd: &str| {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| result = Some(crate::fs::run(cmd)));
        let code = match result {
            Some(Ok(crate::process::ExitStatus::Exited(c))) => Some(c),
            _ => None,
        };
        (code, alloc::string::String::from_utf8_lossy(&output).into_owned())
    };
    if let Err(e) = crate::fs::start() {
        line(format_args!("tfs_disk fail start {:?}", e));
        return false;
    }
    let (mut code, mut output) = run("cat /a.txt");
    // A disk the installer made is encrypted: unlock it with the password
    // the install case chose, as a person would at the prompt.
    if code == Some(1) && output.contains("locked") {
        let status = crate::user_shell::unlock_disk_typed(&[INSTALL_TEST_PASSWORD]);
        line(format_args!("tfs_disk unlock {status:?}"));
        (code, output) = run("cat /a.txt");
    }
    let pass = match code {
        Some(0) if output.contains(TEXT) => {
            line(format_args!("tfs_disk phase=read pass"));
            true
        }
        Some(1) if output.contains("no such file") => {
            let written = run("write /a.txt persisted across reboot").0 == Some(0);
            let (code, back) = run("cat /a.txt");
            let pass = written && code == Some(0) && back.contains(TEXT);
            line(format_args!("tfs_disk phase=write {}", if pass { "pass" } else { "fail" }));
            pass
        }
        _ => {
            line(format_args!("tfs_disk fail cat {code:?} {output:?}"));
            false
        }
    };
    // The disk listing goes straight to the console; tests/run.sh checks it.
    let listed = matches!(crate::fs::run("lsblk"), Ok(crate::process::ExitStatus::Exited(0)));
    line(format_args!("tfs_disk lsblk {}", if listed { "pass" } else { "fail" }));
    // The hardware report goes to the console too; tests/run.sh checks its lines.
    #[cfg(target_arch = "x86_64")]
    crate::user_shell::run_lines(&["hwinfo"]);
    line(format_args!("result {}", if pass { "pass" } else { "fail" }));
    pass
}

/// `test=foreign_fs` and `test=foreign_fs_mbr`: read the file systems of tests/foreign-fs
/// images placed in the disk's partitions (tests/gpt_disk.py `foreign` and `foreign-mbr`)
/// through `fsread`, copy files into TFS, and check what must be refused. The listing and the
/// `copy` lines (with each file's CRC-32) go to the console; tests/run.sh checks them, and that
/// the disk did not change outside the Toren partition.
fn foreign_fs_case(mbr: bool) -> bool {
    const HELLO: &str = "Hello from Toren!";
    let run = |cmd: &str| {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| result = Some(crate::fs::foreign_run(cmd)));
        let code = match result {
            Some(Ok(crate::process::ExitStatus::Exited(c))) => Some(c),
            _ => None,
        };
        let output = alloc::string::String::from_utf8_lossy(&output).into_owned();
        crate::print!("{output}");
        (code, output)
    };
    if let Err(e) = crate::fs::start() {
        line(format_args!("foreign_fs fail start {:?}", e));
        return false;
    }
    let mut pass = true;
    let mut check = |what: &str, ok: bool| {
        line(format_args!("foreign_fs {what} {}", if ok { "pass" } else { "fail" }));
        pass &= ok;
    };
    check("list", run("list").0 == Some(0));
    // (partition, file system): the GPT disk has all four, the MBR disk a primary FAT16 at
    // LBA 63 and two logical partitions.
    let parts: &[(u32, &str)] = if mbr {
        &[(1, "fat16"), (5, "ext2"), (6, "exfat")]
    } else {
        &[(1, "fat32"), (2, "ext4"), (3, "ntfs"), (4, "exfat")]
    };
    for &(part, fs) in parts {
        let (code, out) = run(&alloc::format!("cat {part} /hello.txt"));
        check(&alloc::format!("cat {fs}"), code == Some(0) && out.contains(HELLO));
        let ls = run(&alloc::format!("ls {part} /Docs"));
        check(&alloc::format!("ls {fs}"), ls.0 == Some(0) && ls.1.contains("sub/"));
        let copied = run(&alloc::format!("copy {part} /Docs/sub/deep/pattern.bin /{fs}.bin"));
        check(&alloc::format!("copy {fs}"), copied.0 == Some(0));
    }
    // A large, fragmented file (FAT32 on the GPT disk, exFAT on the MBR one).
    let big = if mbr { 6 } else { 1 };
    check("copy big", run(&alloc::format!("copy {big} /big.bin /big.bin")).0 == Some(0));
    let (code, listing) = {
        let mut result = None;
        let out = crate::syscall::capture_debug_write(|| result = Some(crate::fs::run("ls --json /")));
        (result, alloc::string::String::from_utf8_lossy(&out).into_owned())
    };
    check(
        "tfs has big",
        matches!(code, Some(Ok(crate::process::ExitStatus::Exited(0))))
            && listing.contains("\"name\":\"big.bin\",\"kind\":\"file\",\"size\":307200"),
    );
    // The driver's own checks on the read-only endpoint (ranges, window, every write).
    for &(part, fs) in parts {
        check(&alloc::format!("limits {fs}"), run(&alloc::format!("limits {part}")).0 == Some(0));
    }
    // The FAT/exFAT write endpoint (`block-fat`): it writes, reads back and restores one
    // sector of each FAT and exFAT partition (tests/run.sh then checks that the image is
    // unchanged), and refuses ext, NTFS and Toren's partition. On a read-only disk (NVMe for
    // now) it refuses everything; tests/run.sh checks which of the two happened.
    let (writable, denied): (&[u32], &[u32]) =
        if mbr { (&[1, 6], &[5]) } else { (&[1, 4], &[2, 3, 5]) };
    for &part in writable {
        let (code, out) = run(&alloc::format!("fatcheck {part}"));
        check(&alloc::format!("fatcheck {part}"), code == Some(0) || out.contains("the disk is read-only"));
    }
    for &part in denied {
        check(&alloc::format!("fatdeny {part}"), run(&alloc::format!("fatdeny {part}")).0 == Some(0));
    }
    // FAT and exFAT writing (`put`, `mkdir`, `rm`) on the GPT disk's FAT32 (1) and exFAT (4)
    // partitions: tests/run.sh then checks them with `fsck.fat` (and mtools) and `fsck.exfat`.
    if !mbr {
        // (command, exit code, text the output must hold), in order. A table, not a check per
        // line: these cases are in the release kernel.
        const FAT: [(&str, u32, &str); 14] = [
            ("mkdir 1 /Toren", 0, "created /Toren"),
            ("put 1 /big.bin /Toren/big.bin", 0, "CRC-32 91f8b90d, read back"),
            ("put 1 /big.bin /toren/BIG.BIN", 1, "already exists"),
            ("put 1 /fat32.bin /Toren/gone.bin", 0, "read back"),
            ("rm 1 /Toren/gone.bin", 0, "removed"),
            ("rm 1 /Toren", 1, "not empty"),
            ("mkdir 1 /CON", 1, "does not allow"),
            ("mkdir 2 /x", 1, "only FAT and exFAT"),
            ("mkdir 4 /Toren", 0, "created /Toren"),
            ("put 4 /big.bin /Toren/big.bin", 0, "CRC-32 91f8b90d, read back"),
            ("put 4 /big.bin /TOREN/Big.bin", 1, "already exists"),
            ("put 4 /fat32.bin /Toren/gone.bin", 0, "read back"),
            ("rm 4 /Toren/gone.bin", 0, "removed"),
            ("ls 1 /Toren", 0, "big.bin"),
        ];
        for (cmd, want, text) in FAT {
            let (code, out) = run(cmd);
            check(cmd, code == Some(want) && out.contains(text));
        }
    }
    // Refused: Toren's own partition (GPT) or the extended container (MBR), a missing
    // partition, a missing file.
    let (code, out) = run(if mbr { "ls 2 /" } else { "ls 5 /" });
    let why = if mbr { "no such partition" } else { "Toren's own partition" };
    check("refused", code == Some(1) && out.contains(why));
    check("missing partition", run("ls 40 /").0 == Some(1));
    check("missing file", run(&alloc::format!("cat {} /nope.txt", parts[0].0)).0 == Some(1));
    // The same through the user shell's `foreign` (it starts `fsread` with its own copy of
    // `block-ro`); tests/run.sh checks the listing it prints.
    #[cfg(target_arch = "x86_64")]
    crate::user_shell::run_lines(&[&alloc::format!("foreign ls {} /Docs/sub", parts[0].0)]);
    // A write through the shell: it passes `block-fat` to `fsread` for `mkdir`.
    #[cfg(target_arch = "x86_64")]
    if !mbr {
        crate::user_shell::run_lines(&["foreign mkdir 1 /FromShell"]);
    }
    line(format_args!("result {}", if pass { "pass" } else { "fail" }));
    pass
}

/// As an ordinary boot, with a USB adapter that Linux brings online. Each Enter kills `vm-host`, as a crash would end
/// it. The script reads what the programs say about it, and ends QEMU.
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
fn driver_vm_restart_case() -> ! {
    use crate::arch::Key;
    arch::pci::start_usb_input();
    crate::net::start();
    crate::virtual_guest::host::start_at_boot();
    line(format_args!("driver_vm_restart ready"));
    loop {
        match crate::input::poll_console() {
            Some(Key::Enter) => {
                let killed = crate::virtual_guest::host::kill();
                // Not `line`, which writes past the console's lock: another processor says at the same moment that
                // `vm-host` has ended, and the two lines would mix (DOS-291).
                crate::println!("TEST: driver_vm_restart killed={killed}");
            }
            Some(_) => {}
            None => crate::sched::sleep_ms(1),
        }
    }
}

/// `test=poweroff`: boot twice on the same disk image (tests/run.sh). The
/// first boot writes `/s.txt` and runs `shutdown`, which must end QEMU
/// through ACPI S5 (the script checks QEMU's shutdown reason); the second
/// must read the file back from a pool the first left committed.
fn poweroff_case() -> bool {
    const TEXT: &str = "saved before power-off";
    let run = |cmd: &str| {
        let mut result = None;
        let output = crate::syscall::capture_debug_write(|| result = Some(crate::fs::run(cmd)));
        let code = match result {
            Some(Ok(crate::process::ExitStatus::Exited(c))) => Some(c),
            _ => None,
        };
        (code, alloc::string::String::from_utf8_lossy(&output).into_owned())
    };
    if let Err(e) = crate::fs::start() {
        line(format_args!("poweroff fail start {:?}", e));
        return false;
    }
    let (code, output) = run("cat /s.txt");
    match code {
        Some(0) if output.contains(TEXT) => {
            line(format_args!("poweroff phase=read pass"));
            line(format_args!("result pass"));
            true
        }
        Some(1) if output.contains("no such file") => {
            if run("write /s.txt saved before power-off").0 != Some(0) {
                line(format_args!("poweroff phase=write fail"));
                return false;
            }
            line(format_args!("poweroff phase=write pass"));
            crate::user_shell::run_lines(&["shutdown"]);
            line(format_args!("result fail reason=still_running"));
            false
        }
        _ => {
            line(format_args!("poweroff fail cat {code:?} {output:?}"));
            false
        }
    }
}

/// `test=install_*` (tests/run.sh): `install` lists the disk, then
/// `install <text>` must give the expected exit code. `install_refused` runs
/// in a normal boot, where the installer has no disk access at all.
/// `test=update*` is the same in the "Update Toren OS" boot; `update_refused`
/// has a disk that must not be updated.
fn install_case() -> bool {
    let (typing, want) = *INSTALL_CASE.lock();
    // The installed disk's `toren/boot.conf` gets the current language and
    // layout (ADR-0028): tests/run.sh checks them on the ESP and at its boot.
    // An update keeps the disk's own, so there this boot has others.
    if !crate::fs::update_boot() {
        crate::user_shell::set_lang("sv");
        crate::arch::set_keymap(crate::arch::Keymap::Se);
    }
    let code = crate::fs::install_code();
    let mut typed = alloc::string::String::new();
    for (i, &c) in code.iter().enumerate() {
        match typing {
            InstallTyping::Code | InstallTyping::Plain | InstallTyping::Update => typed.push(char::from(c)),
            InstallTyping::CodeLoose => {
                typed.push(' ');
                typed.push(char::from(c.to_ascii_lowercase()));
            }
            // Another character of the alphabet in the first place.
            InstallTyping::WrongCode => {
                let wrong = if c == b'A' { b'B' } else { b'A' };
                typed.push(char::from(if i == 0 { wrong } else { c }));
            }
        }
    }
    let typed = typed.as_str();
    let list_want = match (crate::fs::install_boot(), typing) {
        (false, _) => 2,
        (true, InstallTyping::Update) => want,
        (true, _) => 0,
    };
    let code = |r: Result<crate::process::ExitStatus, crate::fs::Error>| match r {
        Ok(crate::process::ExitStatus::Exited(c)) => Some(c),
        _ => None,
    };
    let listed = code(crate::fs::install("", None));
    line(format_args!("install list -> {listed:?}"));
    let Some(t) = crate::terminal::Terminal::create() else {
        line(format_args!("install fail no terminal"));
        return false;
    };
    // `install-ahci` also types a wrong word and two different passwords
    // first, so both are asked again.
    let mut answers = InstallAnswers::new(t.clone(), typing == InstallTyping::CodeLoose, typing == InstallTyping::Plain);
    let mut result = None;
    let rest = crate::syscall::capture_debug_write(|| {
        result = Some(crate::fs::install_driven(typed, Some(t.clone()), Some(&mut || answers.step())));
    });
    crate::print!("{}", alloc::string::String::from_utf8_lossy(&rest));
    t.unbind();
    let done = result.and_then(code);
    line(format_args!("install confirm -> {done:?}"));
    let asked = want != 0 || typing == InstallTyping::Update || answers.done();
    line(format_args!("install questions {}", if asked { "pass" } else { "fail" }));
    let pass = listed == Some(list_want) && done == Some(want) && asked;
    line(format_args!("result {}", if pass { "pass" } else { "fail" }));
    pass
}

/// The password the install cases choose (short: it needs `weak`); the
/// installed disk's boots (`tfs_disk`) unlock with it.
const INSTALL_TEST_PASSWORD: &str = "test";

/// Answers the installer's questions as a person would, from its output
/// (`crate::syscall::capture_drain`), which is passed on to the console for
/// tests/run.sh: the recovery words are read off the screen and typed back.
struct InstallAnswers {
    t: crate::mm::tryarc::TryArc<crate::terminal::Terminal>,
    seen: alloc::string::String,
    at: usize,
    words: alloc::vec::Vec<(usize, alloc::string::String)>,
    /// Type a wrong word, differing passwords and an unknown choice once each first.
    mistakes: bool,
    /// Choose a disk that is not encrypted (no further questions).
    plain: bool,
    /// The encrypted-or-not question was answered (after an unknown answer, if `mistakes`).
    chose: bool,
    wrong_choice: bool,
    wrong_word: bool,
    mismatch: bool,
    weak: bool,
    confirmed: usize,
}

impl InstallAnswers {
    fn new(t: crate::mm::tryarc::TryArc<crate::terminal::Terminal>, mistakes: bool, plain: bool) -> Self {
        Self { t, seen: alloc::string::String::new(), at: 0, words: alloc::vec::Vec::new(), mistakes, plain, chose: false, wrong_choice: false, wrong_word: false, mismatch: false, weak: false, confirmed: 0 }
    }

    /// Every question was asked and answered (and the mistakes noticed).
    fn done(&self) -> bool {
        if self.plain {
            return self.chose && self.words.is_empty() && self.confirmed == 0;
        }
        self.chose && (!self.mistakes || self.wrong_choice) && self.words.len() == 24 && self.confirmed >= 4 && self.weak && (!self.mistakes || (self.wrong_word && self.mismatch))
    }

    fn step(&mut self) {
        let new = crate::syscall::capture_drain();
        if !new.is_empty() {
            let text = alloc::string::String::from_utf8_lossy(&new);
            crate::print!("{text}");
            self.seen.push_str(&text);
        }
        const MARKERS: [&str; 7] = ["(Enter: 1): ", "written them down", "Word ", "Press Enter.\n", "New password: ", "Again: ", "Type weak"];
        loop {
            let rest = &self.seen[self.at..];
            let Some((pos, marker)) = MARKERS.iter().filter_map(|m| rest.find(m).map(|p| (p, *m))).min_by_key(|(p, _)| *p) else { return };
            let after = self.at + pos + marker.len();
            match marker {
                "(Enter: 1): " => {
                    self.at = after;
                    if self.mistakes && !self.wrong_choice {
                        self.wrong_choice = true;
                        self.type_line("3");
                    } else {
                        self.chose = true;
                        self.type_line(if self.plain { "2" } else { "" });
                    }
                }
                "written them down" => {
                    let upto = alloc::string::String::from(&self.seen[..self.at + pos]);
                    self.read_words(&upto);
                    self.at = after;
                    self.type_line("");
                }
                "Word " => {
                    let Some(colon) = self.seen[after..].find(": ") else { return };
                    let n = self.seen[after..after + colon].parse::<usize>().unwrap_or(0);
                    self.at = after + colon + 2;
                    let word = self.words.iter().find(|(i, _)| *i == n).map(|(_, w)| w.clone()).unwrap_or_default();
                    if self.mistakes && !self.wrong_word {
                        self.wrong_word = true;
                        // A real word, but not this one.
                        self.type_line(if word == "zoo" { "abandon" } else { "zoo" });
                    } else {
                        self.confirmed += 1;
                        self.type_line(&word);
                    }
                }
                "Press Enter.\n" => {
                    self.at = after;
                    self.type_line("");
                }
                "New password: " => {
                    self.at = after;
                    self.type_line(INSTALL_TEST_PASSWORD);
                }
                "Again: " => {
                    self.at = after;
                    if self.mistakes && !self.mismatch {
                        self.mismatch = true;
                        self.type_line("tset");
                    } else {
                        self.type_line(INSTALL_TEST_PASSWORD);
                    }
                }
                _ => {
                    self.at = after;
                    self.weak = true;
                    self.type_line("weak");
                }
            }
        }
    }

    /// The numbered words after the last "Your recovery key" before `upto`.
    fn read_words(&mut self, upto: &str) {
        let Some(start) = upto.rfind("Your recovery key") else { return };
        // The grid ends where the explanation starts ("Write these 24 words").
        let grid = &upto[start..];
        let grid = &grid[..grid.find("Write").unwrap_or(grid.len())];
        let tokens: alloc::vec::Vec<&str> = grid.split_whitespace().collect();
        let mut words = alloc::vec::Vec::new();
        let mut i = 0;
        while i + 1 < tokens.len() {
            match tokens[i].parse::<usize>() {
                Ok(n @ 1..=24) => {
                    words.push((n, alloc::string::String::from(tokens[i + 1])));
                    i += 2;
                }
                _ => i += 1,
            }
        }
        self.words = words;
    }

    fn type_line(&self, text: &str) {
        crate::user_shell::type_into(&self.t, text);
    }
}
