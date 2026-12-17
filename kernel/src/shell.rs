//! Skalet: en radredigerare och en tabell med kommandon.
//!
//! Kommandona finns med både DOS- och Linux-namn (t.ex. `dir`/`ls`,
//! `cls`/`clear`, `type`/`cat`), så att man känner igen sig oavsett bakgrund.

use crate::arch::{self, Key, Keymap};
use crate::console::{CONSOLE, Color};
use crate::i18n::{self, Lang, Msg, t};
use crate::{OS_COMMIT, OS_NAME, OS_VERSION, cprint, fs, limine, print, println};

const LINE_MAX: usize = 200;
const HISTORY: usize = 16;
const PROMPT: &str = "toren:/> ";

enum Usage {
    None,
    Lit(&'static str),
    Arg(Msg),
}

struct Command {
    names: &'static [&'static str],
    usage: Usage,
    help: Msg,
    run: fn(&str),
    /// Samma information som JSON (`--json`), för skript. `None` = stöds inte.
    json: Option<fn(&str)>,
}

// Kommandonamnen översätts aldrig, bara hjälptexterna.
static COMMANDS: &[Command] = &[
    Command { names: &["help", "?", "man"], usage: Usage::None, help: Msg::HelpHelp, run: cmd_help, json: None },
    Command { names: &["clear", "cls"], usage: Usage::None, help: Msg::HelpClear, run: cmd_clear, json: None },
    Command { names: &["echo"], usage: Usage::Arg(Msg::ArgText), help: Msg::HelpEcho, run: cmd_echo, json: None },
    Command { names: &["ls", "dir"], usage: Usage::Lit("[path]"), help: Msg::HelpLs, run: cmd_ls, json: Some(json_ls) },
    Command { names: &["cat", "type"], usage: Usage::Arg(Msg::ArgPath), help: Msg::HelpCat, run: cmd_cat, json: None },
    Command { names: &["write"], usage: Usage::Arg(Msg::ArgPathText), help: Msg::HelpWrite, run: cmd_write, json: None },
    Command { names: &["mkdir", "md"], usage: Usage::Arg(Msg::ArgPath), help: Msg::HelpMkdir, run: cmd_mkdir, json: None },
    Command { names: &["rm", "del", "rmdir"], usage: Usage::Arg(Msg::ArgPath), help: Msg::HelpRm, run: cmd_rm, json: None },
    Command { names: &["lsblk", "disks"], usage: Usage::None, help: Msg::HelpLsblk, run: cmd_lsblk, json: None },
    Command { names: &["install"], usage: Usage::Arg(Msg::ArgModel), help: Msg::HelpInstall, run: cmd_install, json: None },
    Command { names: &["ver", "uname"], usage: Usage::Lit("[-a]"), help: Msg::HelpVer, run: cmd_ver, json: Some(json_ver) },
    Command { names: &["mem", "free"], usage: Usage::Lit("[-v]"), help: Msg::HelpMem, run: cmd_mem, json: Some(json_mem) },
    Command { names: &["cpu", "lscpu"], usage: Usage::None, help: Msg::HelpCpu, run: cmd_cpu, json: Some(json_cpu) },
    Command { names: &["date", "time"], usage: Usage::None, help: Msg::HelpDate, run: cmd_date, json: Some(json_date) },
    Command { names: &["whoami"], usage: Usage::None, help: Msg::HelpWhoami, run: cmd_whoami, json: None },
    Command { names: &["history"], usage: Usage::None, help: Msg::HelpHistory, run: cmd_history, json: None },
    Command { names: &["lang"], usage: Usage::Lit("[en|sv]"), help: Msg::HelpLang, run: cmd_lang, json: None },
    Command { names: &["keymap", "loadkeys", "keyb"], usage: Usage::Lit("[se|us]"), help: Msg::HelpKeymap, run: cmd_keymap, json: None },
    Command { names: &["locale"], usage: Usage::None, help: Msg::HelpLocale, run: cmd_locale, json: Some(json_locale) },
    Command { names: &["reboot"], usage: Usage::None, help: Msg::HelpReboot, run: cmd_reboot, json: None },
    Command { names: &["shutdown", "poweroff", "halt"], usage: Usage::None, help: Msg::HelpShutdown, run: cmd_shutdown, json: None },
    Command { names: &["uptime"], usage: Usage::None, help: Msg::HelpUptime, run: cmd_uptime, json: Some(json_uptime) },
    Command { names: &["sleep"], usage: Usage::Arg(Msg::ArgSeconds), help: Msg::HelpSleep, run: cmd_sleep, json: None },
    Command { names: &["pools"], usage: Usage::None, help: Msg::HelpPools, run: cmd_pools, json: Some(json_pools) },
    Command { names: &["security", "sec"], usage: Usage::None, help: Msg::HelpSecurity, run: cmd_security, json: Some(json_security) },
    Command { names: &["acpi"], usage: Usage::None, help: Msg::HelpAcpi, run: cmd_acpi, json: Some(json_acpi) },
    Command { names: &["selftest"], usage: Usage::None, help: Msg::HelpSelftest, run: cmd_selftest, json: Some(json_selftest) },
    Command { names: &["ps", "tasklist"], usage: Usage::None, help: Msg::HelpPs, run: cmd_ps, json: Some(json_ps) },
    Command { names: &["run", "start"], usage: Usage::Arg(Msg::ArgProgram), help: Msg::HelpRun, run: cmd_run, json: Some(json_run) },
    Command { names: &["pair"], usage: Usage::Arg(Msg::ArgPair), help: Msg::HelpPair, run: cmd_pair, json: None },
    #[cfg(target_arch = "x86_64")]
    Command { names: &["hwinfo"], usage: Usage::None, help: Msg::HelpHwinfo, run: cmd_hwinfo, json: None },
    #[cfg(target_arch = "x86_64")]
    Command { names: &["driver"], usage: Usage::Lit("<segment:bus:device.function> <module> | revoke <segment:bus:device.function>"), help: Msg::HelpDriver, run: cmd_driver, json: None },
    Command { names: &["display"], usage: Usage::Arg(Msg::ArgProgram), help: Msg::HelpDisplay, run: cmd_display, json: None },
    Command { names: &["session"], usage: Usage::Arg(Msg::ArgSession), help: Msg::HelpSession, run: cmd_session, json: None },
    Command { names: &["cap"], usage: Usage::Lit("list [pid]"), help: Msg::HelpCap, run: cmd_cap, json: Some(json_cap) },
    Command { names: &["irq", "interrupts"], usage: Usage::None, help: Msg::HelpIrq, run: cmd_irq, json: Some(json_irq) },
    Command { names: &["stress"], usage: Usage::Arg(Msg::ArgSeconds), help: Msg::HelpStress, run: cmd_stress, json: Some(json_stress) },
    Command { names: &["log", "dmesg"], usage: Usage::None, help: Msg::HelpLog, run: cmd_log, json: Some(json_log) },
    Command { names: &["crash"], usage: Usage::Lit("[ud|wx|hhdm|nx|null|stack]"), help: Msg::HelpCrash, run: cmd_crash, json: None },
];

// ---- Radredigerare ----

#[derive(Clone, Copy)]
struct Line {
    buf: [u8; LINE_MAX],
    len: usize,
}

impl Line {
    const EMPTY: Line = Line { buf: [0; LINE_MAX], len: 0 };

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    fn push(&mut self, c: char) -> bool {
        let n = c.len_utf8();
        if self.len + n > LINE_MAX {
            return false;
        }
        c.encode_utf8(&mut self.buf[self.len..]);
        self.len += n;
        true
    }

    fn pop(&mut self) -> bool {
        match self.as_str().chars().next_back() {
            Some(c) => {
                self.len -= c.len_utf8();
                true
            }
            None => false,
        }
    }

    fn chars(&self) -> usize {
        self.as_str().chars().count()
    }
}

struct History {
    lines: [Line; HISTORY],
    count: usize, // totalt antal någonsin inmatade rader
}

static HIST: crate::sync::Mutex<History> =
    crate::sync::Mutex::new(History { lines: [Line::EMPTY; HISTORY], count: 0 });

impl History {
    fn add(&mut self, line: &Line) {
        if line.len == 0 {
            return;
        }
        if self.count > 0 && self.get(self.count - 1).map(|l| l.as_str()) == Some(line.as_str()) {
            return; // upprepa inte samma rad
        }
        self.lines[self.count % HISTORY] = *line;
        self.count += 1;
    }

