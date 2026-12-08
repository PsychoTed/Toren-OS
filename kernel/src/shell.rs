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
    Command { names: &["uptime"], usage: Usage::None, help: Msg::HelpUptime, run: cmd_uptime },
    Command { names: &["sleep"], usage: Usage::Arg(Msg::ArgSeconds), help: Msg::HelpSleep, run: cmd_sleep },
    Command { names: &["pools"], usage: Usage::None, help: Msg::HelpPools, run: cmd_pools },
    Command { names: &["security", "sec"], usage: Usage::None, help: Msg::HelpSecurity, run: cmd_security },
    Command { names: &["acpi"], usage: Usage::None, help: Msg::HelpAcpi, run: cmd_acpi },
    Command { names: &["selftest"], usage: Usage::None, help: Msg::HelpSelftest, run: cmd_selftest },
    Command { names: &["crash"], usage: Usage::Lit("[ud|wx|hhdm|nx|null|stack]"), help: Msg::HelpCrash, run: cmd_crash },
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
            arch::wait_for_interrupt(); // sov tills en tangent eller timern väcker oss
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
    let Some(map) = limine::MEMMAP.response() else {
        println!("{}", t(Msg::NoMemmap));
        return;
    };
    let mut regions = 0;
    for e in map.entries() {
        regions += 1;
        println!(
            "{:#014x} - {:#014x}  {:>9} KiB  {}",
            e.base, e.base + e.length, e.length / 1024, t(mem_kind(e.kind))
        );
    }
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

fn cmd_uptime(_: &str) {
    let s = crate::time::uptime_ms() / 1000;
    println!("{} {} h {} min {} s", t(Msg::Uptime), s / 3600, (s / 60) % 60, s % 60);
}

fn cmd_sleep(args: &str) {
    match args.parse::<u64>() {
        Ok(n) => crate::time::sleep_ms(n * 1000),
        Err(_) => println!("{} sleep {}", t(Msg::Usage), t(Msg::ArgSeconds)),
    }
}

fn pool_flag_names(flags: u32) -> alloc::string::String {
    use crate::mm::pool::*;
    let names = [
        (CPU_VISIBLE, "cpu-visible"),
        (DEVICE_LOCAL, "device-local"),
        (CONTIGUOUS, "contiguous"),
        (COHERENT, "coherent"),
        (CACHEABLE, "cacheable"),
        (WRITE_COMBINING, "write-combining"),
    ];
    let mut out = alloc::string::String::new();
    for (bit, name) in names {
        if flags & bit != 0 {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(name);
        }
    }
    out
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
        cprint!(Color::Dim, "{}\n", pool_flag_names(p.flags));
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
        "{} ({} {}, {} {}, {} {})",
        if a.physical_wx == 0 { t(Msg::SecOn) } else { t(Msg::Violated) },
        a.exec_pages,
        t(Msg::SecExecPages),
        a.physical_wx,
        t(Msg::SecViolations),
        a.jit_aliases,
        t(Msg::SecJitAliases)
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
    if let Some(exe) = limine::EXECUTABLE_ADDRESS.response() {
        let kaslr = exe.virtual_base != 0xffff_ffff_8000_0000;
        detail = alloc::format!(
            "{} ({} {:#x})",
            if kaslr { t(Msg::SecOn) } else { t(Msg::SecOff) },
            t(Msg::SecKernelAt),
            exe.virtual_base
        );
        status_line(t(Msg::SecKaslr), kaslr, &detail);
    }
    status_line(t(Msg::SecGuard), true, t(Msg::SecOn));
    status_line(t(Msg::SecZero), true, t(Msg::SecOn));
    status_line(t(Msg::SecRandom), sec.hw_random, if sec.hw_random { t(Msg::SecOn) } else { t(Msg::SecRandomWeak) });
    let acpi = crate::acpi::info();
    let iommu = acpi.has_table(b"DMAR") || acpi.has_table(b"IVRS");
    status_line(t(Msg::SecIommu), iommu, if iommu { t(Msg::SecIommuFound) } else { t(Msg::SecIommuNone) });
    match sec.mem_encryption {
        Some(name) => {
            detail = alloc::format!("{}: {}", name, t(Msg::SecMemEncSupported));
            status_line(t(Msg::SecMemEnc), false, &detail);
        }
        None => status_line(t(Msg::SecMemEnc), false, t(Msg::SecMemEncNone)),
    }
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
}

