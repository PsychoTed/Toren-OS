//! Skalet: en radredigerare och en tabell med kommandon.
//!
//! Kommandona finns med både DOS- och Linux-namn (t.ex. `dir`/`ls`,
//! `cls`/`clear`, `type`/`cat`), så att man känner igen sig oavsett bakgrund.

use crate::arch::{self, Key, Keymap};
use crate::console::{CONSOLE, Color};
use crate::i18n::{self, Lang, Msg, t};
use crate::{OS_NAME, OS_VERSION, cprint, fs, limine, print, println};

const LINE_MAX: usize = 200;
const HISTORY: usize = 16;
const PROMPT: &str = "disruption:/> ";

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
}

// Kommandonamnen översätts aldrig, bara hjälptexterna.
static COMMANDS: &[Command] = &[
    Command { names: &["help", "?", "man"], usage: Usage::None, help: Msg::HelpHelp, run: cmd_help },
    Command { names: &["clear", "cls"], usage: Usage::None, help: Msg::HelpClear, run: cmd_clear },
    Command { names: &["echo"], usage: Usage::Arg(Msg::ArgText), help: Msg::HelpEcho, run: cmd_echo },
    Command { names: &["ls", "dir"], usage: Usage::None, help: Msg::HelpLs, run: cmd_ls },
    Command { names: &["cat", "type"], usage: Usage::Arg(Msg::ArgFile), help: Msg::HelpCat, run: cmd_cat },
    Command { names: &["ver", "uname"], usage: Usage::Lit("[-a]"), help: Msg::HelpVer, run: cmd_ver },
    Command { names: &["mem", "free"], usage: Usage::Lit("[-v]"), help: Msg::HelpMem, run: cmd_mem },
    Command { names: &["cpu", "lscpu"], usage: Usage::None, help: Msg::HelpCpu, run: cmd_cpu },
    Command { names: &["date", "time"], usage: Usage::None, help: Msg::HelpDate, run: cmd_date },
    Command { names: &["whoami"], usage: Usage::None, help: Msg::HelpWhoami, run: cmd_whoami },
    Command { names: &["history"], usage: Usage::None, help: Msg::HelpHistory, run: cmd_history },
    Command { names: &["lang"], usage: Usage::Lit("[en|sv]"), help: Msg::HelpLang, run: cmd_lang },
    Command { names: &["keymap", "loadkeys", "keyb"], usage: Usage::Lit("[se|us]"), help: Msg::HelpKeymap, run: cmd_keymap },
    Command { names: &["locale"], usage: Usage::None, help: Msg::HelpLocale, run: cmd_locale },
    Command { names: &["reboot"], usage: Usage::None, help: Msg::HelpReboot, run: cmd_reboot },
    Command { names: &["shutdown", "poweroff", "halt"], usage: Usage::None, help: Msg::HelpShutdown, run: cmd_shutdown },
    Command { names: &["crash"], usage: Usage::None, help: Msg::HelpCrash, run: cmd_crash },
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

fn read_line() -> Line {
    let mut line = Line::EMPTY;
    let mut hist_pos = HIST.lock().count;
    loop {
        let Some(key) = arch::poll_input() else {
            arch::cpu_relax();
            continue;
        };
        match key {
            Key::Enter => {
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

fn execute(input: &str) {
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
    match COMMANDS.iter().find(|c| c.names.contains(&name)) {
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
        println!("{}", t(cmd.help));
    }
    cprint!(Color::Dim, "{}\n", t(Msg::HelpFooter));
}

fn cmd_clear(_: &str) {
    CONSOLE.lock().clear();
}

fn cmd_echo(args: &str) {
    println!("{}", args);
}

fn cmd_ls(_: &str) {
    let mut total = 0;
    for f in fs::FILES {
        println!("{:>8}  {}", f.data.len(), f.name);
        total += f.data.len();
    }
    cprint!(Color::Dim, "{} {}, {} {}\n", fs::FILES.len(), t(Msg::FilesWord), total, t(Msg::BytesWord));
}

fn cmd_cat(args: &str) {
    if args.is_empty() {
        println!("{} cat {}", t(Msg::Usage), t(Msg::ArgFile));
        return;
    }
    for name in args.split_whitespace() {
        match fs::find(name) {
            Some(f) => print!("{}", f.data),
            None => cprint!(Color::Red, "{} {}\n", t(Msg::NoSuchFile), name),
        }
    }
}

fn cmd_ver(args: &str) {
    if args == "-a" {
        println!("{} {} {} {}", OS_NAME, OS_VERSION, arch::NAME, t(Msg::UnameNote));
        return;
    }
    cprint!(Color::Bright, "{} {} {}", OS_NAME, t(Msg::Version), OS_VERSION);
    println!("  [{}]", arch::NAME);
    if let Some(bl) = limine::BOOTLOADER_INFO.response() {
        println!("{} {} {}", t(Msg::Bootloader), bl.name(), bl.version());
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
    let Some(map) = limine::MEMMAP.response() else {
        println!("{}", t(Msg::NoMemmap));
        return;
    };
    let (mut usable, mut reclaim, mut kernel, mut regions) = (0u64, 0u64, 0u64, 0);
    for e in map.entries() {
        regions += 1;
        match e.kind {
            limine::MEMMAP_USABLE => usable += e.length,
            limine::MEMMAP_BOOTLOADER_RECLAIMABLE => reclaim += e.length,
            limine::MEMMAP_EXECUTABLE_AND_MODULES => kernel += e.length,
            _ => {}
        }
        if args == "-v" {
            println!(
                "{:#014x} - {:#014x}  {:>9} KiB  {}",
                e.base, e.base + e.length, e.length / 1024, t(mem_kind(e.kind))
            );
        }
    }
    let mib = |b: u64| b / (1024 * 1024);
    label(t(Msg::MemFree), 20);
    println!("{:>6} MiB", mib(usable));
    label(t(Msg::MemReclaim), 20);
    println!("{:>6} MiB  {}", mib(reclaim), t(Msg::MemReclaimNote));
    label(t(Msg::MemKernel), 20);
    println!("{:>6} KiB", kernel / 1024);
    cprint!(Color::Dim, "{} {}\n", regions, t(Msg::MemRegions));
    if let Some(h) = limine::HHDM.response() {
        cprint!(Color::Dim, "{} {:#x}\n", t(Msg::MemHhdm), h.offset);
    }
}

fn cmd_cpu(_: &str) {
    let mut buf = [0u8; 48];
    label(t(Msg::Architecture), 14);
    println!("{}", arch::NAME);
    label(t(Msg::Processor), 14);
    println!("{}", arch::cpu_model(&mut buf));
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
    arch::reboot();
}

fn cmd_shutdown(_: &str) {
    cprint!(Color::Yellow, "{}\n", t(Msg::ShuttingDown));
    arch::poweroff();
}

fn cmd_crash(_: &str) {
    cprint!(Color::Yellow, "{}\n", t(Msg::CrashWarn));
    arch::trigger_exception();
}