    fn oldest(&self) -> usize {
        self.count.saturating_sub(HISTORY)
    }

    fn get(&self, i: usize) -> Option<&Line> {
        if i < self.oldest() || i >= self.count {
            None
        } else {
            Some(&self.lines[i % HISTORY])
        }
    }
}

fn erase(n: usize) {
    for _ in 0..n {
        print!("\x08");
    }
}

fn replace_line(line: &mut Line, new: &Line) {
    erase(line.chars());
    *line = *new;
    print!("{}", line.as_str());
}

/// Characters of the prompt and the line being edited that are on screen,
/// 0 when the shell is not waiting at the prompt. Output from a program that
/// runs in the background (`debug_write`) erases them first and the shell
/// draws them again afterwards, so program output and the prompt never end
/// up mixed on one line.
static SHOWN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
/// Set when background output erased the prompt: draw it again.
static REDRAW: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Whether the last background output ended a line.
static OUTPUT_ENDED_LINE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(true);

/// Serializes program output with the prompt: without it a program on
/// another core could erase the prompt between the shell's redraw and its
/// `SHOWN` update, and the next erase would eat the program's own text.
static PROMPT_TURN: crate::sync::Mutex<()> = crate::sync::Mutex::new(());

/// Print a program's output (`debug_write`) on the console: if the shell is
/// at the prompt, erase the prompt and the line first (redrawn by
/// `read_line` when it next wakes).
pub fn program_output(text: &str) {
    let _turn = PROMPT_TURN.lock();
    before_program_output();
    print!("{}", text);
    after_program_output(text);
}

fn before_program_output() {
    use core::sync::atomic::Ordering;
    let n = SHOWN.swap(0, Ordering::AcqRel);
    if n > 0 {
        erase(n);
        REDRAW.store(true, Ordering::Release);
    }
}

fn after_program_output(text: &str) {
    use core::sync::atomic::Ordering;
    if !text.is_empty() {
        OUTPUT_ENDED_LINE.store(text.ends_with('\n'), Ordering::Release);
    }
}

fn shown(line: &Line) {
    SHOWN.store(PROMPT.chars().count() + line.chars(), core::sync::atomic::Ordering::Release);
}

fn read_line() -> Line {
    use core::sync::atomic::Ordering;
    let mut line = Line::EMPTY;
    let mut hist_pos = HIST.lock().count;
    loop {
        {
            let _turn = PROMPT_TURN.lock();
            if REDRAW.swap(false, Ordering::AcqRel) {
                if !OUTPUT_ENDED_LINE.swap(true, Ordering::AcqRel) {
                    println!();
                }
                prompt();
                print!("{}", line.as_str());
            }
            shown(&line);
        }
        let Some(key) = crate::input::poll_console() else {
            crate::sched::wait(); // sov tills en tangent eller timern väcker oss (andra trådar kör under tiden)
            continue;
        };
        // Echo and edits, also the screen clear, never interleave with
        // program output.
        let _turn = PROMPT_TURN.lock();
        match key {
            Key::Enter => {
                SHOWN.store(0, Ordering::Release);
                println!();
                return line;
            }
            Key::Backspace => {
                if line.pop() {
                    print!("\x08");
                }
            }
            Key::Char(c) => {
                if line.push(c) {
                    print!("{}", c);
                }
            }
            Key::Tab => complete(&mut line),
            Key::CtrlC => {
                SHOWN.store(0, Ordering::Release);
                cprint!(Color::Dim, "^C");
                println!();
                return Line::EMPTY;
            }
            Key::CtrlL => {
                CONSOLE.lock().clear();
                prompt();
                print!("{}", line.as_str());
            }
            Key::Up => {
                let h = HIST.lock();
                if hist_pos > h.oldest() {
                    hist_pos -= 1;
                    if let Some(l) = h.get(hist_pos) {
                        let l = *l;
                        drop(h);
                        replace_line(&mut line, &l);
                    }
                }
            }
            Key::Down => {
                let h = HIST.lock();
                if hist_pos < h.count {
                    hist_pos += 1;
                    let l = h.get(hist_pos).copied().unwrap_or(Line::EMPTY);
                    drop(h);
                    replace_line(&mut line, &l);
                }
            }
            Key::Left | Key::Right => {} // redigering mitt i raden: kommer senare
            // The console consumes these (`input::poll_console`).
            Key::PageUp | Key::PageDown | Key::Freeze => {}
        }
    }
}

/// Tab-komplettering av kommandonamn.
fn complete(line: &mut Line) {
    let text = line.as_str();
    if text.contains(' ') || text.is_empty() {
        return;
    }
    let mut found: Option<&str> = None;
    let mut matches = 0;
    for cmd in COMMANDS {
        for name in cmd.names {
            if name.starts_with(text) {
                matches += 1;
                found = Some(name);
            }
        }
    }
    if matches == 1 {
        let rest = &found.unwrap()[text.len()..];
        for c in rest.chars().chain(Some(' ')) {
            line.push(c);
        }
        print!("{} ", rest);
    } else if matches > 1 {
        println!();
        for cmd in COMMANDS {
            for name in cmd.names.iter().filter(|n| n.starts_with(text)) {
                print!("{}  ", name);
            }
        }
        println!();
        prompt();
        print!("{}", line.as_str());
    }
}

fn prompt() {
    cprint!(Color::Green, "{}", PROMPT);
}

pub fn run() -> ! {
    loop {
        prompt();
        let line = read_line();
        HIST.lock().add(&line);
        execute(line.as_str());
    }
}

/// Kör en kommandorad. Används av skalet och av testläget (`test=json`).
pub fn execute(input: &str) {
    let input = input.trim();
    if input.is_empty() {
        return;
    }
    let (name, args) = match input.split_once(char::is_whitespace) {
        Some((n, a)) => (n, a.trim()),
        None => (input, ""),
    };
    // DOS är skiftlägesokänsligt, så vi är det också för kommandonamn.
    let mut lower = [0u8; 32];
    let name = if name.len() <= lower.len() {
        for (d, s) in lower.iter_mut().zip(name.bytes()) {
            *d = s.to_ascii_lowercase();
        }
        core::str::from_utf8(&lower[..name.len()]).unwrap_or(name)
    } else {
        name
    };
    // `--json` kan stå var som helst bland argumenten.
    let json = args.split_whitespace().any(|a| a == "--json");
    let rest;
    let args = if json {
        let mut r = alloc::string::String::new();
        for a in args.split_whitespace().filter(|a| *a != "--json") {
            if !r.is_empty() {
                r.push(' ');
            }
            r.push_str(a);
        }
        rest = r;
        rest.as_str()
    } else {
        args
    };
    match COMMANDS.iter().find(|c| c.names.contains(&name)) {
        Some(cmd) if json => match cmd.json {
            Some(f) => f(args),
            None => cprint!(Color::Red, "{} {}\n", t(Msg::NoJson), name),
        },
        Some(cmd) => (cmd.run)(args),
        None => {
            cprint!(Color::Red, "{} {}", t(Msg::UnknownCommand), name);
            println!("  {}", t(Msg::TryHelp));
        }
    }
}

// ---- Kommandon ----

fn cmd_help(_: &str) {
    cprint!(Color::Bright, "{}", t(Msg::HelpTitle));
    cprint!(Color::Dim, "  {}\n", t(Msg::HelpAliases));
    for cmd in COMMANDS {
        let mut width = 0;
        for (i, name) in cmd.names.iter().enumerate() {
            if i > 0 {
                cprint!(Color::Dim, "/");
                width += 1;
            }
            cprint!(Color::Cyan, "{}", name);
            width += name.chars().count();
        }
        let usage = match cmd.usage {
            Usage::None => "",
            Usage::Lit(s) => s,
            Usage::Arg(m) => t(m),
        };
        if !usage.is_empty() {
            print!(" {}", usage);
            width += usage.chars().count() + 1;
        }
        for _ in width..32 {
            print!(" ");
        }
        print!("{}", t(cmd.help));
        if cmd.json.is_some() {
            cprint!(Color::Dim, " *");
        }
        println!();
    }
    cprint!(Color::Dim, "{}\n", t(Msg::HelpFooter));
    cprint!(Color::Dim, "{}\n", t(Msg::HelpJson));
}

fn cmd_clear(_: &str) {
    CONSOLE.lock().clear();
}

fn cmd_echo(args: &str) {
    println!("{}", args);
}