fn check(name: Msg, ok: bool, passed: &mut u32, total: &mut u32) {
    *total += 1;
    label(t(name), 56);
    if ok {
        *passed += 1;
        cprint!(Color::Green, "{}\n", t(Msg::Pass));
    } else {
        cprint!(Color::Red, "{}\n", t(Msg::Fail));
    }
}

fn test_frames() -> bool {
    use crate::mm::{PAGE_SIZE, frame, phys_to_virt};
    let (_, free_before) = frame::stats();
    let Some(p) = frame::alloc_order(3) else { return false };
    let bytes = |p: u64| unsafe { core::slice::from_raw_parts_mut(phys_to_virt(p), (PAGE_SIZE * 8) as usize) };
    let zeroed = bytes(p).iter().all(|&b| b == 0);
    bytes(p).fill(0xAB);
    frame::free_order(p, 3);
    let Some(q) = frame::alloc_order(3) else { return false };
    let zeroed_again = bytes(q).iter().all(|&b| b == 0);
    frame::free_order(q, 3);
    let (_, free_after) = frame::stats();
    zeroed && zeroed_again && free_before == free_after
}

fn test_heap() -> bool {
    use alloc::boxed::Box;
    use alloc::string::String;
    use alloc::vec::Vec;
    let (size_before, _) = crate::mm::heap::stats();
    let v: Vec<u64> = (0..300_000u64).collect(); // ~2.4 MB: tvingar heapen att växa
    let sum_ok = v.iter().sum::<u64>() == 300_000 * 299_999 / 2;
    let (size_after, _) = crate::mm::heap::stats();
    drop(v);
    let s = alloc::format!("{}-{}", "hej", 42);
    let mut text = String::from("Disruption");
    text.push_str(" OS");
    // Nollställning vid free: läs (med flit) minnet efter att det frigjorts.
    // De första 16 byten används av allokatorn själv för sin fria lista.
    let b = Box::new([0xAAu8; 64]);
    let raw = Box::into_raw(b) as *const u8;
    unsafe { drop(Box::from_raw(raw as *mut [u8; 64])) };
    let wiped = (16..64).all(|i| unsafe { core::ptr::read_volatile(raw.add(i)) } == 0);
    sum_ok && size_after > size_before && s == "hej-42" && text == "Disruption OS" && wiped
}

fn test_jit() -> bool {
    let Some(block) = crate::mm::jit::alloc(1) else { return false };
    // x86_64: mov eax, 42 ; ret
    #[cfg(target_arch = "x86_64")]
    let code: &[u8] = &[0xB8, 42, 0, 0, 0, 0xC3];
    #[cfg(not(target_arch = "x86_64"))]
    let code: &[u8] = &[];
    block.write(0, code);
    let rights_ok = arch::paging::page_rights(block.rw as u64) == Some((true, false))
        && arch::paging::page_rights(block.rx as u64) == Some((false, true));
    let f: extern "C" fn() -> u32 = unsafe { core::mem::transmute(block.rx) };
    let ran = f() == 42;
    crate::mm::jit::free(block);
    rights_ok && ran
}

/// Kärnkodens fysiska sidor får inte vara skrivbara via HHDM (fysisk W^X).
fn test_hhdm_readonly() -> bool {
    let code = test_hhdm_readonly as *const () as u64;
    let Some((phys, _)) = arch::paging::translate(code) else { return false };
    let alias = crate::mm::phys_to_virt(phys) as u64;
    matches!(arch::paging::page_rights(alias), Some((false, false)) | None)
}

/// Granskningen ska upptäcka en avsiktlig dubbelmappning, och den ska vara
/// borta när JIT-blocket frigjorts.
fn test_alias_detection() -> bool {
    let Some(block) = crate::mm::jit::alloc(1) else { return false };
    let during = arch::paging::audit();
    crate::mm::jit::free(block);
    let after = arch::paging::audit();
    during.jit_aliases > 0 && during.physical_wx == 0 && after.jit_aliases == 0 && after.ok()
}

