// SPDX-License-Identifier: MIT OR Apache-2.0
//! `shell`: the command shell in user mode (`shell=user` on the boot line).
//!
//! The kernel starts it with these capabilities (kernel/src/user_shell.rs):
//! `console` (keys and output, ABI 0.27), `spawner` (start programs,
//! ADR-0030), `tfs` (the file service, transferable), `power` (power off and
//! restart), `system-info` (read-only system information, ABI 0.28),
//! `launcher` (boot program images and the starts that stay in the kernel,
//! ABI 0.29) and `image-tfs-client` (the file client's ELF); with a served
//! disk also `block-ro` (its other partitions, read-only, transferable) and
//! `image-fsread` (the foreign file system reader for `foreign`); with a file
//! service also `image-rhai` (the script runner for `rhai`, ADR-0040). Its
//! arguments: `lang=<code> tfs-client=<bytes> fsread=<bytes> rhai=<bytes> version=<v>
//! commit=<c> arch=<a> cpu=<model>`,
//! and `install` or `update` on an installer boot (the greeting then names that
//! command).
//!
//! File commands start `tfs-client` from that image with the command line as
//! its arguments and a copy of `tfs`, exactly as the kernel shell does; the
//! client prints its own output. Ctrl+C ends a running client. `ps`, `mem`,
//! `cpu`, `irq`, `cap list`, `log`, `security`, `acpi`, `pools` and `hwinfo`
//! read binary records from `sys_info` and make the text and `--json` here
//! (`info.rs`). `run` and `pair` start boot programs with `process_spawn`;
//! `driver`, `display`, `session`, `keymap`, `install` and `update` ask the kernel
//! through `launcher` (`launch.rs`). `selftest`, `stress` and `crash` are
//! tests of the kernel itself: they run only as boot-line test cases
//! (`test=selftest`, `test=stress`, `test=crash:<type>`).
//!
//! Script mode (`script=json` in the arguments, `test=json`): no prompt
//! and no echo; each line typed is run with `--json` between the marker
//! lines `TEST: json-begin <line>` and `TEST: json-end <line>` that
//! tests/check_json.py reads, until the line `exit`.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

// On the host only the tests use them.
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod cwd;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
#[path = "../../pci-names.rs"]
mod devices;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))] // host: only the unit tests use it
mod downloads;
#[cfg(target_os = "none")]
#[path = "../../graphics-protocol.rs"]
#[allow(dead_code)] // the service's side
mod graphics_protocol;
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod json;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod line;
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod text;
#[cfg(target_os = "none")]
#[path = "../../update-exit.rs"]
mod update_exit;
#[cfg(any(test, target_os = "none"))]
#[cfg(target_os = "none")]
#[path = "../../wifi-protocol.rs"]
#[allow(dead_code)] // the service's side
mod wifi_protocol;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod windows_file;
#[cfg(any(test, target_os = "none"))]
mod windows_graphics;
#[cfg(any(test, target_os = "none"))]
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
mod windows_icon;

#[cfg(target_os = "none")]
mod target {
    use crate::cwd::{self, Path, Unfit};
    use crate::line::{self, Completion, Edit, Editor, History, keys};
    use crate::text::{Lang, Msg, t};
    use core::fmt::Write;
    use libtoren::{
        Deadline, ExitStatus, Handle, KILL_ON_CLOSE, Notification, OwnedHandle, PowerAction,
        SpawnGrant, clock_get, console_bind, console_read, console_write, process_bind,
        process_kill, process_label, process_spawn, process_status, rights, startup::Startup,
    };

    mod app_rights;
    mod apps;
    mod clock;
    mod dock_pins;
    mod fetch;
    mod graphics;
    mod info;
    mod installed;
    mod launch;
    mod linux;
    mod logs;
    mod menu_groups;
    mod net;
    #[cfg(feature = "test-theme-reader")]
    mod reader_test;
    mod settings;
    mod sound;
    mod udp;
    mod wifi;
    mod wine;

    /// The first stack has 16 KiB, and the start of an app took all but some bytes of it. The page below is not mapped.
    const STACK_AT: u64 = 0x16_0000_0000;
    const STACK_BYTES: u64 = 64 * 1024;

    libtoren::entry_on_stack!(map_stack, enter);

    extern "C" fn map_stack() -> u64 {
        let stack = libtoren::window(STACK_AT);
        // SAFETY: nothing else in this program uses this place in the window.
        if unsafe { libtoren::mem_map(stack, STACK_BYTES, 1) }.is_err() {
            let _ = libtoren::debug_write("shell: FAIL no memory for the stack\n");
            libtoren::exit(1);
        }
        stack + STACK_BYTES
    }