/// Run a file command through the file service (`fs.rs`). The client prints
/// the result and its own errors; only a missing service is reported here.
fn file_command(cmd: &str, args: &str) {
    let result = file_line(cmd, args).ok_or(fs::Error::NoMemory).and_then(|line| fs::run(&line));
    if let Err(e) = result {
        cprint!(Color::Red, "{}: {:?}\n", t(Msg::FsUnavailable), e);
    }
}

/// `cmd args`, or `None` without memory for it.
fn file_line(cmd: &str, args: &str) -> Option<alloc::string::String> {
    let mut line = alloc::string::String::new();
    line.try_reserve_exact(cmd.len() + 1 + args.len()).ok()?;
    line.push_str(cmd);
    line.push(' ');
    line.push_str(args);
    Some(line)
}

/// `cmd <path>`: the usage line if the path is missing.
fn file_command_with_path(cmd: &str, args: &str, usage: Msg) {
    if args.is_empty() {
        println!("{} {} {}", t(Msg::Usage), cmd, t(usage));
        return;
    }
    file_command(cmd, args);
}

fn cmd_ls(args: &str) {
    file_command("ls", args);
}

fn cmd_cat(args: &str) {
    file_command_with_path("cat", args, Msg::ArgPath);
}

fn cmd_write(args: &str) {
    file_command_with_path("write", args, Msg::ArgPathText);
}

fn cmd_mkdir(args: &str) {
    file_command_with_path("mkdir", args, Msg::ArgPath);
}

fn cmd_rm(args: &str) {
    file_command_with_path("rm", args, Msg::ArgPath);
}

/// The disk and its partitions, from the disk driver through the file service.
fn cmd_lsblk(_: &str) {
    file_command("lsblk", "");
}

/// `install`: list the disk and show this boot's code; `install <code>`: install after the
/// typed confirmation. The installer checks the code itself and prints everything.
fn cmd_install(args: &str) {
    if let Err(e) = fs::install(args) {
        cprint!(Color::Red, "install: {:?}\n", e);
    }
}

fn cmd_ver(args: &str) {
    if args == "-a" {
        println!("{} {} {} {}", OS_NAME, OS_VERSION, arch::NAME, t(Msg::UnameNote));
        return;
    }
    cprint!(Color::Bright, "{} {} {}", OS_NAME, t(Msg::Version), OS_VERSION);
    println!(" ({})  [{}]", OS_COMMIT, arch::NAME);
    if let Some((name, version)) = limine::bootloader() {
        println!("{} {} {}", t(Msg::Bootloader), name, version);
    }
    let c = CONSOLE.lock();
    let (cols, rows) = c.size();
    let res = c.resolution();
    drop(c);
    match res {
        Some((w, h)) => println!(
            "{} {}x{} {}, {}x{} {}",
            t(Msg::Screen), w, h, t(Msg::Pixels), cols, rows, t(Msg::Characters)
        ),
        None => println!("{} {}", t(Msg::Screen), t(Msg::NoScreen)),
    }
}

fn mem_kind(kind: u64) -> Msg {
    match kind {
        0 => Msg::MemUsable,
        1 => Msg::MemReserved,
        2 => Msg::MemAcpiReclaim,
        3 => Msg::MemAcpiNvs,
        4 => Msg::MemBad,
        5 if crate::limine::reclaimed() => Msg::MemBootloaderReclaimed,
        5 => Msg::MemBootloader,
        6 => Msg::MemKernelModules,
        7 => Msg::MemFramebuffer,
        _ => Msg::MemUnknown,
    }
}

/// Skriv en etikett utfylld till en viss bredd (räknat i tecken, inte byte,
/// så att åäö och andra icke-ASCII-tecken inte förstör kolumnerna).
fn label(text: &str, width: usize) {
    print!("{}", text);
    for _ in text.chars().count()..width {
        print!(" ");
    }
}

fn cmd_mem(args: &str) {
    let st = crate::mm::stats();
    let mib = |b: u64| b / (1024 * 1024);
    let kib = |b: u64| b / 1024;
    label(t(Msg::MemPhysTotal), 26);
    println!("{:>7} MiB", mib(st.phys_total));
    label(t(Msg::MemFree), 26);
    println!("{:>7} MiB", mib(st.phys_free));
    label(t(Msg::MemUsed), 26);
    println!("{:>7} MiB", mib(st.phys_total - st.phys_free));
    label(t(Msg::MemHeap), 26);
    println!("{:>7} KiB  ({} KiB {})", kib(st.heap_size), kib(st.heap_used), t(Msg::MemOfWhichUsed));
    label(t(Msg::MemPageTables), 26);
    println!("{:>7}      ({} {})", st.page_tables, st.huge_pages, t(Msg::MemHugePages));
    let slabs = crate::mm::heap::slab_stats();
    label(t(Msg::MemSlab), 26);
    println!(
        "{:>7} KiB  ({} {})",
        slabs.iter().map(|c| c.slabs * 4).sum::<u64>(),
        slabs.iter().map(|c| c.in_use).sum::<u64>(),
        t(Msg::MemSlabObjects)
    );
    if args != "-v" {
        cprint!(Color::Dim, "(mem -v)\n");
        return;
    }
    println!();
    println!("{}", t(Msg::MemBuddy));
    for (k, n) in crate::mm::frame::free_blocks().iter().enumerate() {
        let size = 4u64 << k;
        if size >= 1024 {
            print!("  {:>3} MiB: {:<5}", size / 1024, n);
        } else {
            print!("  {:>3} KiB: {:<5}", size, n);
        }
        if k % 4 == 3 {
            println!();
        }
    }
    println!();
    println!("{}", t(Msg::MemSlabClasses));
    for c in slabs {
        println!("  {:>5} B: {:>5} / {:<5} ({} slabs)", c.size, c.in_use, c.capacity, c.slabs);
    }
    println!();
    let map = limine::memmap();
    if map.is_empty() {
        println!("{}", t(Msg::NoMemmap));
        return;
    }
    let mut regions = 0;
    for e in map {
        regions += 1;
        println!(
            "{:#014x} - {:#014x}  {:>9} KiB  {}",
            e.base, e.base + e.length, e.length / 1024, t(mem_kind(e.kind))
        );
    }
    cprint!(Color::Dim, "{} {}\n", regions, t(Msg::MemRegions));
    cprint!(Color::Dim, "{} {:#x}\n", t(Msg::MemHhdm), crate::mm::hhdm_offset());
}

fn cmd_cpu(_: &str) {
    let mut buf = [0u8; 48];
    label(t(Msg::Architecture), 14);
    println!("{}", arch::NAME);
    label(t(Msg::Processor), 14);
    println!("{}", arch::cpu_model(&mut buf));
    label(t(Msg::CpuCores), 14);
    println!("{} / {}", arch::smp::online_count(), crate::acpi::info().cpus);
    cprint!(Color::Dim, "  CPU    HW-ID  KAP   LLC  {}\n", t(Msg::CpuRunning));
    for (i, _) in arch::smp::cpus() {
        let Some(c) = crate::cpu::info(i) else { continue };
        let llc = OrDash(c.llc_domain);
        println!("  {:>3}  {:>7}  {:>4}  {:>4}  {}", i, c.hw_id, c.capacity, llc, crate::sched::current_on(i).unwrap_or("-"));
    }
}

/// Visar `-` för ett okänt värde (`None`), med samma bredd och justering.
struct OrDash(Option<u32>);

impl core::fmt::Display for OrDash {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        match self.0 {
            Some(n) => core::fmt::Display::fmt(&n, f),
            None => f.pad("-"),
        }
    }
}

fn cmd_irq(_: &str) {
    cprint!(Color::Dim, "  CPU");
    for k in arch::smp::IRQ_KINDS {
        cprint!(Color::Dim, " {:>10}", k);
    }
    println!();
    for (i, counts) in arch::smp::cpus() {
        print!("  {:>3}", i);
        for n in counts {
            print!(" {:>10}", n);
        }
        println!();
    }
}

fn json_irq(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().key("cpus").begin_arr();
        for (i, counts) in arch::smp::cpus() {
            j.begin_obj().field_u64("cpu", i as u64);
            for (k, n) in arch::smp::IRQ_KINDS.iter().zip(counts) {
                j.field_u64(k, n);
            }
            j.end_obj();
        }
        j.end_arr().end_obj();
    });
}