fn test_refuse() -> bool {
    use crate::mm::{MapError, MapFlags, frame, slot_base};
    let Some(p) = frame::alloc() else { return false };
    let wx = MapFlags { write: true, exec: true, ..MapFlags::READ };
    let r = arch::paging::map(slot_base(crate::mm::SLOT_JIT_RW) - 0x1000, p, 4096, wx);
    frame::free(p);
    matches!(r, Err(MapError::WriteAndExecute))
}

static TEST_DATA: crate::sync::Mutex<u32> = crate::sync::Mutex::new(7);
static TEST_CONST: [u8; 4] = *b"W^X!";

fn test_sections() -> bool {
    let code = test_sections as *const () as u64;
    let rodata = TEST_CONST.as_ptr() as u64;
    let data = &TEST_DATA as *const _ as u64;
    arch::paging::page_rights(code) == Some((false, true))
        && arch::paging::page_rights(rodata) == Some((false, false))
        && arch::paging::page_rights(data) == Some((true, false))
}

fn test_guard() -> bool {
    let heap_guard = crate::mm::heap::base() - crate::mm::PAGE_SIZE;
    let stack_guard = crate::mm::stack::first_guard();
    arch::paging::translate(heap_guard).is_none()
        && crate::mm::heap::is_guard(heap_guard)
        && stack_guard.map(|g| arch::paging::translate(g).is_none()).unwrap_or(false)
}

fn test_timer() -> bool {
    let t0 = crate::time::ticks();
    crate::time::sleep_ms(50);
    crate::time::ticks() > t0
}

fn cmd_selftest(_: &str) {
    let (mut passed, mut total) = (0, 0);
    check(Msg::TestFrames, test_frames(), &mut passed, &mut total);
    check(Msg::TestHeap, test_heap(), &mut passed, &mut total);
    check(Msg::TestJit, test_jit(), &mut passed, &mut total);
    check(Msg::TestRefuse, test_refuse(), &mut passed, &mut total);
    check(Msg::TestSections, test_sections(), &mut passed, &mut total);
    check(Msg::TestWx, arch::paging::audit().ok(), &mut passed, &mut total);
    check(Msg::TestHhdm, test_hhdm_readonly(), &mut passed, &mut total);
    check(Msg::TestAlias, test_alias_detection(), &mut passed, &mut total);
    check(Msg::TestGuard, test_guard(), &mut passed, &mut total);
    check(Msg::TestTimer, test_timer(), &mut passed, &mut total);
    let color = if passed == total { Color::Green } else { Color::Red };
    cprint!(color, "{}/{} {}\n", passed, total, t(Msg::TestSummary));
}

#[allow(unconditional_recursion)]
fn recurse(depth: u64) -> u64 {
    let buf = core::hint::black_box([depth; 64]);
    recurse(depth + 1) + buf[0]
}

fn cmd_crash(args: &str) {
    cprint!(Color::Yellow, "{}\n", t(Msg::CrashWarn));
    match args {
        // Skriv till kärnans egen kod: stoppas av W^X (koden är skrivskyddad).
        "wx" => unsafe { core::ptr::write_volatile(cmd_crash as *const () as *mut u8, 0xC3) },
        // Skriv till kärnkoden via HHDM-aliaset (samma fysiska minne, annan
        // adress): stoppas av fysisk W^X, aliaset är skrivskyddat.
        "hhdm" => {
            let code = cmd_crash as *const () as u64;
            if let Some((phys, _)) = arch::paging::translate(code) {
                cprint!(Color::Dim, "{}\n", t(Msg::FaultAlias));
                unsafe { core::ptr::write_volatile(crate::mm::phys_to_virt(phys), 0xC3) };
            }
        }
        // Kör data: stoppas av NX.
        "nx" => {
            let code = alloc::vec![0xC3u8; 16];
            let f: extern "C" fn() = unsafe { core::mem::transmute(code.as_ptr()) };
            f();
        }
        // Läs från adress nära noll: första sidan är aldrig mappad.
        "null" => unsafe {
            core::ptr::read_volatile(core::hint::black_box(0x10usize) as *const u64);
        },
        // Oändlig rekursion: stoppas av stackens skyddssida.
        "stack" => {
            core::hint::black_box(recurse(0));
        }
        _ => arch::trigger_exception(),
    }
}
