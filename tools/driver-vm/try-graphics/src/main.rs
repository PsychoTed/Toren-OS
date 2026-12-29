// SPDX-License-Identifier: MIT OR Apache-2.0
//! The first program of a test stick, which starts Linux directly on a computer, without Toren: which graphics units does
//! Linux start, with which drivers and firmware, and do they draw? The answers say what the graphics guest (ADR-0071, step 5)
//! can expect before a unit is lent to it.
//!
//! Its Linux has no driver for the disks inside the computer. The log goes to the stick, to the partition `TOREN-GPU`.
//!
//! As the first program of the graphics guest inside Toren ([`IN_TOREN`]) it draws with the card that it is lent, and then lets the guest crash
//! in the middle of a drawing. Toren takes the card back, resets it and starts the next guest, which draws again.

mod draw;

use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, io, ptr, thread};

/// Mesa's drivers, as they lie in the image. The last draws on the CPU and is there only when the stick is tried in QEMU.
const DRIVERS: [&str; 5] = ["nouveau", "radeon", "intel", "intel_hasvk", "lvp"];
const ROUNDS: u32 = 3;
/// This file is in the RAM disk of the guest inside Toren.
const IN_TOREN: &str = "/in-toren";
const PATIENCE: Duration = Duration::from_secs(45);

fn mount(what: &str, at: &str, kind: &str, flags: libc::c_ulong) -> io::Result<()> {
    let _ = fs::create_dir_all(at);
    let [what, at, kind] = [what, at, kind].map(|text| CString::new(text).unwrap_or_default());
    // SAFETY: all strings are zero-terminated, and these file systems take no data.
    let result = unsafe {
        libc::mount(
            what.as_ptr(),
            at.as_ptr(),
            kind.as_ptr(),
            flags,
            ptr::null(),
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn entries(path: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    found.sort();
    found
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn link(path: impl AsRef<Path>) -> String {
    fs::read_link(path)
        .map(|to| name(&to))
        .unwrap_or_else(|_| "-".into())
}

/// Everything that is said, on the screen and for the log.
#[derive(Default)]
struct Log {
    all: String,
    /// The lines for the last page, which is photographed.
    short: Vec<String>,
}

impl Log {
    fn say(&mut self, line: &str) {
        println!("{line}");
        self.all.push_str(line);
        self.all.push('\n');
    }
    fn note(&mut self, line: String) {
        self.say(&line);
        self.short.push(line);
    }
}

struct Unit {
    path: PathBuf,
    first: bool,
}

/// Every PCI function in the slots of graphics units, with what lending it would need to know.
fn units(log: &mut Log) -> Vec<Unit> {
    let all = entries("/sys/bus/pci/devices");
    let is_display = |path: &PathBuf| read(path.join("class")).starts_with("0x03");
    let slots: Vec<String> = all
        .iter()
        .filter(|path| is_display(path))
        .map(|path| name(path).split('.').next().unwrap_or("").into())
        .collect();
    let mut units = Vec::new();
    for path in &all {
        let place = name(path);
        // Function 1 to 3 of an NVIDIA card, but not all of the chipset that shares slot 0 with nothing.
        if !slots
            .iter()
            .any(|slot| place.starts_with(&format!("{slot}.")))
        {
            continue;
        }
        let first = read(path.join("boot_vga")) == "1";
        let sizes: Vec<String> = read(path.join("resource"))
            .lines()
            .take(6)
            .filter_map(|line| {
                let mut words = line
                    .split(' ')
                    .map(|word| u64::from_str_radix(word.trim_start_matches("0x"), 16).ok());
                let (start, end, flags) = (words.next()??, words.next()??, words.next()??);
                (flags & 0x200 != 0).then(|| format!("{}K@{start:x}", (end - start + 1) >> 10))
            })
            .collect();
        let group = path.join("iommu_group/devices");
        let others: Vec<String> = entries(&group.to_string_lossy())
            .iter()
            .map(|path| name(path))
            .filter(|other| *other != place)
            .collect();
        log.note(format!(
            "{place} {}:{} sub {}:{} class {} driver {}{} group {} with [{}] reset [{}] bars {} rom {}",
            read(path.join("vendor")).trim_start_matches("0x"),
            read(path.join("device")).trim_start_matches("0x"),
            read(path.join("subsystem_vendor")).trim_start_matches("0x"),
            read(path.join("subsystem_device")).trim_start_matches("0x"),
            read(path.join("class")).trim_start_matches("0x"),
            link(path.join("driver")),
            if first { " SCREEN" } else { "" },
            link(path.join("iommu_group")),
            others.join(" "),
            read(path.join("reset_method")),
            sizes.join(" "),
            if path.join("rom").exists() { "yes" } else { "no" },
        ));
        if is_display(path) {
            units.push(Unit {
                path: path.clone(),
                first,
            });
        }
    }
    units
}

fn library(driver: &str) -> String {
    format!("/usr/lib/libvulkan_{driver}.so")
}

/// Run this program again to draw with one driver, so that a driver that crashes or hangs ends nothing else.
fn draw_with(driver: &str) -> Vec<String> {
    let failed = |why: String| vec![format!("result: FAILED {driver} | {why}")];
    let library = library(driver);
    let child = Command::new("/proc/self/exe")
        .args(["draw", &library, &format!("/picture-{driver}.ppm")])
        .env("NVK_I_WANT_A_BROKEN_VULKAN_DRIVER", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => return failed(error.to_string()),
    };
    let collect = |mut from: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut text = Vec::new();
            let _ = from.read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else {
        return failed("no pipes".into());
    };
    let (out, err) = (collect(Box::new(out)), collect(Box::new(err)));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < PATIENCE => thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                // A process that hangs inside the kernel does not end, and its pipes stay open: do not wait for them.
                thread::sleep(Duration::from_secs(2));
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    return failed("hangs in the kernel".into());
                }
                break None;
            }
        }
    };
    let mut lines: Vec<String> = out
        .join()
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    lines.extend(
        err.join()
            .unwrap_or_default()
            .lines()
            .map(|line| format!("  {line}")),
    );
    match status {
        None => lines.extend(failed("took too long".into())),
        Some(status) if !status.success() => {
            let how = status
                .signal()
                .map_or("ended with an error".into(), |signal| {
                    format!("signal {signal}")
                });
            if !lines.iter().any(|line| line.starts_with("result:")) {
                lines.extend(failed(how));
            }
        }
        Some(_) => {}
    }
    lines
}