fn cmd_stress(args: &str) {
    let secs = args.parse::<u64>().unwrap_or(2).clamp(1, 60);
    cprint!(Color::Dim, "{} {} s...\n", t(Msg::StressRunning), secs);
    let r = crate::selftest::stress(secs * 1000);
    let color = if r.ok { Color::Green } else { Color::Red };
    cprint!(color, "{}", if r.ok { t(Msg::Pass) } else { t(Msg::Fail) });
    println!(": {} {}, {} {}, {} {}", r.threads, t(Msg::PsThreads), r.cpus_used, t(Msg::StressCpusUsed), r.ops, t(Msg::StressOps));
}

fn json_stress(args: &str) {
    let secs = args.parse::<u64>().unwrap_or(2).clamp(1, 60);
    let r = crate::selftest::stress(secs * 1000);
    crate::json::print(&mut |j| {
        j.begin_obj()
            .field_bool("ok", r.ok)
            .field_u64("threads", r.threads as u64)
            .field_u64("cpus_used", r.cpus_used as u64)
            .field_u64("ops", r.ops)
            .end_obj();
    });
}

fn cmd_date(_: &str) {
    // Datumformatet är ISO 8601 för alla språk tills vidare: entydigt överallt.
    match arch::rtc() {
        Some(d) => println!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            d.year, d.month, d.day, d.hour, d.minute, d.second
        ),
        None => println!("{}", t(Msg::NoRtc)),
    }
}

fn cmd_whoami(_: &str) {
    println!("root");
    cprint!(Color::Dim, "{}\n", t(Msg::WhoamiNote));
}

fn cmd_history(_: &str) {
    let h = HIST.lock();
    for i in h.oldest()..h.count {
        if let Some(l) = h.get(i) {
            let s = *l;
            println!("{:>4}  {}", i + 1, s.as_str());
        }
    }
}

fn print_lang() {
    let l = i18n::lang();
    println!("{} {} ({})", t(Msg::Language), l.native_name(), l.code());
}

fn print_keymap() {
    let k = arch::keymap();
    println!("{} {} ({})", t(Msg::Keyboard), t(k.name()), k.code());
}

fn cmd_lang(args: &str) {
    if let Some(l) = Lang::from_code(args) {
        i18n::set_lang(l);
        setting_changed("lang", l.code());
        print_lang();
        return;
    }
    if !args.is_empty() {
        cprint!(Color::Red, "{} {}\n", t(Msg::UnknownLanguage), args);
    }
    print_lang();
    print!("{}", t(Msg::Available));
    for l in Lang::ALL {
        print!(" {} ({})", l.code(), l.native_name());
    }
    println!();
}

fn cmd_keymap(args: &str) {
    if let Some(k) = Keymap::from_code(args) {
        arch::set_keymap(k);
        setting_changed("keymap", k.code());
        print_keymap();
        return;
    }
    if !args.is_empty() {
        cprint!(Color::Red, "{} {}\n", t(Msg::UnknownKeymap), args);
    }
    print_keymap();
    print!("{}", t(Msg::Available));
    for k in Keymap::ALL {
        print!(" {} ({})", k.code(), t(k.name()));
    }
    println!();
}

fn cmd_locale(_: &str) {
    print_lang();
    print_keymap();
    println!("{} {}", t(Msg::TimeZone), t(Msg::TimeZoneUtc));
}

fn cmd_reboot(_: &str) {
    cprint!(Color::Yellow, "{}\n", t(Msg::Rebooting));
    crate::power::shutdown(crate::power::Action::Restart);
}

fn cmd_shutdown(_: &str) {
    cprint!(Color::Yellow, "{}\n", t(Msg::ShuttingDown));
    crate::power::shutdown(crate::power::Action::PowerOff);
}

fn cmd_uptime(_: &str) {
    let s = crate::time::uptime_ms() / 1000;
    println!("{} {} h {} min {} s", t(Msg::Uptime), s / 3600, (s / 60) % 60, s % 60);
    #[cfg(target_arch = "x86_64")]
    if let Some((source, tsc, lapic)) = arch::timer_calibration() {
        println!("{}: {} TSC={} Hz LAPIC/16={} Hz", t(Msg::TimerCalibration), source, tsc, lapic);
    }
}

fn cmd_sleep(args: &str) {
    match args.parse::<u64>() {
        Ok(n) => crate::time::sleep_ms(n * 1000),
        Err(_) => println!("{} sleep {}", t(Msg::Usage), t(Msg::ArgSeconds)),
    }
}

/// Poolernas egenskaper med stabila namn (används även i `--json`).
const POOL_FLAGS: [(u32, &str); 6] = {
    use crate::mm::pool::*;
    [
        (CPU_VISIBLE, "cpu-visible"),
        (DEVICE_LOCAL, "device-local"),
        (CONTIGUOUS, "contiguous"),
        (COHERENT, "coherent"),
        (CACHEABLE, "cacheable"),
        (WRITE_COMBINING, "write-combining"),
    ]
};

fn pool_flag_names(flags: u32) -> impl Iterator<Item = &'static str> {
    POOL_FLAGS.iter().filter(move |(bit, _)| flags & bit != 0).map(|(_, name)| *name)
}

fn cmd_pools(_: &str) {
    use crate::mm::pool::{self, PoolKind};
    let (pools, n) = pool::list();
    for (i, p) in pools[..n].iter().flatten().enumerate() {
        let name = match p.kind {
            PoolKind::System => t(Msg::PoolSystem),
            PoolKind::Framebuffer => t(Msg::PoolFramebuffer),
        };
        cprint!(Color::Cyan, "{} ", i);
        label(name, 14);
        print!("{:>7} MiB  ", p.size / (1024 * 1024));
        if p.base != 0 {
            print!("@ {:#x}  ", p.base);
        }
        for (i, name) in pool_flag_names(p.flags).enumerate() {
            cprint!(Color::Dim, "{}{}", if i > 0 { ", " } else { "" }, name);
        }
        println!();
    }
    cprint!(Color::Dim, "{}\n", t(Msg::PoolNote));
}

fn status_line(text: &str, ok: bool, detail: &str) {
    label(text, 56);
    if ok {
        cprint!(Color::Green, "{}", detail);
    } else {
        cprint!(Color::Yellow, "{}", detail);
    }
    println!();
}

fn cmd_security(_: &str) {
    use crate::arch::Protection;
    let sec = arch::security();
    let prot = |p: Protection| match p {
        Protection::On => (true, t(Msg::SecOn)),
        Protection::Unsupported => (false, t(Msg::SecUnsupported)),
    };
    let a = arch::paging::audit();
    let mut detail = alloc::format!("{} ({} {}, {} {})", t(Msg::SecOn), a.mappings, t(Msg::SecMappings), a.virtual_wx, t(Msg::SecViolations));
    status_line(t(Msg::SecWx), a.virtual_wx == 0, &detail);
    detail = alloc::format!(
        "{} ({} {}, {} {})",
        if a.physical_wx == 0 { t(Msg::SecOn) } else { t(Msg::Violated) },
        a.exec_pages,
        t(Msg::SecExecPages),
        a.physical_wx,
        t(Msg::SecViolations)
    );
    status_line(t(Msg::SecWxPhys), a.physical_wx == 0, &detail);
    for (label_msg, p) in [
        (Msg::SecNx, sec.nx),
        (Msg::SecWp, sec.kernel_wp),
        (Msg::SecSmep, sec.smep),
        (Msg::SecSmap, sec.smap),
        (Msg::SecUmip, sec.umip),
    ] {
        let (ok, text) = prot(p);
        status_line(t(label_msg), ok, text);
    }
    if let Some((_, virtual_base)) = limine::executable_address() {
        let kaslr = virtual_base != 0xffff_ffff_8000_0000;
        detail = alloc::format!(
            "{} ({} {:#x})",
            if kaslr { t(Msg::SecOn) } else { t(Msg::SecOff) },
            t(Msg::SecKernelAt),
            virtual_base
        );
        status_line(t(Msg::SecKaslr), kaslr, &detail);
    }
    status_line(t(Msg::SecGuard), true, t(Msg::SecOn));
    status_line(t(Msg::SecZero), true, t(Msg::SecOn));
    status_line(t(Msg::SecRandom), sec.hw_random, if sec.hw_random { t(Msg::SecOn) } else { t(Msg::SecRandomWeak) });
    let acpi = crate::acpi::info();
    let iommu = acpi.has_table(b"DMAR") || acpi.has_table(b"IVRS");
    status_line(t(Msg::SecIommu), iommu, if iommu { t(Msg::SecIommuFound) } else { t(Msg::SecIommuNone) });
    status_line(t(Msg::SecTier), false, t(security_tier()));
    match sec.mem_encryption {
        Some(name) => {
            detail = alloc::format!("{}: {}", name, t(Msg::SecMemEncSupported));
            status_line(t(Msg::SecMemEnc), false, &detail);
        }
        None => status_line(t(Msg::SecMemEnc), false, t(Msg::SecMemEncNone)),
    }
    #[cfg(target_arch = "x86_64")]
    {
        let pages = crate::arch::pci_dma::for_each_orphan(|(segment, bus, device, function), pages, reason| {
            println!("  {:04x}:{:02x}:{:02x}.{}: {} {} ({})",
                segment, bus, device, function, pages, t(Msg::DmaOrphanPages), t(reason.message()));
        });
        println!("{}: {} {}", t(Msg::DmaOrphan), pages, t(Msg::DmaOrphanPages));
    }
}

