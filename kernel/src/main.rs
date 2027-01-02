//! Toren OS – kernel entry point.
//!
//! SPDX-License-Identifier: MIT OR Apache-2.0
//!
//! Limine laddar oss (på en slumpad adress, KASLR) i 64-bitarsläge och anropar
//! `kmain`. Ordning:
//! 1. arkitektur-init (seriell port, GDT, undantag), inställningar, konsol
//! 2. minneshantering: fysiska sidor, egna sidtabeller med W^X, heap
//! 3. byt till egen stack med skyddssida → `kmain2`
//! 4. ACPI, avbrott, timer → välkomstbanner → skal

#![no_std]
#![no_main]
// Drivers and ACPI are x86-64 only so far, so much shared code is unused on aarch64.
#![cfg_attr(target_arch = "aarch64", allow(dead_code))]

extern crate alloc;

mod acpi;
mod alarm;
mod arch;
mod boot_picture;
mod boot_table;
mod cap;
mod console;
mod cpu;
mod display;
mod elf;
mod entropy;
mod event;
mod font;
mod fs;
mod input;
mod ipc;
mod json;
mod launcher;
mod limine;
mod mm;
mod net;
mod panic;
mod power;
mod process;
mod programs;
mod ring;
mod sched;
mod selftest;
mod settings;
mod smbios;
mod skipped;
mod sync;
mod syscall;
mod sysinfo;
mod syslog;
mod terminal;
mod test;
mod testhook;
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
mod virtual_guest;
mod time;
#[cfg(target_arch = "x86_64")]
mod upcall;
mod usb_log;
mod user_shell;
#[cfg(feature = "selftest")]
mod usertest;

use boot_picture::Step;
use console::{BootStage, Color, boot_stage};

pub const OS_NAME: &str = "Toren OS";
pub const OS_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The git commit the kernel was built from (`make` sets `TOREN_COMMIT`),
/// so a hardware report names the exact code. "unknown" for other builds.
pub const OS_COMMIT: &str = match option_env!("TOREN_COMMIT") {
    Some(c) if !c.is_empty() => c,
    _ => "unknown",
};

/// Kärnstackens storlek (sidor à 4 KiB).
const KERNEL_STACK_PAGES: u64 = 32;

#[unsafe(no_mangle)]
extern "C" fn kmain() -> ! {
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    test::BOOT_START_TSC.store(arch::cpu::rdtsc(), core::sync::atomic::Ordering::Relaxed);
    arch::init();
    apply_boot_settings();

    let fb = limine::FRAMEBUFFER.response().and_then(|r| r.first());
    console::init(fb);
    boot_picture::hide_text();
    boot_stage(BootStage::Descriptors);

    if !limine::BASE_REVISION.is_supported() {
        // The kernel's own fatal message: English (see `panic::FaultReason`).
        panic!("The bootloader does not support Limine protocol base revision {}", limine::REVISION);
    }

    boot_stage(BootStage::PageTables);
    mm::init();
    boot_stage(BootStage::Console);
    console::enable_grid();
    syslog::init();
    display::init();
    let top = mm::stack::alloc(KERNEL_STACK_PAGES).expect("no stack for the kernel").leak();
    arch::switch_stack(top, kmain2)
}

/// What follows `name` on the boot line: nothing for a word, and a value for a name that ends in `=`.
#[inline(never)]
fn boot_option<'a>(cmdline: &'a str, name: &str) -> Option<&'a str> {
    cmdline.split_whitespace().find_map(|option| option.strip_prefix(name).filter(|rest| rest.is_empty() || name.ends_with('=')))
}