/// What Linux has printed since last time.
fn kernel_lines(from: &mut Option<fs::File>) -> String {
    let mut text = String::new();
    let mut record = [0u8; 8192];
    while let Some(file) = from {
        match file.read(&mut record) {
            Ok(length) if length > 0 => {
                let line = String::from_utf8_lossy(&record[..length]);
                let (head, line) = line.split_once(';').unwrap_or(("", &line));
                let time = head
                    .split(',')
                    .nth(2)
                    .and_then(|time| time.parse::<u64>().ok())
                    .unwrap_or(0);
                let line = line.lines().next().unwrap_or("");
                // The log is sent on to others: no serial numbers.
                if line.contains("SerialNumber: ") {
                    continue;
                }
                text.push_str(&format!(
                    "[{:5}.{:06}] {line}\n",
                    time / 1_000_000,
                    time % 1_000_000
                ));
            }
            // Lines were lost.
            Err(error) if error.raw_os_error() == Some(libc::EPIPE) => {}
            _ => break,
        }
    }
    text
}

/// The stick's own partition for the log. This Linux has no driver for disks inside the computer.
fn stick() -> Option<&'static str> {
    for _ in 0..40 {
        for block in entries("/sys/class/block") {
            let device = format!("/dev/{}", name(&block));
            let mut sector = [0; 512];
            let fat = fs::File::open(&device)
                .and_then(|mut file| file.read_exact(&mut sector))
                .is_ok();
            // FAT32's label, at 71 of the first sector.
            if fat && &sector[71..82] == b"TOREN-GPU  " {
                return mount(&device, "/stick", "vfat", libc::MS_NOATIME)
                    .ok()
                    .map(|()| "/stick");
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    None
}

fn save(stick: Option<&str>, file: &str, data: &[u8]) -> io::Result<()> {
    let Some(stick) = stick else {
        return Err(io::Error::other("the stick's partition was not found"));
    };
    let mut file = fs::File::create(Path::new(stick).join(file))?;
    file.write_all(data)?;
    file.sync_all()?;
    // SAFETY: no arguments.
    unsafe { libc::sync() };
    Ok(())
}

/// Take the driver from the unit, reset it and let the driver start it again, as when a guest ends and the next gets the card.
fn again(unit: &Unit) -> Result<(), String> {
    let place = name(&unit.path);
    let driver = fs::canonicalize(unit.path.join("driver"))
        .map_err(|error| format!("no driver: {error}"))?;
    let write = |path: PathBuf, text: &str| {
        fs::write(&path, text).map_err(|error| format!("{}: {error}", name(&path)))
    };
    write(driver.join("unbind"), &place)?;
    let reset = write(unit.path.join("reset"), "1");
    write(driver.join("bind"), &place)?;
    reset
}

/// The computer's name, without its serial numbers.
fn machine() -> String {
    let id = |what: &str| read(format!("/sys/class/dmi/id/{what}"));
    format!("{} {}", id("sys_vendor"), id("product_name"))
        .trim()
        .to_owned()
}

fn survey() {
    let mut log = Log::default();
    let mut kernel = fs::OpenOptions::new().read(true).open("/dev/kmsg").ok();
    if let Some(file) = &kernel {
        // SAFETY: our own open file.
        unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    }
    let machine = machine();
    let safe: String = machine
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let safe = if safe.is_empty() {
        "computer"
    } else {
        &safe[..safe.len().min(48)]
    };
    log.note(format!(
        "Toren graphics test on {machine}, Linux {}",
        read("/proc/sys/kernel/osrelease")
    ));
    let stick = stick();
    // Every run has its own files: one with the IOMMU and one without are compared.
    let run_name = (1..1000)
        .map(|run| format!("gpu-{safe}-{run}"))
        .find(|name| {
            stick.is_none_or(|stick| !Path::new(stick).join(format!("{name}.txt")).exists())
        })
        .unwrap_or_else(|| format!("gpu-{safe}-last"));
    let file = format!("{run_name}.txt");
    log.note(format!(
        "run {run_name}, Linux's command line: {}",
        read("/proc/cmdline")
    ));
    let units = units(&mut log);
    let mut messages = kernel_lines(&mut kernel);
    let keep = |log: &Log, messages: &str| {
        save(
            stick,
            &file,
            format!("{}\n--- Linux ---\n{messages}", log.all).as_bytes(),
        )
    };
    let _ = keep(&log, &messages);
    log.say("Drawing with each driver, about 5 seconds for each unit ...");
    for driver in DRIVERS {
        if !Path::new(&library(driver)).exists() {
            continue;
        }
        for line in draw_with(driver) {
            // A driver without a unit of its own is no news.
            if line.contains("no device") || line.ends_with("ERROR_INCOMPATIBLE_DRIVER") {
                continue;
            }
            if line.starts_with("result:") {
                log.note(line)
            } else {
                log.say(&line)
            }
        }
        if let Ok(picture) = fs::read(format!("/picture-{driver}.ppm")) {
            let _ = save(stick, &format!("{run_name}-{driver}.ppm"), &picture);
        }
        messages.push_str(&kernel_lines(&mut kernel));
        let _ = keep(&log, &messages);
    }
    // Only what is not the screen, and only with nouveau: that is what Toren will do with a second card.
    for unit in units
        .iter()
        .filter(|unit| !unit.first && link(unit.path.join("driver")) == "nouveau")
    {
        for round in 1..=ROUNDS {
            let _ = keep(
                &log,
                &format!(
                    "{messages}(restart {round} of {} begins)\n",
                    name(&unit.path)
                ),
            );
            let started = Instant::now();
            let result = again(unit);
            let took = started.elapsed().as_millis();
            let drawn = draw_with("nouveau");
            let drawn = drawn
                .iter()
                .find(|line| line.starts_with("result:"))
                .cloned()
                .unwrap_or_default();
            log.note(format!("restart {round}: {result:?} in {took} ms, {drawn}"));
            messages.push_str(&kernel_lines(&mut kernel));
            let _ = keep(&log, &messages);
        }
    }
    println!("\x1b[2J\x1b[H");
    for line in &log.short {
        println!("{line}\n");
    }
    match keep(&log, &messages) {
        Ok(()) => println!(
            "DONE. The log is on the stick: {file}. Turn the computer off with its power button."
        ),
        Err(error) => {
            println!("DONE. The log was NOT saved ({error}): please photograph this page.")
        }
    }
    if let Some(at) = stick.and_then(|at| CString::new(at).ok()) {
        // SAFETY: a zero-terminated path.
        unsafe { libc::umount(at.as_ptr()) };
    }
}

/// Inside Toren. A line that begins with `graphics: ` comes on Toren's screen.
fn guest() -> ! {
    let say = |line: &str| println!("graphics: {line}");
    let started = Instant::now();
    say(&format!("Linux {}", read("/proc/sys/kernel/osrelease")));
    for unit in entries("/sys/bus/pci/devices") {
        say(&format!(
            "{} {}:{} class {} driver {}",
            name(&unit),
            read(unit.join("vendor")),
            read(unit.join("device")),
            read(unit.join("class")),
            link(unit.join("driver"))
        ));
    }
    let card = "/dev/dri/renderD128";
    while !Path::new(card).exists() && started.elapsed() < PATIENCE {
        thread::sleep(Duration::from_millis(50));
    }
    let ready = Path::new(card).exists();
    say(&format!(
        "the card is {} after {} ms",
        if ready { "ready" } else { "NOT ready" },
        started.elapsed().as_millis()
    ));
    for line in draw_with("nouveau") {
        say(&line);
    }
    let memory = read("/proc/meminfo");
    let free = memory.lines().find(|line| line.starts_with("MemAvailable"));
    say(free.unwrap_or("no memory figures"));
    if ready {
        say("draws again, and crashes in the middle of it");
        let _drawing = Command::new("/proc/self/exe")
            .args(["draw", &library("nouveau")])
            .env("NVK_I_WANT_A_BROKEN_VULKAN_DRIVER", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        // It takes about 5 seconds.
        thread::sleep(Duration::from_secs(2));
        // The kernel cannot go on without its first program: it stops at once, and no driver puts its card to rest.
        std::process::exit(0);
    }
    say("DONE, without a crash");
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let [_, what, library, rest @ ..] = args.as_slice()
        && what == "draw"
    {
        if let Err(error) = draw::run(library, rest.first().map(String::as_str)) {
            println!(
                "result: FAILED {} | {error}",
                library.rsplit('/').next().unwrap_or(library)
            );
            std::process::exit(1);
        }
        return;
    }
    for (kind, at) in [
        ("proc", "/proc"),
        ("sysfs", "/sys"),
        ("devtmpfs", "/dev"),
        ("tmpfs", "/tmp"),
    ] {
        if let Err(error) = mount(kind, at, kind, 0) {
            println!("{at}: {error}");
        }
    }
    if Path::new(IN_TOREN).exists() {
        guest();
    }
    // Only warnings and worse on the screen from here on; the log has everything.
    let _ = fs::write("/proc/sys/kernel/printk", "3");
    survey();
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}