/// The security tier and its reason (ADR-0026). Full needs enforced IOMMU
/// isolation, TPM 2.0 and Secure Boot; Toren enforces none of them yet, so
/// every machine is Basic for now and only the reason differs.
fn security_tier() -> Msg {
    let acpi = crate::acpi::info();
    if acpi.has_table(b"DMAR") || acpi.has_table(b"IVRS") { Msg::SecTierNotEnforced } else { Msg::SecTierNoIommu }
}

/// `hwinfo`: what docs/HARDWARE.md asks for, on one screen, so a hardware
/// report is one photo. The labels are a report format, like `--json` keys:
/// English in every locale, so reports read the same.
#[cfg(target_arch = "x86_64")]
fn cmd_hwinfo(_: &str) {
    let (loader, loader_version) = limine::bootloader().unwrap_or(("?", ""));
    println!("{} {} (commit {})  {}  {} {}", OS_NAME, OS_VERSION, OS_COMMIT, arch::NAME, loader, loader_version);
    let mut buf = [0u8; 48];
    println!("CPU       {}", arch::cpu_model(&mut buf));
    let mut vendor = [0u8; 12];
    let (vendor, family, model, stepping) = arch::cpu_signature(&mut vendor);
    println!("          {} family {:#x} model {:#x} stepping {}, {}/{} cores", vendor, family, model,
        stepping, arch::smp::online_count(), crate::acpi::info().cpus);
    let st = crate::mm::stats();
    println!("RAM       {} MiB usable, {} MiB free", st.phys_total >> 20, st.phys_free >> 20);
    let firmware = match limine::firmware() {
        Some(limine::Firmware::Uefi64) => "UEFI 64-bit",
        Some(limine::Firmware::Uefi32) => "UEFI 32-bit",
        Some(limine::Firmware::Bios) => "BIOS/CSM",
        _ => "unknown",
    };
    // Toren cannot read the SecureBoot variable (no UEFI runtime services).
    // The ISO's Limine is unsigned: with Secure Boot on, firmware with only
    // the default keys refuses to start it.
    println!("Firmware  {}, Secure Boot {}", firmware,
        if firmware.starts_with("UEFI") { "not read (unsigned ISO: off or own keys)" } else { "n/a" });
    let sec = arch::security();
    let on = |p: arch::Protection| if matches!(p, arch::Protection::On) { "+" } else { "-" };
    let audit_ok = arch::paging::audit().ok();
    println!("Security  {}; NX{} WP{} SMEP{} SMAP{} UMIP{} RDRAND{} W^X {}", t(security_tier()),
        on(sec.nx), on(sec.kernel_wp), on(sec.smep), on(sec.smap), on(sec.umip),
        if sec.hw_random { "+" } else { "-" }, if audit_ok { "ok" } else { "VIOLATED" });
    let acpi = crate::acpi::info();
    let iommu = if acpi.has_table(b"DMAR") { "DMAR" } else if acpi.has_table(b"IVRS") { "IVRS" } else { "none" };
    println!("ACPI      {} tables, IOMMU table: {}", acpi.table_count, iommu);
    crate::arch::pci::hwinfo();
    let screen = CONSOLE.lock().resolution();
    match screen {
        Some((w, h)) => println!("Screen    {}x{}", w, h),
        None => println!("Screen    none"),
    }
    println!("Disks");
    file_command("lsblk", "--short");
}

fn cmd_acpi(_: &str) {
    let info = crate::acpi::info();
    if info.table_count == 0 {
        println!("{}", t(Msg::AcpiNone));
        return;
    }
    print!("{} ", t(Msg::AcpiTables));
    for name in info.table_names() {
        cprint!(Color::Cyan, "{} ", name);
    }
    println!();
    println!("{} {}", t(Msg::AcpiCpus), info.cpus);
    if info.ioapic_addr != 0 {
        println!("{} {:#x}", t(Msg::AcpiIoapic), info.ioapic_addr);
    }
    #[cfg(target_arch = "x86_64")]
    crate::arch::pci::list();
}

fn cmd_selftest(_: &str) {
    if !crate::selftest::BUILT_IN {
        cprint!(Color::Yellow, "{}\n", t(Msg::SelftestNotBuilt));
        return;
    }
    let (passed, total) = crate::selftest::run_all(&mut |test, ok| {
        label(t(test.name), 56);
        if ok {
            cprint!(Color::Green, "{}\n", t(Msg::Pass));
        } else {
            cprint!(Color::Red, "{}\n", t(Msg::Fail));
        }
    });
    let color = if passed == total { Color::Green } else { Color::Red };
    cprint!(color, "{}/{} {}\n", passed, total, t(Msg::TestSummary));
}

fn cmd_crash(args: &str) {
    use crate::selftest::Crash;
    cprint!(Color::Yellow, "{}\n", t(Msg::CrashWarn));
    let crash = Crash::from_code(args).unwrap_or(Crash::Ud);
    if crash == Crash::Hhdm {
        cprint!(Color::Dim, "{}\n", t(Msg::FaultAlias));
    }
    crate::selftest::trigger(crash);
}

fn setting_changed(setting: &str, value: &str) {
    use crate::event::{Event, EventId, Key, Severity};
    Event::new(EventId::SettingChanged, Severity::Info).with(Key::Setting, setting).with(Key::Value, value).emit();
}

// ---- Händelseloggen ----

fn cmd_log(_: &str) {
    use crate::event::{Severity, Value};
    let (total, dropped) = crate::event::for_each(&mut |ev| {
        let color = match ev.severity {
            Severity::Debug => Color::Dim,
            Severity::Info => Color::Normal,
            Severity::Warning => Color::Yellow,
            Severity::Error | Severity::Fatal => Color::Red,
        };
        cprint!(Color::Dim, "[{:>5}.{:03}] ", ev.time_ms / 1000, ev.time_ms % 1000);
        cprint!(color, "{:<7} {}", ev.severity.code(), t(ev.id.text()));
        cprint!(Color::Dim, "  {}", ev.id.code());
        for (k, v) in ev.fields() {
            match v {
                Value::U64(n) => cprint!(Color::Dim, " {}={}", k.code(), n),
                Value::Addr(a) => cprint!(Color::Dim, " {}={:#x}", k.code(), a),
                Value::Text(s) => cprint!(Color::Dim, " {}={}", k.code(), s.as_str()),
            }
        }
        println!();
    });
    cprint!(Color::Dim, "{} {}", t(Msg::LogTotal), total);
    if dropped > 0 {
        cprint!(Color::Yellow, ", {} {}", dropped, t(Msg::LogDropped));
    }
    println!();
}

// ---- --json ----
//
// Nycklar och värden följer konventionerna i json.rs. Ändras de är det en
// ändring som skript märker: skriv den i CHANGELOG.

fn json_log(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().key("events").begin_arr();
        let (total, dropped) = crate::event::for_each(&mut |ev| crate::event::write_json(j, ev));
        j.end_arr().field_u64("total", total).field_u64("dropped", dropped).end_obj();
    });
}

fn json_ver(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().field_str("os", OS_NAME).field_str("version", OS_VERSION).field_str("arch", arch::NAME);
        j.key("bootloader");
        match limine::bootloader() {
            Some((name, version)) => j.begin_obj().field_str("name", name).field_str("version", version).end_obj(),
            None => j.null(),
        };
        let c = CONSOLE.lock();
        let (cols, rows) = c.size();
        let res = c.resolution();
        drop(c);
        j.key("screen");
        match res {
            Some((w, h)) => j
                .begin_obj()
                .field_u64("width", w as u64)
                .field_u64("height", h as u64)
                .field_u64("columns", cols as u64)
                .field_u64("rows", rows as u64)
                .end_obj(),
            None => j.null(),
        };
        j.end_obj();
    });
}