extern "C" fn kmain2() -> ! {
    let cmdline = limine::CMDLINE.response().map_or("", |response| response.cmdline());
    let has = |flag| boot_option(cmdline, flag).is_some();
    let trace = has("boottrace");
    syslog::start_hardware(has("hwlog"));
    user_shell::LOG_START.store(has("log-start"), core::sync::atomic::Ordering::Relaxed);
    let single_cpu = has("nosmp");
    let skip_ps2 = has("nops2");
    let skip_pci = has("pci=off");
    #[cfg(target_arch = "x86_64")]
    let iommu_off = has("iommu=off");
    #[cfg(target_arch = "x86_64")]
    if has("cards=shielded") {
        arch::pci::ONLY_SHIELDED.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    // `sound-tone=SECONDS[:PERIOD,...][+THREADS]`: the sound guest plays, and says how late it was (docs/DRIVER_VM.md).
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    let sound_tone = boot_option(cmdline, "sound-tone=").map(alloc::string::String::from);
    let usb_probe = has("usb-keyboard-probe");
    let usb_input = !usb_probe && !skip_pci && !has("nousb");
    // Every flag is read here: the command line lies in bootloader memory,
    // which is reclaimed below and then reused (DOS-169).
    let gui_demo = has("gui-demo");
    let gui_desktop = has("gui-desktop");
    // With both, the one that erases nothing.
    let update = has("update");
    if update || has("install") {
        fs::set_install_boot(update);
        if gui_desktop && !update {
            fs::set_window_boot();
            // Until the person has said that a card may be used which this computer cannot fully shield (ADR-0067).
            #[cfg(target_arch = "x86_64")]
            arch::pci::ONLY_SHIELDED.store(true, core::sync::atomic::Ordering::Relaxed);
        }
    }
    match boot_option(cmdline, "disk=") {
        Some("usb") => fs::set_usb_disk(),
        Some("stick") => fs::set_start_stick(),
        _ => {}
    }
    if has("original") {
        fs::set_original_boot();
    }
    let mark = |stage| {
        if trace {
            crate::println!("Boot: {stage}");
        }
    };
    mark("ACPI begin");
    boot_stage(BootStage::Acpi);
    let acpi = acpi::init();
    mark("ACPI done");
    mark("timer and platform begin");
    boot_stage(BootStage::Timer);
    arch::init_late(&acpi, trace, skip_ps2);
    mark("timer and platform done");
    let entropy = entropy::init();
    if trace {
        crate::println!("Boot: entropy seeded {entropy:?}");
    }
    mark("scheduler begin");
    boot_stage(BootStage::Scheduler);
    sched::init(KERNEL_STACK_PAGES);
    // Övriga kärnor väntar i bootladdarens minne: starta dem före återtagningen.
    mark("scheduler done");
    mark("AP startup begin");
    let on_off = |v: &str| match v {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    if early_setting(boot_option(cmdline, "barrier="), "barrier", on_off) == Some(false) {
        arch::smp::want_barrier(false);
    }
    #[cfg(target_arch = "x86_64")]
    {
        #[cfg(feature = "selftest")]
        arch::cpu::pretend(boot_option(cmdline, "ibrs="));
        let who = early_setting(boot_option(cmdline, "branches="), "branches", cpu::Branches::from_code);
        arch::smp::start_branches(who.unwrap_or(cpu::Branches::Guard));
    }
    if let Some(how) = early_setting(boot_option(cmdline, "threads="), "threads", cpu::Threads::from_code) {
        sched::start_sharing(how);
    }
    let cpus = arch::smp::start_aps(single_cpu);
    sched::count_cores();
    if trace || single_cpu {
        crate::println!("Boot: AP startup done cpus={cpus} nosmp={single_cpu}");
    }
    mark("bootloader memory reclaim begin");
    // Sist: efter detta får Limines svar inte läsas (se mm::reclaim_bootloader).
    // SAFETY: egna sidtabeller och egen stack sedan länge, och övriga kärnor
    // har startats; `bootloader_memory_unused` säger om någon står kvar där.
    let reclaim_bootloader = arch::smp::bootloader_memory_unused();
    unsafe { mm::reclaim_bootloader(reclaim_bootloader, single_cpu) };
    if trace {
        crate::println!("Boot: bootloader memory reclaim done retained={}", !reclaim_bootloader);
    }
    mark("ACPI memory reclaim begin");
    // SAFETY: ACPI discovery and late platform setup are complete. All
    // retained ACPI data is owned by the kernel, as is the copied Limine map.
    // The AML tables go to acpi-server later; copy them while they still exist.
    acpi::snapshot_aml();
    acpi::snapshot_nvs();
    let acpi_reclaimed = unsafe { mm::reclaim_acpi() };
    #[cfg(feature = "selftest")]
    test::record_acpi_reclaim(acpi, acpi_reclaimed);
    #[cfg(not(feature = "selftest"))]
    let _ = acpi_reclaimed;
    mark("ACPI memory reclaim done");
    // Now all memory is there, and no program has started.
    mm::frame::set_reserve(mm::reserve());
    apply_boot_conf();
    if skip_pci {
        crate::println!("Boot: PCI skipped (pci=off)");
    } else {
        mark("PCI begin");
        arch::pci::init(trace);
        #[cfg(target_arch = "x86_64")]
        arch::iommu::start(iommu_off);
        mark("PCI done");
    }
    boot_stage(BootStage::Ready);
    console::finish_boot_diagnostics();
    boot_events(cpus, single_cpu);
    banner();
    boot_picture::begin();
    boot_picture::step(Step::Input);
    if usb_probe {
        arch::pci::boot_keyboard_probe();
    }
    // Test cases claim the controllers themselves.
    if usb_input && !test::active() {
        arch::pci::start_usb_input();
    }
    if test::active() {
        test::set_usb_allowed(usb_input);
        test::run()
    }
    boot_picture::step(Step::Disk);
    // The test cases start the file service themselves where they use it,
    // so it never counts in their idle RAM.
    match fs::start() {
        Ok(()) => {
            crate::println!("Boot: file service started ({})", fs::SERVER);
            boot_picture::unlock_disk();
        }
        Err(e) => crate::println!("Boot: no file service ({:?})", e),
    }
    if !fs::offline_boot() {
        boot_picture::step(Step::Network);
        net::start();
        arch::pci::start_network();
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        {
            virtual_guest::host::start_at_boot();
            boot_picture::step(Step::Guests);
            // Installing needs neither, and the memory is for the disk's key.
            if !fs::install_boot() {
                match sound_tone {
                    Some(plan) => virtual_guest::host::play_tone(&plan),
                    None => virtual_guest::host::start_sound_at_boot(),
                }
                virtual_guest::host::start_graphics_at_boot();
            }
        }
    }
    // Firmware AML runs only in its own process; it reports, answers the I2C touchpad
    // drivers started with it, and exits (ADR-0035, issue #334).
    programs::start_acpi_server(usb_input);
    if gui_desktop {
        user_shell::set_desktop_boot();
        boot_picture::finish();
        start_session("gui-control-server", &[], true);
        boot_picture::show_text_without_desktop();
    } else if gui_demo {
        start_session("gui-control-server", &["gui-control-client", "gui-control-client-alt"], false);
    }
    user_shell::run()
}

/// The GUI boot entries: start a session as the shell's `session` command
/// does, before the shell.
fn start_session(compositor: &str, clients: &[&str], managed: bool) {
    let Some(comp) = programs::find_any(compositor) else {
        println!("Unknown program: {compositor}");
        return;
    };
    let mut found = alloc::vec::Vec::new();
    for &name in clients {
        match programs::find_any(name) {
            Some(c) => found.push(c),
            None => {
                println!("Unknown program: {name}");
                return;
            }
        }
    }
    match programs::start_session(comp, &found, managed) {
        Ok((p, cs)) => {
            println!("Started process {} ({})", p.id, compositor);
            for q in cs {
                println!("Started process {} ({})", q.id, q.name());
            }
        }
        Err(e) => println!("Boot: session not started ({e:?})"),
    }
}

/// Whether the boot line set the language or the keyboard layout: it wins
/// over `toren/boot.conf` ([`apply_boot_conf`]).
static CMDLINE_LANG: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static CMDLINE_KEYMAP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Reads settings from the kernel command line, e.g. `lang=sv keymap=se`.
/// `test=<case>` starts test mode (see `test.rs`).
/// Default when nothing is given: English and US keyboard layout; an
/// installed disk has `toren/boot.conf` for them ([`apply_boot_conf`]).
fn apply_boot_settings() {
    let Some(resp) = limine::CMDLINE.response() else { return };
    // The text is there for who asks for it, and a test reads the screen or says what has it.
    let has = |name| boot_option(resp.cmdline(), name).is_some();
    if has("gui-desktop") && !["boot-text", "boottrace", "hwlog", "test="].into_iter().any(has) {
        boot_picture::want();
    }
    for opt in resp.cmdline().split_whitespace() {
        match opt.split_once('=') {
            // Only passed on: the user shell knows the languages.
            Some(("lang", v)) => {
                user_shell::set_lang(v);
                CMDLINE_LANG.store(true, core::sync::atomic::Ordering::Relaxed);
            }
            Some(("keymap", v)) => {
                if let Some(k) = arch::Keymap::from_code(v) {
                    arch::set_keymap(k);
                    CMDLINE_KEYMAP.store(true, core::sync::atomic::Ordering::Relaxed);
                }
            }
            Some(("time", "off")) => net::keep_own_time(),
            Some(("test", v)) => test::set(v),
            _ => {}
        }
    }
}

/// The languages that the shell and the desktop speak.
const BOOT_LANGUAGES: [&str; 4] = ["en", "sv", "de", "fr"];

/// The boot tier of the settings (ADR-0028 section 1): language and
/// keyboard layout from `toren/boot.conf`, which the installer writes, for
/// what the boot line left unset: a boot module, or with Secure Boot a UEFI
/// configuration table (`boot_table.rs`). Read once it is kept (after the
/// bootloader memory reclaim), before the unlock prompt and the shell start.
///
/// Nobody vouches for the file: whoever holds the computer can write it. So
/// it can only choose from the values here, and never be a kernel argument.
fn apply_boot_conf() {
    use core::sync::atomic::Ordering::Relaxed;
    let Some(conf) = limine::boot_conf() else { return };
    let (mut lang, mut keymap, mut time) = ("-", "-", "-");
    for (key, value) in boot_conf(conf) {
        match key {
            "lang" if !CMDLINE_LANG.load(Relaxed) => {
                if let Some(&known) = BOOT_LANGUAGES.iter().find(|&&known| known == value) {
                    user_shell::set_lang(known);
                    lang = known;
                }
            }
            "keymap" if !CMDLINE_KEYMAP.load(Relaxed) => {
                if let Some(k) = arch::Keymap::from_code(value) {
                    arch::set_keymap(k);
                    keymap = k.code();
                }
            }
            // Off here or on the boot line: neither turns it on again.
            "time" if value == "off" => {
                net::keep_own_time();
                time = "off";
            }
            // An installation on a USB disk. The computer's other disks are left alone.
            "disk" if value == "usb" => fs::set_usb_disk(),
            #[cfg(target_arch = "x86_64")]
            "cards" if value == "shielded" => arch::pci::ONLY_SHIELDED.store(true, Relaxed),
            _ => {}
        }
    }
    #[cfg(target_arch = "x86_64")]
    let cards = if arch::pci::ONLY_SHIELDED.load(Relaxed) { "shielded" } else { "-" };
    #[cfg(not(target_arch = "x86_64"))]
    let cards = "-";
    let disk = if fs::usb_disk() { "usb" } else { "-" };
    println!("Boot settings (toren/boot.conf): lang={lang} keymap={keymap} time={time} cards={cards} disk={disk}");
}

/// A protection that is chosen at the start (`threads`, `barrier`): what the boot line says, else `toren/boot.conf`, which is read here
/// before [`apply_boot_conf`], since the CPUs start before the bootloader's memory is taken over. Whoever can write the file
/// can choose less protection, as by choosing another boot entry.
#[inline(never)]
fn early_setting<T>(boot_line: Option<&str>, key: &str, parse: fn(&str) -> Option<T>) -> Option<T> {
    let from_file = || limine::early_boot_conf(|conf| boot_conf(conf).filter(|(k, _)| *k == key).last().and_then(|(_, v)| parse(v)));
    boot_line.and_then(parse).or_else(from_file)
}

/// `key = "value"` lines of `boot.conf` (the strict TOML subset of
/// ADR-0028 section 3, as far as the boot tier needs it). Anything else,
/// comments, other value types and over-long files are skipped: a bad
/// file gives the defaults, never a failed boot. Values are short ASCII.
fn boot_conf(bytes: &[u8]) -> impl Iterator<Item = (&str, &str)> {
    let text = if bytes.len() <= 4096 { core::str::from_utf8(bytes).unwrap_or("") } else { "" };
    text.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        (value.len() <= 8 && value.bytes().all(|b| b.is_ascii_alphanumeric())).then_some((key.trim(), value))
    })
}