    extern "C" fn enter(block: *const u8) -> ! {
        // SAFETY: the entry kept the kernel's pointer to the startup block.
        unsafe { libtoren::enter(block, run) }
    }

    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
        libtoren::panic_exit(info)
    }

    /// The user's home folder (ADR-0038: one until there are accounts), for `cd` alone.
    const HOME: &str = "/user";
    /// Notification bits: console keys, child ended.
    const KEYS: u64 = 1;
    const CHILD: u64 = 2;
    const NET: u64 = 4;
    /// Keys read but not used yet (typed while a command ran).
    const PENDING: usize = 64;

    const NORMAL: &str = "\x1b[0m";
    const BRIGHT: &str = "\x1b[1;97m";
    const DIM: &str = "\x1b[90m";
    const GREEN: &str = "\x1b[92m";
    const CYAN: &str = "\x1b[96m";
    const YELLOW: &str = "\x1b[93m";
    const RED: &str = "\x1b[91m";

    macro_rules! out {
        ($s:expr, $($arg:tt)*) => {{ let _ = write!($s.out, $($arg)*); }};
    }

    enum Usage {
        None,
        Lit(&'static str),
        Arg(Msg),
    }

    struct Command {
        names: &'static [&'static str],
        usage: Usage,
        help: Msg,
        run: fn(&mut Shell, &str),
    }

    static COMMANDS: &[Command] = &[
        Command {
            names: &["help", "?", "man"],
            usage: Usage::None,
            help: Msg::HelpHelp,
            run: Shell::help,
        },
        Command {
            names: &["clear", "cls"],
            usage: Usage::None,
            help: Msg::HelpClear,
            run: Shell::clear,
        },
        Command {
            names: &["echo"],
            usage: Usage::Arg(Msg::ArgText),
            help: Msg::HelpEcho,
            run: Shell::echo,
        },
        Command {
            names: &["ls", "dir"],
            usage: Usage::Lit("[path]"),
            help: Msg::HelpLs,
            run: Shell::ls,
        },
        Command {
            names: &["cd", "chdir"],
            usage: Usage::Lit("[path]"),
            help: Msg::HelpCd,
            run: Shell::cd,
        },
        Command {
            names: &["pwd"],
            usage: Usage::None,
            help: Msg::HelpPwd,
            run: |s, _| out!(s, "{}\n", s.folder.as_str()),
        },
        Command {
            names: &["cat", "type"],
            usage: Usage::Arg(Msg::ArgPath),
            help: Msg::HelpCat,
            run: |s, a| s.file("cat", a),
        },
        Command {
            names: &["write"],
            usage: Usage::Arg(Msg::ArgPathText),
            help: Msg::HelpWrite,
            run: |s, a| s.write_file(a),
        },
        Command {
            names: &["mkdir", "md"],
            usage: Usage::Arg(Msg::ArgPath),
            help: Msg::HelpMkdir,
            run: |s, a| s.file("mkdir", a),
        },
        Command {
            names: &["rm", "del", "rmdir"],
            usage: Usage::Arg(Msg::ArgPath),
            help: Msg::HelpRm,
            run: |s, a| s.file("rm", a),
        },
        Command {
            names: &["lsblk", "disks"],
            usage: Usage::None,
            help: Msg::HelpLsblk,
            run: |s, _| s.file_command("lsblk"),
        },
        Command {
            names: &["foreign"],
            usage: Usage::Lit(
                "[list] | ls <n> [path] | cat <n> <path> | copy <n> <path> <tfs path> | FAT: put <n> <tfs path> <path> | mkdir <n> <path> | rm <n> <path>",
            ),
            help: Msg::HelpForeign,
            run: Shell::foreign,
        },
        Command {
            names: &["rhai"],
            usage: Usage::Arg(Msg::ArgScript),
            help: Msg::HelpRhai,
            run: Shell::rhai,
        },
        Command {
            names: &["install"],
            usage: Usage::Arg(Msg::ArgCode),
            help: Msg::HelpInstall,
            run: Shell::install,
        },
        Command {
            names: &["update"],
            usage: Usage::Arg(Msg::ArgUpdate),
            help: Msg::HelpUpdate,
            run: Shell::update,
        },
        Command {
            names: &["ver", "uname"],
            usage: Usage::Lit("[-a] [--json]"),
            help: Msg::HelpVer,
            run: Shell::ver,
        },
        Command {
            names: &["time", "date"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpTime,
            run: Shell::time,
        },
        Command {
            names: &["uptime"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpUptime,
            run: Shell::uptime,
        },
        Command {
            names: &["sleep"],
            usage: Usage::Arg(Msg::ArgSeconds),
            help: Msg::HelpSleep,
            run: Shell::sleep,
        },
        Command {
            names: &["whoami"],
            usage: Usage::None,
            help: Msg::HelpWhoami,
            run: Shell::whoami,
        },
        Command {
            names: &["history"],
            usage: Usage::None,
            help: Msg::HelpHistory,
            run: Shell::history,
        },
        Command {
            names: &["lang"],
            usage: Usage::Lit("[en|sv]"),
            help: Msg::HelpLang,
            run: Shell::lang,
        },
        Command {
            names: &["ps", "tasklist"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpPs,
            run: Shell::ps,
        },
        Command {
            names: &["mem", "free"],
            usage: Usage::Lit("[-v] [--json]"),
            help: Msg::HelpMem,
            run: Shell::mem,
        },
        Command {
            names: &["cpu", "lscpu"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpCpu,
            run: Shell::cpu,
        },
        Command {
            names: &["irq", "interrupts"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpIrq,
            run: Shell::irq,
        },
        Command {
            names: &["pools"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpPools,
            run: Shell::pools,
        },
        Command {
            names: &["cap"],
            usage: Usage::Lit("list [pid] [--json]"),
            help: Msg::HelpCap,
            run: Shell::cap,
        },
        Command {
            names: &["log", "dmesg"],
            usage: Usage::Lit("[system|hw [N|all]] [--json], log hw on|off, log save"),
            help: Msg::HelpLog,
            run: Shell::log,
        },
        Command {
            names: &["security", "sec"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpSecurity,
            run: Shell::security,
        },
        Command {
            names: &["acpi"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpAcpi,
            run: Shell::acpi,
        },
        Command {
            names: &["hwinfo"],
            usage: Usage::None,
            help: Msg::HelpHwinfo,
            run: Shell::hwinfo,
        },
        Command {
            names: &["net"],
            usage: Usage::None,
            help: Msg::HelpNet,
            run: Shell::net,
        },
        Command {
            names: &["ping"],
            usage: Usage::Arg(Msg::ArgHost),
            help: Msg::HelpPing,
            run: Shell::ping,
        },
        Command {
            names: &["fetch"],
            usage: Usage::Arg(Msg::ArgPage),
            help: Msg::HelpFetch,
            run: Shell::fetch,
        },
        Command {
            names: &["apps"],
            usage: Usage::Arg(Msg::ArgApps),
            help: Msg::HelpApps,
            run: Shell::apps,
        },
        Command {
            names: &["udp"],
            usage: Usage::Arg(Msg::ArgUdp),
            help: Msg::HelpUdp,
            run: Shell::udp,
        },
        Command {
            names: &["wifi"],
            usage: Usage::Arg(Msg::ArgWifi),
            help: Msg::HelpWifi,
            run: Shell::wifi,
        },
        Command {
            names: &["sound", "volume"],
            usage: Usage::Arg(Msg::ArgSound),
            help: Msg::HelpSound,
            run: Shell::sound,
        },
        Command {
            names: &["graphics"],
            usage: Usage::None,
            help: Msg::HelpGraphics,
            run: Shell::graphics,
        },
        Command {
            names: &["run", "start"],
            usage: Usage::Arg(Msg::ArgProgram),
            help: Msg::HelpRun,
            run: Shell::run_program,
        },
        Command {
            names: &["linux"],
            usage: Usage::Arg(Msg::ArgLinux),
            help: Msg::HelpLinux,
            run: Shell::linux,
        },
        Command {
            names: &["pair"],
            usage: Usage::Arg(Msg::ArgPair),
            help: Msg::HelpPair,
            run: Shell::pair,
        },
        Command {
            names: &["driver"],
            usage: Usage::Lit("<seg:bus:dev.fn> <module> | revoke <seg:bus:dev.fn>"),
            help: Msg::HelpDriver,
            run: Shell::driver,
        },
        Command {
            names: &["display"],
            usage: Usage::Arg(Msg::ArgProgram),
            help: Msg::HelpDisplay,
            run: Shell::display,
        },
        Command {
            names: &["session"],
            usage: Usage::Arg(Msg::ArgSession),
            help: Msg::HelpSession,
            run: Shell::session,
        },
        Command {
            names: &["keymap", "loadkeys", "keyb"],
            usage: Usage::Lit("[se|us]"),
            help: Msg::HelpKeymap,
            run: Shell::keymap,
        },
        Command {
            names: &["keytest"],
            usage: Usage::None,
            help: Msg::HelpKeytest,
            run: Shell::keytest,
        },
        Command {
            names: &["locale"],
            usage: Usage::Lit("[--json]"),
            help: Msg::HelpLocale,
            run: Shell::locale,
        },
        Command {
            names: &["theme"],
            usage: Usage::Lit(
                "[list | set <name> | reset | export [base] <id> | check <id> | replace <id> | delete <id>]",
            ),
            help: Msg::HelpTheme,
            run: Shell::theme,
        },
        Command {
            names: &["settings"],
            usage: Usage::Lit("[list] | get <key> | set <key> <value> | reset <key>"),
            help: Msg::HelpSettings,
            run: Shell::settings_cmd,
        },
        Command {
            names: &["reboot"],
            usage: Usage::None,
            help: Msg::HelpReboot,
            run: |s, _| s.power(PowerAction::Restart),
        },
        Command {
            names: &["shutdown", "poweroff", "halt"],
            usage: Usage::None,
            help: Msg::HelpShutdown,
            run: |s, _| s.power(PowerAction::PowerOff),
        },
        Command {
            names: &["exit"],
            usage: Usage::None,
            help: Msg::HelpExit,
            run: Shell::exit,
        },
    ];

    /// Tests of the kernel itself: boot-line test cases only (the boot
    /// line's `test=` value for each), named so they are not "unknown".
    static BOOT_TESTS: &[(&str, &str)] = &[
        ("selftest", "test=selftest"),
        ("stress", "test=stress"),
        ("crash", "test=crash:<ud|wx|hhdm|relro|nx|null|stack>"),
    ];

    /// Console output, buffered; `console_write` takes 4096 bytes at most.
    struct Out {
        /// `None` for the log worker: what does not go to `file` is not shown.
        console: Option<Handle>,
        buf: [u8; 1024],
        len: usize,
        /// `log save`: the text goes here instead.
        file: Option<crate::text::Plain<'static>>,
    }

    impl Out {
        fn flush(&mut self) {
            if self.len > 0 {
                if let Some(file) = &mut self.file {
                    file.add(&self.buf[..self.len]);
                } else if let Some(console) = self.console
                    && let Ok(s) = core::str::from_utf8(&self.buf[..self.len])
                {
                    let _ = console_write(console, s);
                }
                self.len = 0;
            }
        }
    }

    impl Write for Out {
        fn write_str(&mut self, mut s: &str) -> core::fmt::Result {
            // A piece that fits in an empty buffer is never split: the console reads each
            // write on its own, so a colour code cut in two showed its last letter
            // ("Basic: no IOMMUm", DOS-208).
            if s.len() > self.buf.len() - self.len && s.len() <= self.buf.len() {
                self.flush();
            }
            while !s.is_empty() {
                if self.len == self.buf.len() {
                    self.flush();
                }
                let room = self.buf.len() - self.len;
                let mut n = s.len().min(room);
                while !s.is_char_boundary(n) {
                    n -= 1;
                }
                if n == 0 {
                    self.flush();
                    continue;
                }
                self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
                self.len += n;
                s = &s[n..];
            }
            Ok(())
        }
    }

    /// A short argument kept by value (the startup block's text would tie
    /// the shell to its lifetime).
    #[derive(Clone, Copy)]
    struct Text {
        buf: [u8; 64],
        len: usize,
    }

    impl Text {
        fn new(s: &str) -> Self {
            let mut t = Text {
                buf: [0; 64],
                len: 0,
            };
            let mut n = s.len().min(t.buf.len());
            while !s.is_char_boundary(n) {
                n -= 1;
            }
            t.buf[..n].copy_from_slice(&s.as_bytes()[..n]);
            t.len = n;
            t
        }

        fn as_str(&self) -> &str {
            core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
        }
    }

    impl core::fmt::Display for Text {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str(core::str::from_utf8(&self.buf[..self.len]).unwrap_or(""))
        }
    }

    struct Shell {
        out: Out,
        /// Where `cd` went.
        folder: Path,
        lang: Lang,
        history: &'static mut History,
        /// Keys read ahead (a ring).
        pending: [u32; PENDING],
        head: usize,
        count: usize,
        wake: Notification,
        spawner: Option<Handle>,
        /// For the runtime of a Linux program, which may make code (`linux`, ADR-0047).
        new_code: Option<Handle>,
        /// Only for `linux`, to pass on (ADR-0050).
        copier: Option<Handle>,
        /// To ask the desktop for windows of Linux programs, in a terminal window (ADR-0055).
        windows: Option<Handle>,
        /// When the Enter that ended the command's line was read.
        entered: u64,
        tfs: Option<Handle>,
        power: Option<Handle>,
        system_info: Option<Handle>,
        launcher: Option<Handle>,
        settings: Option<Handle>,
        /// The system's font, which only the worker for installed apps has.
        font: Option<Handle>,
        /// The saved language and keyboard layout that this shell last followed.
        followed: (toren_settings::Language, toren_settings::Keymap),
        /// The network capability (`net`, `ping`).
        net: Option<Handle>,
        /// Names the Wi-Fi network to the driver VM, if there is one.
        wifi: Option<Handle>,
        /// Plays, and sets the volume, if there is a sound controller.
        sound: Option<Handle>,
        /// The way to a graphics card, if there is a guest for one.
        graphics: Option<Handle>,
        info_buf: Option<info::Buffer>,
        tfs_client: Option<(Handle, u64)>,
        /// The disk's read-only endpoint and the `fsread` image (`foreign`).
        foreign: Option<Handle>,
        /// The FAT/exFAT write endpoint: passed to `fsread` only for `foreign put/mkdir/rm`.
        foreign_write: Option<Handle>,
        fsread: Option<(Handle, u64)>,
        /// The script runner's image (`rhai`, ADR-0040).
        rhai: Option<(Handle, u64)>,
        version: Text,
        commit: Text,
        arch: Text,
        cpu: Text,
        exit: bool,
        /// Script mode (`script=json`, module comment).
        script: bool,
        boot: Boot,
        /// Writes the logs to the USB stick by itself: the boot entry "Log issues".
        logs_start: bool,
    }

    /// `first` and `second` as one text in `buf`.
    fn join<'a>(buf: &'a mut [u8], first: &str, second: &str) -> Option<&'a str> {
        let dst = buf.get_mut(..first.len().checked_add(second.len())?)?;
        let (a, b) = dst.split_at_mut(first.len());
        a.copy_from_slice(first.as_bytes());
        b.copy_from_slice(second.as_bytes());
        core::str::from_utf8(dst).ok()
    }

    fn arg<'a>(args: &'a str, key: &str) -> Option<&'a str> {
        args.split_whitespace()
            .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
    }

    /// The typed lines (3 KiB), in the program's data instead of on its
    /// stack. Handed out once.
    fn history() -> Option<&'static mut History> {
        static TAKEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
        static mut HISTORY: History = History::new();
        if TAKEN.swap(true, core::sync::atomic::Ordering::AcqRel) {
            return None;
        }
        // SAFETY: `TAKEN` lets this run once, so this is the only reference
        // to `HISTORY` there ever is.
        unsafe { (&raw mut HISTORY).as_mut() }
    }

    /// Which boot entry this is (the kernel's `install` or `update` argument).
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Boot {
        Normal,
        Install,
        Update,
    }

    impl Boot {
        fn from_args(args: &str) -> Self {
            let has = |word| args.split_whitespace().any(|a| a == word);
            if has("update") {
                Boot::Update
            } else if has("install") {
                Boot::Install
            } else {
                Boot::Normal
            }
        }
    }

    fn run(startup: Startup<'_>) -> u32 {
        #[cfg(feature = "test-theme-reader")]
        reader_test::run(&startup);
        if let Some(logs) = startup.capability("logs") {
            return logs::run(&startup, logs);
        }
        if let Some(requests) = startup.capability("installed-apps") {
            return installed::run(&startup, requests);
        }
        let Some(console) = startup.capability("console") else {
            let _ = libtoren::debug_write("shell: FAIL no console capability\n");
            return 1;
        };
        let Ok(wake) = Notification::create() else {
            return 1;
        };
        let notify = Notification(wake.handle());
        if console_bind(console, Some((notify, KEYS))).is_err() {
            return 1;
        }
        let args = startup.args();
        let Some(mut shell) = Shell::new(&startup, Some(console), notify) else {
            return 1;
        };
        shell.apply_saved_log_choice(args);
        shell.follow_settings();
        // The greeting under the kernel's boot banner, in the user's language.
        if !shell.script {
            let (motd, help) = (shell.t(Msg::Motd), shell.t(Msg::TypeHelp));
            out!(shell, "{YELLOW}{motd}{NORMAL}\n{help}\n\n");
            let hint = match shell.boot {
                Boot::Normal => None,
                Boot::Install => Some(Msg::InstallBoot),
                Boot::Update => Some(Msg::UpdateBoot),
            };
            if let Some(hint) = hint {
                let hint = shell.t(hint);
                out!(shell, "{BRIGHT}{hint}{NORMAL}\n");
            }
        }
        if shell.logs_start {
            shell.log_start();
        }
        while !shell.exit {
            if shell.script {
                let line = shell.script_line();
                shell.script_json(line.as_str().trim());
            } else {
                let line = shell.read_line();
                shell.follow_settings();
                shell.history.add(&line);
                shell.execute(line.as_str());
            }
            shell.out.flush();
        }
        drop(wake);
        0
    }

    impl Shell {
        /// `console`: `None` for the workers (`logs.rs`, `installed.rs`). Once per process: the history and
        /// the answer buffer are handed out only once.
        fn new(
            startup: &Startup<'_>,
            console: Option<Handle>,
            notify: Notification,
        ) -> Option<Self> {
            let history = history()?;
            let args = startup.args();
            let tfs_client = startup.capability("image-tfs-client").zip(
                arg(args, "tfs-client")
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0),
            );
            let fsread = startup.capability("image-fsread").zip(
                arg(args, "fsread")
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0),
            );
            let rhai = startup.capability("image-rhai").zip(
                arg(args, "rhai")
                    .and_then(|n| n.parse().ok())
                    .filter(|&n| n > 0),
            );
            Some(Shell {
                out: Out {
                    console,
                    buf: [0; 1024],
                    len: 0,
                    file: None,
                },
                folder: Path::ROOT,
                lang: arg(args, "lang")
                    .and_then(Lang::from_code)
                    .unwrap_or(Lang::En),
                history,
                pending: [0; PENDING],
                head: 0,
                count: 0,
                wake: notify,
                spawner: startup.capability("spawner"),
                new_code: startup.capability("new-code"),
                copier: startup.capability("copier"),
                windows: startup.capability("windows"),
                entered: 0,
                tfs: startup.capability("tfs"),
                power: startup.capability("power"),
                system_info: startup.capability("system-info"),
                launcher: startup.capability("launcher"),
                settings: startup.capability("settings"),
                font: startup.capability("font-regular"),
                followed: (toren_settings::Language::Auto, toren_settings::Keymap::Auto),
                net: startup.capability("net"),
                wifi: startup.capability("wifi"),
                sound: startup.capability("sound"),
                graphics: startup.capability("graphics"),
                info_buf: info::buffer(),
                tfs_client,
                foreign: startup.capability("block-ro"),
                foreign_write: startup.capability("block-fat"),
                fsread,
                rhai,
                version: Text::new(arg(args, "version").unwrap_or("?")),
                commit: Text::new(arg(args, "commit").unwrap_or("?")),
                arch: Text::new(arg(args, "arch").unwrap_or("?")),
                cpu: Text::new(arg(args, "cpu").unwrap_or("?")),
                exit: false,
                script: arg(args, "script") == Some("json"),
                boot: Boot::from_args(args),
                logs_start: args.split_whitespace().any(|word| word == "log-start"),
            })
        }

        fn t(&self, msg: Msg) -> &'static str {
            t(self.lang, msg)
        }

        fn prompt(&mut self) {
            out!(self, "{GREEN}toren:{}> {NORMAL}", self.folder.as_str());
        }

        /// The next key: one read ahead, else from the console, sleeping
        /// until one comes.
        fn next_key(&mut self) -> u32 {
            loop {
                if self.count > 0 {
                    // It may be part of a password.
                    let k = core::mem::take(&mut self.pending[self.head]);
                    self.head = (self.head + 1) % PENDING;
                    self.count -= 1;
                    return k;
                }
                if self.read_keys() == 0 {
                    self.out.flush();
                    let _ = self.wake.wait(Deadline::Never);
                }
            }
        }

        /// Read waiting console keys into the ring. Ctrl+C is reported
        /// (and not kept) when `take_ctrl_c`. Returns keys read.
        fn read_keys_with(&mut self, take_ctrl_c: bool) -> (usize, bool) {
            let mut keys = [0u32; 32];
            let Some(Ok(n)) = self.out.console.map(|c| console_read(c, &mut keys)) else {
                return (0, false);
            };
            let mut ctrl_c = false;
            for &k in &keys[..n] {
                if take_ctrl_c && k == keys::CTRL_C {
                    ctrl_c = true;
                    continue;
                }
                // Typed far ahead of the shell: the oldest keys win.
                if self.count < PENDING {
                    self.pending[(self.head + self.count) % PENDING] = k;
                    self.count += 1;
                }
            }
            // They may be part of a password.
            keys.fill(0);
            core::hint::black_box(&keys);
            (n, ctrl_c)
        }

        fn read_keys(&mut self) -> usize {
            self.read_keys_with(false).0
        }

        fn read_line(&mut self) -> line::Line {
            self.prompt();
            let mut editor = Editor::new(self.history);
            loop {
                let key = self.next_key();
                match editor.key(key, self.history) {
                    Edit::None => {}
                    Edit::Echo(c) => out!(self, "{c}"),
                    Edit::Erase => out!(self, "\x08"),
                    Edit::Replace(n) => {
                        for _ in 0..n {
                            out!(self, "\x08");
                        }
                        out!(self, "{}", editor.line.as_str());
                    }
                    // The finished line goes to the console before the
                    // command runs: a program it starts writes to the
                    // console itself, and must not land inside the echoed
                    // line (DOS-193).
                    Edit::Done => {
                        self.entered = clock_get().unwrap_or(0);
                        out!(self, "\n");
                        self.out.flush();
                        return editor.line;
                    }
                    Edit::Cancel => {
                        out!(self, "{DIM}^C{NORMAL}\n");
                        self.out.flush();
                        return line::Line::EMPTY;
                    }
                    Edit::Redraw => {
                        out!(self, "\x1b[2J");
                        self.prompt();
                        out!(self, "{}", editor.line.as_str());
                    }
                    Edit::Complete => self.complete(&mut editor),
                }
            }
        }

        /// A line in script mode: typed keys, nothing shown.
        fn script_line(&mut self) -> line::Line {
            let mut editor = Editor::new(self.history);
            loop {
                let key = self.next_key();
                match editor.key(key, self.history) {
                    Edit::Done => return editor.line,
                    Edit::Cancel => return line::Line::EMPTY,
                    _ => {}
                }
            }
        }

        /// Run `cmd --json` between the markers tests/check_json.py reads.
        /// Each marker starts on a line of its own.
        fn script_json(&mut self, cmd: &str) {
            if cmd == "exit" {
                self.exit = true;
                return;
            }
            if cmd.is_empty() {
                return;
            }
            let mut buf = [0u8; line::LINE_MAX + 8];
            let total = cmd.len() + " --json".len();
            let Some(dst) = buf.get_mut(..total) else {
                return;
            };
            dst[..cmd.len()].copy_from_slice(cmd.as_bytes());
            dst[cmd.len()..].copy_from_slice(b" --json");
            let Ok(line) = core::str::from_utf8(dst) else {
                return;
            };
            out!(self, "\nTEST: json-begin {cmd}\n");
            self.execute(line);
            out!(self, "\nTEST: json-end {cmd}\n");
        }

        fn names() -> impl Iterator<Item = &'static str> {
            COMMANDS.iter().flat_map(|c| c.names.iter().copied())
        }

        fn complete(&mut self, editor: &mut Editor) {
            match line::complete(editor.line.as_str(), Self::names()) {
                Completion::None => {}
                Completion::One(rest) => {
                    for c in rest.chars().chain(Some(' ')) {
                        if editor.line.push(c) {
                            out!(self, "{c}");
                        }
                    }
                }
                Completion::Many => {
                    let text = editor.line.as_str();
                    out!(self, "\n");
                    for name in Self::names().filter(|n| n.starts_with(text)) {
                        out!(self, "{name}  ");
                    }
                    out!(self, "\n");
                    self.prompt();
                    out!(self, "{}", editor.line.as_str());
                }
            }
        }

        fn execute(&mut self, input: &str) {
            let mut lower = [0u8; 32];
            let Some((name, args)) = line::split(input, &mut lower) else {
                if !input.trim().is_empty() {
                    self.unknown(input.split_whitespace().next().unwrap_or(""));
                }
                return;
            };
            if let Some(cmd) = COMMANDS.iter().find(|c| c.names.contains(&name)) {
                (cmd.run)(self, args);
            } else if let Some((_, case)) = BOOT_TESTS.iter().find(|(n, _)| *n == name) {
                out!(
                    self,
                    "{YELLOW}{name}{NORMAL} {} {case}\n",
                    self.t(Msg::BootTestOnly)
                );
            } else {
                self.unknown(name);
            }
        }

        fn unknown(&mut self, name: &str) {
            out!(
                self,
                "{RED}{} {name}{NORMAL}  {}\n",
                self.t(Msg::UnknownCommand),
                self.t(Msg::TryHelp)
            );
        }

        fn help(&mut self, _: &str) {
            out!(
                self,
                "{BRIGHT}{}{NORMAL}{DIM}  {}{NORMAL}\n",
                self.t(Msg::HelpTitle),
                self.t(Msg::HelpAliases)
            );
            for cmd in COMMANDS {
                let mut width = 0;
                for (i, name) in cmd.names.iter().enumerate() {
                    if i > 0 {
                        out!(self, "{DIM}/{NORMAL}");
                        width += 1;
                    }
                    out!(self, "{CYAN}{name}{NORMAL}");
                    width += name.chars().count();
                }
                let usage = match cmd.usage {
                    Usage::None => "",
                    Usage::Lit(s) => s,
                    Usage::Arg(m) => self.t(m),
                };
                if !usage.is_empty() {
                    out!(self, " {usage}");
                    width += usage.chars().count() + 1;
                }
                for _ in width..32 {
                    out!(self, " ");
                }
                out!(self, "{}\n", self.t(cmd.help));
            }
            out!(self, "{DIM}{}{NORMAL}\n", self.t(Msg::HelpFooter));
        }

        fn clear(&mut self, _: &str) {
            out!(self, "\x1b[2J");
        }

        fn echo(&mut self, args: &str) {
            out!(self, "{args}\n");
        }

        fn sleep(&mut self, args: &str) {
            let Ok(secs) = args.parse::<u64>() else {
                out!(
                    self,
                    "{} sleep {}\n",
                    self.t(Msg::Usage),
                    self.t(Msg::ArgSeconds)
                );
                return;
            };
            let Some(end) = secs
                .checked_mul(1_000_000_000)
                .and_then(|ns| clock_get().ok()?.checked_add(ns))
            else {
                out!(
                    self,
                    "{} sleep {}\n",
                    self.t(Msg::Usage),
                    self.t(Msg::ArgSeconds)
                );
                return;
            };
            self.out.flush();
            // Ctrl+C ends the wait; other keys wait for the next line.
            while clock_get().is_ok_and(|now| now < end) {
                if let Err(libtoren::Error::TimedOut) = self.wake.wait(Deadline::At(end)) {
                    break;
                }
                if self.read_keys_with(true).1 {
                    out!(self, "{DIM}^C{NORMAL} {}\n", self.t(Msg::Cancelled));
                    return;
                }
            }
        }

        fn whoami(&mut self, _: &str) {
            out!(self, "root\n{DIM}{}{NORMAL}\n", self.t(Msg::WhoamiNote));
        }

        fn history(&mut self, _: &str) {
            for i in self.history.oldest()..self.history.count() {
                if let Some(l) = self.history.get(i) {
                    let _ = writeln!(self.out, "{:>4}  {}", i + 1, l);
                }
            }
        }

        fn lang(&mut self, args: &str) {
            if let Some(l) = Lang::from_code(args) {
                self.lang = l;
                self.save_choice(toren_settings::Key::Language, l.code());
            } else if !args.is_empty() {
                out!(
                    self,
                    "{RED}{} {args}{NORMAL}\n",
                    self.t(Msg::UnknownLanguage)
                );
            }
            out!(
                self,
                "{} {} ({})\n",
                self.t(Msg::Language),
                self.lang.native_name(),
                self.lang.code()
            );
            if Lang::from_code(args).is_none() {
                out!(self, "{}", self.t(Msg::Available));
                for l in Lang::ALL {
                    out!(self, " {} ({})", l.code(), l.native_name());
                }
                out!(self, "\n");
            }
        }

        fn power(&mut self, action: PowerAction) {
            let Some(power) = self.power else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::NoPower));
                return;
            };
            let msg = if action == PowerAction::Restart {
                Msg::Rebooting
            } else {
                Msg::ShuttingDown
            };
            if self.logs_start {
                self.log("save");
            }
            out!(self, "{YELLOW}{}{NORMAL}\n", self.t(msg));
            self.out.flush();
            self.desktop_ran();
            if let Err(e) = libtoren::power(power, action) {
                out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::NoPower));
                return;
            }
            // The kernel saves the files and cuts the power; wait for it.
            loop {
                let _ = self.wake.wait(Deadline::Never);
                let _ = self.read_keys();
            }
        }

        fn exit(&mut self, _: &str) {
            self.exit = true;
        }

        /// A path that cannot be used.
        fn unfit(&mut self, why: Unfit) {
            let text = self.t(match why {
                Unfit::TooLong => Msg::PathTooLong,
                Unfit::Space => Msg::PathWithSpace,
            });
            out!(self, "{RED}{text}{NORMAL}\n");
        }

        /// `cd [path]`: without a path to the user's home folder, if there is one.
        fn cd(&mut self, args: &str) {
            let Some(tfs) = self.tfs else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::FsUnavailable));
                return;
            };
            let home = args.is_empty();
            let Some(to) = self.folder.join(if home { HOME } else { args }) else {
                self.unfit(Unfit::TooLong);
                return;
            };
            match linux::check_folder(tfs, to.as_str()) {
                Ok(()) => self.folder = to,
                // Nobody has saved anything there yet.
                Err(_) if home => self.folder = Path::ROOT,
                Err(why) => out!(self, "cd: {why}\n"),
            }
        }

        fn ls(&mut self, args: &str) {
            match args.strip_prefix("--json") {
                Some(path) => self.file("ls --json", path.trim()),
                None => self.file("ls", args),
            }
        }

        /// A file command whose whole argument is one path; only `ls` does without.
        fn file(&mut self, cmd: &str, path: &str) {
            if path.is_empty() && !cmd.starts_with("ls") {
                out!(
                    self,
                    "{} {cmd} {}\n",
                    self.t(Msg::Usage),
                    self.t(Msg::ArgPath)
                );
                return;
            }
            match cwd::Command::rest(cmd, path, &self.folder) {
                Ok(command) => self.file_command(command.as_str()),
                Err(why) => self.unfit(why),
            }
        }

        /// `write <path> <text>`
        fn write_file(&mut self, args: &str) {
            if args.is_empty() {
                out!(
                    self,
                    "{} write {}\n",
                    self.t(Msg::Usage),
                    self.t(Msg::ArgPathText)
                );
                return;
            }
            match cwd::Command::word(args, 0, &self.folder) {
                Ok(args) => {
                    let mut line = [0u8; cwd::PATH_MAX + line::LINE_MAX + 32];
                    if let Some(command) = join(&mut line, "write ", args.as_str()) {
                        self.file_command(command);
                    }
                }
                Err(why) => self.unfit(why),
            }
        }

        /// The user turns the computer off, so a desktop that has not run for long did not fail:
        /// the file service forgets this start (ADR-0064 section 5). Nothing waits long for it.
        fn desktop_ran(&mut self) {
            const WAIT_NS: u64 = 2_000_000_000;
            if let (Some(Ok(child)), Ok(now)) = (self.start_tfs_client("desktop-ran"), clock_get())
            {
                let _ = self.wait_status(child.handle(), Some(now.saturating_add(WAIT_NS)));
            }
        }

        /// Run `command` in `tfs-client`, which takes absolute paths.
        fn file_command(&mut self, command: &str) {
            self.out.flush();
            match self.start_tfs_client(command) {
                Some(Ok(child)) => {
                    let _ = process_label(child.handle(), "tfs-client");
                    self.wait_child(child);
                }
                Some(Err(e)) => {
                    out!(self, "{RED}{}: {e:?}{NORMAL}\n", self.t(Msg::FsUnavailable));
                }
                None => out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::FsUnavailable)),
            }
        }

        /// `None` without a file service.
        fn start_tfs_client(&self, command: &str) -> Option<Result<OwnedHandle, libtoren::Error>> {
            let (image, len) = self.tfs_client?;
            let grants = [SpawnGrant {
                name: "tfs",
                handle: self.tfs?,
                rights: rights::SEND,
                flags: 0,
            }];
            let spawner = self.spawner?;
            Some(process_spawn(
                spawner,
                image,
                len,
                KILL_ON_CLOSE,
                &grants,
                command,
            ))
        }

        /// `foreign`: start `fsread` with the arguments (none: `list`), the disk's read-only
        /// endpoint and, for `copy`, the file service. It prints its own output.
        fn foreign(&mut self, args: &str) {
            let (Some(spawner), Some(block), Some((image, len))) =
                (self.spawner, self.foreign, self.fsread)
            else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::ForeignUnavailable));
                return;
            };
            let block = SpawnGrant {
                name: "block-ro",
                handle: block,
                rights: rights::SEND | rights::GRANT,
                flags: 0,
            };
            // The path in Toren's own files.
            let own = match args.split_whitespace().next() {
                Some("copy") => 3,
                Some("put") => 2,
                _ => usize::MAX,
            };
            let command = match cwd::Command::word(args, own, &self.folder) {
                Ok(command) => command,
                Err(why) => {
                    self.unfit(why);
                    return;
                }
            };
            let command = match command.as_str().trim() {
                "" => "list",
                command => command,
            };
            // The write endpoint goes only with a command that writes: the command, typed with
            // its partition and path, is the confirmation (fsread refuses volumes another
            // system may still have mounted, and never writes over an existing name).
            let writes = matches!(
                command.split_whitespace().next(),
                Some("put" | "mkdir" | "rm")
            );
            let fat = match (writes, self.foreign_write) {
                (true, Some(fat)) => Some(SpawnGrant {
                    name: "block-fat",
                    handle: fat,
                    rights: rights::SEND | rights::GRANT,
                    flags: 0,
                }),
                _ => None,
            };
            let tfs = self.tfs.map(|tfs| SpawnGrant {
                name: "tfs",
                handle: tfs,
                rights: rights::SEND,
                flags: 0,
            });
            self.out.flush();
            let spawn = |grants: &[SpawnGrant]| {
                process_spawn(spawner, image, len, KILL_ON_CLOSE, grants, command)
            };
            let spawned = match (tfs, fat) {
                (Some(tfs), Some(fat)) => spawn(&[block, tfs, fat]),
                (Some(tfs), None) => spawn(&[block, tfs]),
                (None, Some(fat)) => spawn(&[block, fat]),
                (None, None) => spawn(&[block]),
            };
            match spawned {
                Ok(child) => {
                    let _ = process_label(child.handle(), "fsread");
                    self.wait_child(child);
                }
                Err(e) => out!(
                    self,
                    "{RED}{}: {e:?}{NORMAL}\n",
                    self.t(Msg::ForeignUnavailable)
                ),
            }
        }

        /// `rhai <file> [arguments]`: run a script in `rhai-runner` (ADR-0040). The runner gets
        /// the file service only to read the script and closes it before the script starts;
        /// Ctrl+C ends it. It prints its own output and errors.
        fn rhai(&mut self, args: &str) {
            if args.trim().is_empty() {
                out!(
                    self,
                    "{} rhai {}\n",
                    self.t(Msg::Usage),
                    self.t(Msg::ArgScript)
                );
                return;
            }
            let (Some(spawner), Some(tfs), Some((image, len))) =
                (self.spawner, self.tfs, self.rhai)
            else {
                out!(self, "{RED}{}{NORMAL}\n", self.t(Msg::RhaiUnavailable));
                return;
            };
            let args = match cwd::Command::word(args, 0, &self.folder) {
                Ok(args) => args,
                Err(why) => {
                    self.unfit(why);
                    return;
                }
            };
            let mut line = [0u8; cwd::PATH_MAX + line::LINE_MAX + 32];
            let lang = match self.lang {
                Lang::En => "lang=en ",
                Lang::Sv => "lang=sv ",
            };
            let Some(command) = join(&mut line, lang, args.as_str()) else {
                return;
            };
            let grants = [SpawnGrant {
                name: "tfs",
                handle: tfs,
                rights: rights::SEND,
                flags: 0,
            }];
            self.out.flush();
            match process_spawn(spawner, image, len, KILL_ON_CLOSE, &grants, command) {
                Ok(child) => {
                    let _ = process_label(child.handle(), "rhai-runner");
                    self.wait_child(child);
                }
                Err(e) => out!(
                    self,
                    "{RED}{}: {e:?}{NORMAL}\n",
                    self.t(Msg::RhaiUnavailable)
                ),
            }
        }

        /// Wait until child `h` has ended, or until `deadline` (monotonic
        /// ns) passes: `None` then. Ctrl+C ends the child. Keys typed
        /// meanwhile are kept for the next line. If the child cannot be
        /// waited for (no wake-up), it is ended and `None` returned.
        fn wait_status(&mut self, h: Handle, deadline: Option<u64>) -> Option<ExitStatus> {
            if process_bind(h, Some((self.wake, CHILD))).is_err() {
                let _ = process_kill(h);
                return None;
            }
            let wait = deadline.map_or(Deadline::Never, Deadline::At);
            let status = loop {
                if let Ok(Some(status)) = process_status(h) {
                    break Some(status);
                }
                if let Some(d) = deadline
                    && clock_get().is_ok_and(|now| now >= d)
                {
                    break None;
                }
                let _ = self.wake.wait(wait);
                if self.read_keys_with(true).1 {
                    let _ = process_kill(h);
                    out!(self, "{DIM}^C{NORMAL}\n");
                }
            };
            let _ = process_bind(h, None);
            status
        }

        /// Wait until `child` has ended; Ctrl+C ends it. Keys typed
        /// meanwhile are kept for the next line.
        fn wait_child(&mut self, child: OwnedHandle) {
            if let Some(status) = self.wait_status(child.handle(), None) {
                self.show_status(status);
            }
        }

        fn show_status(&mut self, status: ExitStatus) {
            match status {
                // The client printed its own error.
                ExitStatus::Exited(0 | 1) | ExitStatus::Killed => {}
                other => out!(
                    self,
                    "{RED}{} {other:?}{NORMAL}\n",
                    self.t(Msg::ProgramEnded)
                ),
            }
        }
    }

    /// The CPU model came with its spaces as `_` (arguments are split on
    /// spaces); show it with spaces again.
    struct Spaced<'a>(&'a Text);

    impl core::fmt::Display for Spaced<'_> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let text = core::str::from_utf8(&self.0.buf[..self.0.len]).unwrap_or("");
            for (i, part) in text.split('_').enumerate() {
                if i > 0 {
                    f.write_str(" ")?;
                }
                f.write_str(part)?;
            }
            Ok(())
        }
    }
}
