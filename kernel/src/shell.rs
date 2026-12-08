//! Skalet: en radredigerare och en tabell med kommandon.
//!
//! Kommandona finns med både DOS- och Linux-namn (t.ex. `dir`/`ls`,
//! `cls`/`clear`, `type`/`cat`), så att man känner igen sig oavsett bakgrund.

use crate::arch::{self, Key, Keymap};
use crate::console::{CONSOLE, Color};
use crate::{OS_NAME, OS_VERSION, cprint, fs, limine, print, println};

const LINE_MAX: usize = 200;
const HISTORY: usize = 16;
const PROMPT: &str = "disruption:/> ";

struct Command {
    names: &'static [&'static str],
    usage: &'static str,
    help: &'static str,
    run: fn(&str),
}

static COMMANDS: &[Command] = &[
    Command { names: &["help", "?", "man"], usage: "", help: "Visar den här listan", run: cmd_help },
    Command { names: &["clear", "cls"], usage: "", help: "Rensar skärmen (även Ctrl+L)", run: cmd_clear },
    Command { names: &["echo"], usage: "<text>", help: "Skriver ut text", run: cmd_echo },
    Command { names: &["ls", "dir"], usage: "", help: "Listar filer", run: cmd_ls },
    Command { names: &["cat", "type"], usage: "<fil>", help: "Visar innehållet i en fil", run: cmd_cat },
    Command { names: &["ver", "uname"], usage: "[-a]", help: "Visar systemversion", run: cmd_ver },
    Command { names: &["mem", "free"], usage: "[-v]", help: "Visar minne (-v: alla regioner)", run: cmd_mem },
    Command { names: &["cpu", "lscpu"], usage: "", help: "Visar processor", run: cmd_cpu },
    Command { names: &["date", "time"], usage: "", help: "Visar datum och tid (RTC, UTC)", run: cmd_date },
    Command { names: &["whoami"], usage: "", help: "Vem är du?", run: cmd_whoami },
    Command { names: &["history"], usage: "", help: "Visar tidigare kommandon (piltangenter bläddrar)", run: cmd_history },
    Command { names: &["keymap", "loadkeys"], usage: "<se|us>", help: "Byter tangentbordslayout", run: cmd_keymap },
    Command { names: &["reboot"], usage: "", help: "Startar om datorn", run: cmd_reboot },
    Command { names: &["shutdown", "poweroff", "halt"], usage: "", help: "Stänger av datorn", run: cmd_shutdown },
    Command { names: &["crash"], usage: "", help: "Utlöser ett CPU-undantag (test av felskärmen)", run: cmd_crash },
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
            cprint!(Color::Red, "Okänt kommando: {}", name);
            println!("  (skriv 'help')");
        }
    }
}

// ---- Kommandon ----

fn cmd_help(_: &str) {
    cprint!(Color::Bright, "Kommandon");
    cprint!(Color::Dim, "  (DOS- och Linux-namn fungerar båda)\n");
    for cmd in COMMANDS {
        let mut width = 0;
        for (i, name) in cmd.names.iter().enumerate() {
            if i > 0 {
                cprint!(Color::Dim, "/");
                width += 1;
            }
            cprint!(Color::Cyan, "{}", name);
            width += name.len();
        }
        if !cmd.usage.is_empty() {
            print!(" {}", cmd.usage);
            width += cmd.usage.len() + 1;
        }
        for _ in width..30 {
            print!(" ");
        }
        println!("{}", cmd.help);
    }
    cprint!(Color::Dim, "Tab kompletterar, pil upp/ned bläddrar i historiken, Ctrl+C avbryter raden.\n");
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
    cprint!(Color::Dim, "{} fil(er), {} byte\n", fs::FILES.len(), total);
}

fn cmd_cat(args: &str) {
    if args.is_empty() {
        println!("Användning: cat <fil>");
        return;
    }
    for name in args.split_whitespace() {
        match fs::find(name) {
            Some(f) => print!("{}", f.data),
            None => cprint!(Color::Red, "Filen finns inte: {}\n", name),
        }
    }
}

fn cmd_ver(args: &str) {
    if args == "-a" {
        println!("{} {} {} (Rust, egen kärna)", OS_NAME, OS_VERSION, arch::NAME);
        return;
    }
    cprint!(Color::Bright, "{} version {}", OS_NAME, OS_VERSION);
    println!("  [{}]", arch::NAME);
    if let Some(bl) = limine::BOOTLOADER_INFO.response() {
        println!("Bootladdare: {} {}", bl.name(), bl.version());
    }
    let c = CONSOLE.lock();
    let (cols, rows) = c.size();
    let res = c.resolution();
    drop(c);
    match res {
        Some((w, h)) => println!("Skärm: {}x{} pixlar, {}x{} tecken", w, h, cols, rows),
        None => println!("Skärm: ingen (endast seriell konsol)"),
    }
}

fn mem_kind(kind: u64) -> &'static str {
    match kind {
        0 => "ledigt",
        1 => "reserverat",
        2 => "ACPI (återvinningsbart)",
        3 => "ACPI NVS",
        4 => "trasigt",
        5 => "bootladdare (återvinningsbart)",
        6 => "kärna och moduler",
        7 => "bildbuffert",
        _ => "okänt",
    }
}

fn cmd_mem(args: &str) {
    let Some(map) = limine::MEMMAP.response() else {
        println!("Ingen minneskarta från bootladdaren.");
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
            println!("{:#014x} - {:#014x}  {:>9} KiB  {}", e.base, e.base + e.length, e.length / 1024, mem_kind(e.kind));
        }
    }
    let mib = |b: u64| b / (1024 * 1024);
    println!("Ledigt RAM:           {:>6} MiB", mib(usable));
    println!("Återvinningsbart:     {:>6} MiB  (bootladdarens, kan återtas senare)", mib(reclaim));
    println!("Kärnan själv:         {:>6} KiB", kernel / 1024);
    cprint!(Color::Dim, "{} regioner i minneskartan ('mem -v' visar alla)\n", regions);
    if let Some(h) = limine::HHDM.response() {
        cprint!(Color::Dim, "Fysiskt minne är speglat från {:#x}\n", h.offset);
    }
}

fn cmd_cpu(_: &str) {
    let mut buf = [0u8; 48];
    println!("Arkitektur: {}", arch::NAME);
    println!("Processor:  {}", arch::cpu_model(&mut buf));
}

fn cmd_date(_: &str) {
    match arch::rtc() {
        Some(t) => println!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        ),
        None => println!("Ingen realtidsklocka på den här plattformen ännu."),
    }
}

fn cmd_whoami(_: &str) {
    println!("root");
    cprint!(Color::Dim, "(det finns inga andra användare än. Du äger allt här – precis som det ska vara.)\n");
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

fn cmd_keymap(args: &str) {
    match args {
        "se" | "sv" => {
            arch::set_keymap(Keymap::Se);
            println!("Tangentbord: svenskt (åäö)");
        }
        "us" | "en" => {
            arch::set_keymap(Keymap::Us);
            println!("Tangentbord: amerikanskt");
        }
        _ => println!("Användning: keymap <se|us>"),
    }
}

fn cmd_reboot(_: &str) {
    cprint!(Color::Yellow, "Startar om...\n");
    arch::reboot();
}

fn cmd_shutdown(_: &str) {
    cprint!(Color::Yellow, "Stänger av. Hej då!\n");
    arch::poweroff();
}

fn cmd_crash(_: &str) {
    cprint!(Color::Yellow, "Du bad om det...\n");
    arch::trigger_exception();
}