/// Händelser när uppstarten är klar (se `event.rs`).
fn boot_events(cpus: usize, single_cpu: bool) {
    use event::{Event, EventId, Key, Severity};
    let audit = arch::paging::audit();
    if !audit.ok() {
        Event::new(EventId::WxAuditFailed, Severity::Error)
            .with(Key::Violations, audit.virtual_wx + audit.physical_wx)
            .emit();
    }
    // Varning om inte alla kärnor startade (fler än 16, eller ingen stack).
    let expected = arch::smp::present_count() as u64;
    let severity = if !single_cpu && (cpus as u64) < expected { Severity::Warning } else { Severity::Info };
    Event::new(EventId::SmpStarted, severity).with(Key::Cpus, cpus as u64).with(Key::Expected, expected).emit();
    Event::new(EventId::BootComplete, Severity::Info)
        .with(Key::Version, OS_VERSION)
        .with(Key::MemFreeKib, mm::stats().phys_free / 1024)
        .emit();
}

fn banner() {
    cprint!(Color::Cyan, "  _____\n");
    cprint!(Color::Cyan, " |_   _|__ _ _ ___ _ _\n");
    cprint!(Color::Cyan, "   | |/ _ \\ '_/ -_) ' \\\n");
    cprint!(Color::Cyan, "   |_|\\___/_| \\___|_||_|");
    cprint!(Color::Bright, "  OS {}", OS_VERSION);
    cprint!(Color::Dim, " ({})\n\n", OS_COMMIT);
    let mut buf = [0u8; 48];
    cprint!(Color::Dim, "Own kernel in Rust · {} · {}\n", arch::NAME, arch::cpu_model(&mut buf));
    let s = mm::stats();
    let audit = arch::paging::audit();
    cprint!(
        Color::Dim,
        "Free RAM: {} MiB · reserved for the system: {} MiB · W^X: {}\n",
        s.phys_free / (1024 * 1024),
        mm::reserve().pages() * mm::PAGE_SIZE / (1024 * 1024),
        if audit.ok() { "ok" } else { "VIOLATED" }
    );
}