/// Limines minnestyper som stabila namn.
fn mem_kind_code(kind: u64) -> &'static str {
    match kind {
        0 => "usable",
        1 => "reserved",
        2 => "acpi_reclaimable",
        3 => "acpi_nvs",
        4 => "bad",
        5 => "bootloader_reclaimable",
        6 => "kernel_and_modules",
        7 => "framebuffer",
        _ => "unknown",
    }
}

fn json_mem(_: &str) {
    crate::json::print(&mut |j| {
        let st = crate::mm::stats();
        j.begin_obj()
            .field_u64("phys_total", st.phys_total)
            .field_u64("phys_free", st.phys_free)
            .field_u64("phys_used", st.phys_total - st.phys_free)
            .field_u64("reclaimed_from_bootloader", crate::mm::reclaimed_bytes())
            .field_u64("heap_size", st.heap_size)
            .field_u64("heap_used", st.heap_used)
            .field_u64("page_tables", st.page_tables)
            .field_u64("huge_pages", st.huge_pages);
        j.key("slab_classes").begin_arr();
        for c in crate::mm::heap::slab_stats() {
            j.begin_obj()
                .field_u64("size", c.size as u64)
                .field_u64("slabs", c.slabs)
                .field_u64("in_use", c.in_use)
                .field_u64("capacity", c.capacity)
                .end_obj();
        }
        j.end_arr();
        j.key("buddy_free_blocks").begin_arr();
        for n in crate::mm::frame::free_blocks() {
            j.u64(n);
        }
        j.end_arr();
        j.key("regions").begin_arr();
        for e in limine::memmap() {
            j.begin_obj().field_hex("base", e.base).field_u64("length", e.length).field_str("kind", mem_kind_code(e.kind)).end_obj();
        }
        j.end_arr().end_obj();
    });
}

fn json_cpu(_: &str) {
    crate::json::print(&mut |j| {
        let mut buf = [0u8; 48];
        j.begin_obj()
            .field_str("arch", arch::NAME)
            .field_str("model", arch::cpu_model(&mut buf))
            .field_u64("cpus", crate::acpi::info().cpus as u64)
            .field_u64("online", arch::smp::online_count() as u64);
        j.key("cores").begin_arr();
        for (i, _) in arch::smp::cpus() {
            j.begin_obj().field_u64("cpu", i as u64);
            if let Some(c) = crate::cpu::info(i) {
                j.field_u64("hw_id", c.hw_id).field_u64("capacity", c.capacity as u64);
                for (k, v) in [
                    ("package_id", c.package_id),
                    ("core_id", c.core_id),
                    ("thread_id", c.thread_id),
                    ("l2_domain", c.l2_domain),
                    ("llc_domain", c.llc_domain),
                    ("numa_node", c.numa_node),
                ] {
                    j.key(k);
                    match v {
                        Some(n) => j.u64(n as u64),
                        None => j.null(),
                    };
                }
            }
            j.key("running");
            match crate::sched::current_on(i) {
                Some(name) => j.str(name),
                None => j.null(),
            };
            j.end_obj();
        }
        j.end_arr().end_obj();
    });
}

fn json_date(_: &str) {
    crate::json::print(&mut |j| {
        match arch::rtc() {
            Some(d) => {
                let iso = alloc::format!(
                    "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
                    d.year, d.month, d.day, d.hour, d.minute, d.second
                );
                j.begin_obj().field_str("utc", &iso).end_obj();
            }
            None => {
                j.begin_obj().key("utc").null().end_obj();
            }
        }
    });
}

fn json_uptime(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().field_u64("uptime_ms", crate::time::uptime_ms());
        #[cfg(target_arch = "x86_64")]
        if let Some((source, tsc, lapic)) = arch::timer_calibration() {
            j.field_str("timer_source", source)
                .field_u64("tsc_hz", tsc)
                .field_u64("lapic_div16_hz", lapic);
        }
        j.end_obj();
    });
}

fn json_locale(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().field_str("lang", i18n::lang().code()).field_str("keymap", arch::keymap().code()).field_str("timezone", "UTC").end_obj();
    });
}

/// `ls --json [path]`: `tfs-client` prints the object itself; the kernel
/// passes it on, or reports why there is none.
fn json_ls(args: &str) {
    // Started outside the capture, so nothing the server prints can mix in.
    let started = fs::start().and_then(|()| file_line("ls --json", args).ok_or(fs::Error::NoMemory));
    let mut result = None;
    let output = crate::syscall::capture_debug_write(|| result = Some(started.and_then(|line| fs::run(&line))));
    match result {
        Some(Ok(crate::process::ExitStatus::Exited(0))) if output.first() == Some(&b'{') => {
            print!("{}", alloc::string::String::from_utf8_lossy(&output));
        }
        _ => crate::json::print(&mut |j| {
            j.begin_obj().field_bool("ok", false).field_str("error", "file_service").end_obj();
        }),
    }
}

fn json_pools(_: &str) {
    crate::json::print(&mut |j| {
        use crate::mm::pool::{self, PoolKind};
        let (pools, n) = pool::list();
        j.begin_obj().key("pools").begin_arr();
        for p in pools[..n].iter().flatten() {
            let kind = match p.kind {
                PoolKind::System => "system",
                PoolKind::Framebuffer => "framebuffer",
            };
            j.begin_obj().field_str("kind", kind).field_hex("base", p.base).field_u64("size", p.size);
            j.key("flags").begin_arr();
            for name in pool_flag_names(p.flags) {
                j.str(name);
            }
            j.end_arr().end_obj();
        }
        j.end_arr().end_obj();
    });
}

fn json_security(_: &str) {
    crate::json::print(&mut |j| {
        use crate::arch::Protection;
        let sec = arch::security();
        let a = arch::paging::audit();
        let on = |p: Protection| p == Protection::On;
        j.begin_obj();
        j.key("wx")
            .begin_obj()
            .field_bool("ok", a.ok())
            .field_u64("mappings", a.mappings)
            .field_u64("exec_pages", a.exec_pages)
            .field_u64("virtual_violations", a.virtual_wx)
            .field_u64("physical_violations", a.physical_wx)
            .field_u64("jit_aliases", 0) // Legacy field: no kernel JIT exception.
            .end_obj();
        j.field_bool("nx", on(sec.nx))
            .field_bool("kernel_wp", on(sec.kernel_wp))
            .field_bool("smep", on(sec.smep))
            .field_bool("smap", on(sec.smap))
            .field_bool("umip", on(sec.umip))
            .field_bool("hw_random", sec.hw_random);
        j.key("kaslr");
        match limine::executable_address() {
            Some((_, v)) => j.begin_obj().field_bool("on", v != 0xffff_ffff_8000_0000).field_hex("kernel_base", v).end_obj(),
            None => j.null(),
        };
        j.field_bool("guard_pages", true).field_bool("zero_on_free", true);
        let acpi = crate::acpi::info();
        j.field_bool("iommu_present", acpi.has_table(b"DMAR") || acpi.has_table(b"IVRS"));
        j.key("mem_encryption_supported");
        match sec.mem_encryption {
            Some(name) => j.str(name),
            None => j.null(),
        };
        #[cfg(target_arch = "x86_64")]
        {
            use crate::arch::pci_dma::for_each_orphan;
            j.key("orphaned_dma").begin_arr();
            for_each_orphan(|(segment, bus, device, function), pages, reason| {
                j.begin_obj()
                    .field_u64("segment", u64::from(segment))
                    .field_u64("bus", u64::from(bus))
                    .field_u64("device", u64::from(device))
                    .field_u64("function", u64::from(function))
                    .field_u64("pages", pages)
                    .field_str("reason", reason.code())
                    .end_obj();
            });
            j.end_arr();
        }
        j.end_obj();
    });
}

fn json_acpi(_: &str) {
    crate::json::print(&mut |j| {
        let info = crate::acpi::info();
        j.begin_obj().key("tables").begin_arr();
        for name in info.table_names() {
            j.str(name);
        }
        j.end_arr().field_u64("cpus", info.cpus as u64);
        if info.ioapic_addr != 0 {
            j.field_hex("ioapic", info.ioapic_addr);
        } else {
            j.key("ioapic").null();
        }
        j.end_obj();
    });
}

fn json_selftest(_: &str) {
    crate::json::print(&mut |j| {
        j.begin_obj().key("tests").begin_arr();
        let (passed, total) = crate::selftest::run_all(&mut |test, ok| {
            j.begin_obj().field_str("id", test.id).field_bool("ok", ok).end_obj();
        });
        j.end_arr().field_u64("passed", passed as u64).field_u64("total", total as u64);
        j.field_bool("built_in", crate::selftest::BUILT_IN).end_obj();
    });
}

// ---- Trådar ----

/// Stable name of a personality (used in `--json` too; never translated).
fn personality_code(p: crate::process::Personality) -> &'static str {
    match p {
        crate::process::Personality::Native => "native",
        crate::process::Personality::Linux => "linux",
    }
}

fn cmd_ps(_: &str) {
    #[cfg(target_arch = "x86_64")]
    println!("{}: {} {}", t(Msg::DmaOrphan), crate::arch::pci_dma::orphan_pages(), t(Msg::DmaOrphanPages));
    let procs = crate::sched::processes();
    if !procs.is_empty() {
        cprint!(Color::Dim, "{:>4}  {:<12} {:<7} {:>7} {:>9}\n", "PID", t(Msg::PsName), "ABI", t(Msg::PsThreadCount), t(Msg::PsMemory));
        for p in &procs {
            println!("{:>4}  {:<12} {:<7} {:>7} {:>5} KiB", p.id, p.name(), personality_code(p.personality()), p.threads(), (p.space().pages() + p.space().table_pages()) * 4);
        }
        println!();
    }
    let threads = crate::sched::list();
    cprint!(Color::Dim, "{:>4} {:>4}  {:<12} {:<10} {:>4} {:>9} {:>7}\n", "ID", "PID", t(Msg::PsName), t(Msg::PsState), "CPU#", t(Msg::PsCpu), t(Msg::PsStack));
    for th in &threads {
        let ms = th.ticks * 1000 / crate::time::HZ;
        println!(
            "{:>4} {:>4}  {:<12} {:<10} {:>4} {:>6}.{:02} {:>3} KiB",
            th.id, th.pid, th.name, th.state.code(), th.cpu, ms / 1000, (ms % 1000) / 10, th.stack_kib
        );
    }
    cprint!(
        Color::Dim,
        "{} {}, {} {}, {} {}\n",
        procs.len(),
        t(Msg::PsProcesses),
        threads.len(),
        t(Msg::PsThreads),
        crate::sched::switches(),
        t(Msg::PsSwitches)
    );
}

fn json_ps(_: &str) {
    let procs = crate::sched::processes();
    let threads = crate::sched::list();
    crate::json::print(&mut |j| {
        j.begin_obj().key("processes").begin_arr();
        for p in &procs {
            j.begin_obj()
                .field_u64("pid", p.id)
                .field_str("name", p.name())
                .field_str("personality", personality_code(p.personality()))
                .field_u64("threads", p.threads() as u64)
                .field_u64("memory_kib", (p.space().pages() + p.space().table_pages()) * 4)
                .end_obj();
        }
        j.end_arr().key("threads").begin_arr();
        for th in &threads {
            j.begin_obj()
                .field_u64("id", th.id)
                .field_u64("pid", th.pid)
                .field_str("name", th.name)
                .field_str("state", th.state.code())
                .field_u64("cpu", th.cpu as u64)
                .field_u64("cpu_ms", th.ticks * 1000 / crate::time::HZ)
                .field_u64("stack_kib", th.stack_kib)
                .end_obj();
        }
        j.end_arr().field_u64("switches", crate::sched::switches());
        #[cfg(target_arch = "x86_64")]
        j.field_u64("orphaned_dma_pages", crate::arch::pci_dma::orphan_pages());
        j.end_obj();
    });
}

// ---- Capabilities ----

/// `cap list [pid]`: the processes to show, or `Err` with a message.
fn cap_processes(args: &str) -> Result<alloc::vec::Vec<alloc::sync::Arc<crate::process::Process>>, &'static str> {
    let mut words = args.split_whitespace();
    if words.next() != Some("list") {
        return Err("usage");
    }
    let procs = crate::sched::processes();
    match words.next() {
        None => Ok(procs),
        Some(w) => {
            let pid: u64 = w.parse().map_err(|_| "usage")?;
            if words.next().is_some() {
                return Err("usage");
            }
            let one: alloc::vec::Vec<_> = procs.into_iter().filter(|p| p.id == pid).collect();
            if one.is_empty() { Err("no_process") } else { Ok(one) }
        }
    }
}

/// Names of the set bits, comma-separated, or "-".
fn bit_names(bits: u32, names: &[(u32, &'static str)]) -> alloc::string::String {
    let mut s = alloc::string::String::new();
    for &(b, n) in names {
        if bits & b != 0 {
            if !s.is_empty() {
                s.push(',');
            }
            s.push_str(n);
        }
    }
    if s.is_empty() {
        s.push('-');
    }
    s
}

fn cmd_cap(args: &str) {
    let procs = match cap_processes(args) {
        Ok(p) => p,
        Err("no_process") => {
            cprint!(Color::Red, "{} {}\n", t(Msg::CapNoProcess), args.trim_start_matches("list").trim());
            return;
        }
        Err(_) => {
            println!("{} cap list [pid]", t(Msg::Usage));
            return;
        }
    };
    for p in &procs {
        let table = p.caps();
        cprint!(Color::Cyan, "PID {}  {}", p.id, p.name());
        cprint!(Color::Dim, "  {} {} {}\n", table.budget_used(), t(Msg::CapBudget), crate::cap::BUDGET);
        let Ok(list) = table.list() else {
            cprint!(Color::Red, "{}\n", t(Msg::CapListNoMemory));
            continue;
        };
        if list.is_empty() {
            cprint!(Color::Dim, "  {}\n", t(Msg::CapNone));
            continue;
        }
        cprint!(Color::Dim, "  {:<10} {:<13} {:>6}  {:<22} {:<18} {:>5}  {}\n", "HANDLE", t(Msg::CapKind), t(Msg::CapObject), t(Msg::CapRights), t(Msg::CapFlags), t(Msg::CapDepth), t(Msg::CapOrigin));
        for l in &list {
            match l.cap {
                None => cprint!(Color::Yellow, "  {:<#10x} {}\n", l.handle, t(Msg::CapRevoked)),
                Some(c) => {
                    print!(
                        "  {:<#10x} {:<13} {:>6}  {:<22} {:<18} {:>5}  ",
                        l.handle,
                        c.kind.code(),
                        c.object,
                        bit_names(c.rights, &crate::cap::RIGHT_NAMES),
                        bit_names(c.flags, &crate::cap::FLAG_NAMES),
                        c.depth
                    );
                    if c.origin == 0 { println!("{}", t(Msg::CapKernel)) } else { println!("PID {}", c.origin) }
                }
            }
        }
    }
    if procs.is_empty() {
        cprint!(Color::Dim, "{}\n", t(Msg::CapNone));
    }
}

fn json_cap(args: &str) {
    let procs = cap_processes(args);
    crate::json::print(&mut |j| {
        let procs = match &procs {
            Ok(p) => p,
            Err(e) => {
                j.begin_obj().field_bool("ok", false).field_str("error", e).end_obj();
                return;
            }
        };
        j.begin_obj().field_bool("ok", true).key("processes").begin_arr();
        for p in procs {
            let table = p.caps();
            j.begin_obj()
                .field_u64("pid", p.id)
                .field_str("name", p.name())
                .field_u64("budget_used", table.budget_used() as u64)
                .field_u64("budget_max", crate::cap::BUDGET as u64);
            match table.list() {
                Err(_) => {
                    j.field_str("error", "no_memory");
                }
                Ok(list) => {
                    j.key("caps").begin_arr();
                    for l in &list {
                        j.begin_obj().field_u64("handle", l.handle as u64).field_bool("revoked", l.cap.is_none());
                        if let Some(c) = l.cap {
                            j.field_str("kind", c.kind.code()).field_u64("object", c.object).key("rights").begin_arr();
                            for (b, n) in crate::cap::RIGHT_NAMES {
                                if c.rights & b != 0 {
                                    j.str(n);
                                }
                            }
                            j.end_arr().key("flags").begin_arr();
                            for (b, n) in crate::cap::FLAG_NAMES {
                                if c.flags & b != 0 {
                                    j.str(n);
                                }
                            }
                            // 0 = created by the kernel.
                            j.end_arr().field_u64("depth", c.depth as u64).field_u64("origin_pid", c.origin);
                        }
                        j.end_obj();
                    }
                    j.end_arr();
                }
            }
            j.end_obj();
        }
        j.end_arr().end_obj();
    });
}

// ---- Programs ----

fn list_programs() {
    use crate::programs::Target;
    cprint!(Color::Dim, "{}:\n", t(Msg::RunPrograms));
    for p in crate::programs::all() {
        let help = match p {
            Target::Builtin(b) => b.help,
            Target::Module(_) => Msg::ProgModule,
        };
        println!("  {:<10} {}", p.name(), t(help));
    }
}

/// Split `<program> [arguments]`.
fn program_and_args(args: &str) -> (&str, &str) {
    match args.split_once(' ') {
        Some((name, rest)) => (name, rest.trim()),
        None => (args, ""),
    }
}

/// `run <program> [arguments]`: start a program as a new process and return
/// at once. A program from a boot module gets the arguments in its startup
/// block; built-in ones ignore them. Its output (`debug_write`) appears on
/// the console as it runs; `ps` shows it while it lives.
fn cmd_run(args: &str) {
    if args.is_empty() {
        println!("{} run {}", t(Msg::Usage), t(Msg::ArgProgram));
        list_programs();
        return;
    }
    let (name, rest) = program_and_args(args);
    let Some(program) = crate::programs::find_any(name) else {
        cprint!(Color::Red, "{}: {}\n", t(Msg::RunUnknown), name);
        list_programs();
        return;
    };
    match crate::programs::start_any(program, rest) {
        Ok(p) => println!("{} {} ({})", t(Msg::RunStarted), p.id, program.name()),
        Err(e) => run_failed(&e),
    }
}

/// `display <program> [args]`: start a program from a boot module with the
/// screen (`display` in its startup block). The console stops drawing
/// until the program ends; the shell keeps reading the keyboard.
#[cfg(target_arch = "x86_64")]
fn cmd_driver(args: &str) {
    fn address(s: &str) -> Option<(u16, u8, u8, u8)> {
        let (segment, rest) = s.split_once(':')?;
        let (bus, rest) = rest.split_once(':')?;
        let (device, function) = rest.split_once('.')?;
        Some((u16::from_str_radix(segment, 16).ok()?, u8::from_str_radix(bus, 16).ok()?,
            u8::from_str_radix(device, 16).ok()?, u8::from_str_radix(function, 16).ok()?))
    }

    let mut args = args.split_whitespace();
    let (Some(bdf), Some(module), None) = (args.next(), args.next(), args.next()) else {
        println!("Usage: driver <segment:bus:device.function> <module> | revoke <segment:bus:device.function>");
        return;
    };
    if bdf == "revoke" {
        match address(module) {
            Some(bdf) if crate::arch::pci::revoke_assignment(bdf) => println!("PCI device revoked"),
            Some(_) => println!("No active PCI assignment"),
            None => println!("Invalid PCI address"),
        }
        return;
    }
    let Some(bdf) = address(bdf) else {
        println!("Invalid PCI address");
        return;
    };
    let Some(target) = crate::programs::find_any(module) else {
        println!("Unknown module: {}", module);
        return;
    };
    match crate::programs::start_pci_driver(target, bdf) {
        Ok(p) => println!("Started process {} ({})", p.id, p.name()),
        Err(error) => run_failed(&error),
    }
}

fn cmd_display(args: &str) {
    let (name, rest) = program_and_args(args);
    let Some(program) = crate::programs::find_any(name).filter(|_| !name.is_empty()) else {
        println!("{} display {}", t(Msg::Usage), t(Msg::ArgProgram));
        list_programs();
        return;
    };
    match crate::programs::start_display(program, rest) {
        Ok(p) => println!("{} {} ({})", t(Msg::RunStarted), p.id, program.name()),
        Err(e) => run_failed(&e),
    }
}

/// `session <compositor> <client>...`: the compositor gets the screen, the
/// input and one endpoint per client (`client1`...); each client gets its
/// endpoint as `gui`. At most `SESSION_MAX_CLIENTS` clients.
fn cmd_session(args: &str) {
    let mut names = args.split_whitespace().peekable();
    let managed = names.peek() == Some(&"--desktop");
    if managed {
        names.next();
    }
    let Some(comp) = names.next() else {
        println!("{} session {}", t(Msg::Usage), t(Msg::ArgSession));
        list_programs();
        return;
    };
    let mut clients = alloc::vec::Vec::new();
    for n in names {
        let Some(c) = crate::programs::find_any(n) else {
            cprint!(Color::Red, "{}: {}\n", t(Msg::RunUnknown), n);
            return;
        };
        clients.push(c);
    }
    let Some(c) = crate::programs::find_any(comp) else {
        cprint!(Color::Red, "{}: {}\n", t(Msg::RunUnknown), comp);
        return;
    };
    match crate::programs::start_session(c, &clients, managed) {
        Ok((p, cs)) => {
            println!("{} {} ({})", t(Msg::RunStarted), p.id, comp);
            for q in cs {
                println!("{} {} ({})", t(Msg::RunStarted), q.id, q.name());
            }
        }
        Err(e) => run_failed(&e),
    }
}

/// `pair <service> <server> <client>`: start two programs from boot modules
/// that share a new endpoint, named `<service>` in both startup blocks (the
/// server may receive on it, the client may send and pass capabilities).
/// Until there is an init process, this is how two programs get connected.
fn cmd_pair(args: &str) {
    let mut words = args.split_whitespace();
    let (Some(service), Some(server), Some(client), None) = (words.next(), words.next(), words.next(), words.next()) else {
        println!("{} pair {}", t(Msg::Usage), t(Msg::ArgPair));
        list_programs();
        return;
    };
    let (Some(s), Some(c)) = (crate::programs::find_any(server), crate::programs::find_any(client)) else {
        cprint!(Color::Red, "{}\n", t(Msg::RunUnknown));
        list_programs();
        return;
    };
    match crate::programs::start_pair(service, s, c) {
        Ok((s, c)) => {
            println!("{} {} ({})", t(Msg::RunStarted), s.id, server);
            println!("{} {} ({})", t(Msg::RunStarted), c.id, client);
        }
        Err(e) => run_failed(&e),
    }
}

/// A loader error by its stable code (`elf bad_magic`, ...), others as
/// their debug form.
fn run_failed(e: &crate::programs::StartError) {
    match e {
        crate::programs::StartError::Elf(e) => cprint!(Color::Red, "{}: elf {}\n", t(Msg::RunFailed), e.code()),
        e => cprint!(Color::Red, "{}: {:?}\n", t(Msg::RunFailed), e),
    }
}

/// How long `run --json` waits for the program to end.
const RUN_JSON_WAIT_MS: u64 = 10_000;

/// `run <program> --json`: start the program, wait for it to end (at most
/// `RUN_JSON_WAIT_MS`) and return its status and its output as one object,
/// so a script gets the result instead of text mixed into the console.
fn json_run(args: &str) {
    let (name, rest) = program_and_args(args);
    let Some(program) = crate::programs::find_any(name) else {
        crate::json::print(&mut |j| {
            j.begin_obj().field_bool("ok", false).field_str("error", "unknown_program").key("programs").begin_arr();
            for p in crate::programs::all() {
                j.str(p.name());
            }
            j.end_arr().end_obj();
        });
        return;
    };
    let mut started = None;
    let output = crate::syscall::capture_debug_write(|| {
        started = Some(crate::programs::start_any(program, rest).map(|p| {
            let status = p.wait(RUN_JSON_WAIT_MS);
            (p.id, status)
        }));
    });
    let output = alloc::string::String::from_utf8_lossy(&output);
    crate::json::print(&mut |j| {
        j.begin_obj();
        match &started {
            Some(Ok((pid, status))) => {
                j.field_bool("ok", true).field_u64("pid", *pid).field_str("program", program.name());
                match status {
                    None => j.field_str("status", "running"),
                    Some(crate::process::ExitStatus::Exited(c)) => j.field_str("status", "exited").field_u64("code", *c as u64),
                    Some(crate::process::ExitStatus::Faulted(v)) => j.field_str("status", "faulted").field_u64("vector", *v as u64),
                    Some(crate::process::ExitStatus::BadReturnAddress) => j.field_str("status", "bad_return_address"),
                    Some(crate::process::ExitStatus::Killed) => j.field_str("status", "killed"),
                };
                j.field_str("output", &output);
            }
            _ => {
                j.field_bool("ok", false).field_str("error", "spawn_failed");
            }
        }
        j.end_obj();
    });
}
