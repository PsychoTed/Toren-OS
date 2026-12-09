//! Testläge för automatiska tester i QEMU (se docs/TESTING.md och tests/run.sh).
//!
//! Med `test=<fall>` på bootraden kör kärnan fallet i stället för skalet,
//! skriver maskinläsbara rader som börjar med `TEST: ` på serieporten och
//! avslutar QEMU med utfallet via enheten `isa-debug-exit`. Fall:
//!
//! - `test=selftest`     alla självtester, plus resursmätning i vila
//! - `test=json`         kör alla kommandon med `--json`. Testskriptet
//!   kontrollerar att utdata är giltig JSON.
//! - `test=crash:<typ>`  framkalla ett fel (samma typer som `crash`). Godkänt
//!   bara om undantagshanteraren fångar exakt det förväntade felet.
//!
//! Utan `test=` på bootraden gör modulen ingenting. Samma kärna testas som
//! den som körs, det finns ingen separat testkärna.
//!
//! Raderna på serieporten är avsiktligt oöversatta (de läses av skript).

use crate::i18n::Msg;
use crate::selftest::{Crash, Expected};
use crate::{arch, mm};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, Ordering};

/// 0 = inget testläge, 1 = självtest, 2 = JSON, 3.. = krasch nummer (värde - 3) i `Crash::ALL`.
static CASE: AtomicU8 = AtomicU8::new(0);
const CASE_SELFTEST: u8 = 1;
const CASE_JSON: u8 = 2;
const CASE_CRASH: u8 = 3;

/// Kommandona som `test=json` kör. Nytt kommando med `--json`: lägg till här.
const JSON_COMMANDS: &[&str] = &[
    "ver", "mem", "cpu", "date", "uptime", "locale", "ls", "pools", "security", "acpi", "selftest", "log",
];

/// Utfall till `isa-debug-exit`. QEMU avslutas med koden `(värde << 1) | 1`,
/// alltså 33 för godkänt och 35 för underkänt. 0 och 1 kan inte förväxlas med
/// dessa (QEMU själv avslutar med 0 eller 1).
const EXIT_PASS: u8 = 0x10;
const EXIT_FAIL: u8 = 0x11;

/// Bootradens `test=`-värde. Okända värden ignoreras inte: de ger underkänt,
/// så att ett stavfel i testskriptet inte blir ett tyst godkänt.
pub fn set(value: &str) {
    let case = match value {
        "selftest" => CASE_SELFTEST,
        "json" => CASE_JSON,
        _ => match value.strip_prefix("crash:").and_then(Crash::from_code) {
            Some(c) => CASE_CRASH + Crash::ALL.iter().position(|&x| x == c).unwrap_or(0) as u8,
            None => {
                line(format_args!("error unknown_case={}", value));
                exit(false)
            }
        },
    };
    CASE.store(case, Ordering::Relaxed);
}

pub fn active() -> bool {
    CASE.load(Ordering::Relaxed) != 0
}

fn crash_case() -> Option<Crash> {
    let c = CASE.load(Ordering::Relaxed);
    if c >= CASE_CRASH { Crash::ALL.get((c - CASE_CRASH) as usize).copied() } else { None }
}

/// Kör testfallet. Anropas när kärnan startat klart, i stället för skalet.
pub fn run() -> ! {
    let sec = arch::security();
    let on = |p| p == arch::Protection::On;
    line(format_args!(
        "cpu nx={} smep={} smap={} umip={} rdrand={}",
        on(sec.nx), on(sec.smep), on(sec.smap), on(sec.umip), sec.hw_random
    ));
    resources("idle");
    if let Some(crash) = crash_case() {
        match crash.expected() {
            Expected::Vector(v) => line(format_args!("crash {} expect_vector={}", crash.code(), v)),
            Expected::Reason(r) => line(format_args!("crash {} expect_reason={}", crash.code(), crate::selftest::reason_code(r))),
        }
        crate::selftest::trigger(crash);
        // Hit ska vi aldrig komma: felet stoppades inte.
        line(format_args!("result fail reason=no_exception"));
        exit(false);
    }
    if CASE.load(Ordering::Relaxed) == CASE_JSON {
        // Utdata går till konsolen (och serieporten). Skriptet plockar ut
        // texten mellan markörerna och tolkar den som JSON.
        for cmd in JSON_COMMANDS {
            line(format_args!("json-begin {}", cmd));
            crate::shell::execute(&alloc::format!("{} --json", cmd));
            line(format_args!("json-end {}", cmd));
        }
        line(format_args!("result pass"));
        exit(true)
    }
    let (passed, total) = crate::selftest::run_all(&mut |test, ok| {
        line(format_args!("selftest {} {}", test.id, if ok { "pass" } else { "fail" }));
    });
    resources("after_selftest");
    let ok = passed == total;
    line(format_args!("result {} passed={} total={}", if ok { "pass" } else { "fail" }, passed, total));
    exit(ok)
}

/// Mät minnet. `ram_used_kib` är fysiska sidor som kärnan tagit från
/// allokatorn (heap, sidtabeller, stackar, ...). Kärnans egen avbild räknas
/// inte här, den mäts från ELF-filen av testskriptet.
fn resources(when: &str) {
    let s = mm::stats();
    line(format_args!(
        "resources when={} ram_used_kib={} phys_total_kib={} heap_kib={} heap_used_kib={} page_tables={}",
        when,
        (s.phys_total - s.phys_free) / 1024,
        s.phys_total / 1024,
        s.heap_size / 1024,
        s.heap_used / 1024,
        s.page_tables
    ));
}

/// Anropas av undantagshanteraren. Gör ingenting utanför testläget.
pub fn on_exception(vector: u64, reason: Option<Msg>) {
    if !active() {
        return;
    }
    let ok = match crash_case().map(Crash::expected) {
        Some(Expected::Vector(v)) => v == vector,
        Some(Expected::Reason(r)) => reason == Some(r),
        None => false, // självtestet ska inte krascha
    };
    line(format_args!("exception vector={} reason={}", vector, reason.map(crate::selftest::reason_code).unwrap_or("none")));
    last_event();
    line(format_args!("result {}", if ok { "pass" } else { "fail" }));
    exit(ok)
}

/// Anropas av panikhanteraren. En panik är alltid underkänt i testläget.
pub fn on_panic(info: &core::panic::PanicInfo) {
    if !active() {
        return;
    }
    line(format_args!("panic {}", info));
    line(format_args!("result fail"));
    exit(false)
}

/// Senaste händelsen i loggen som JSON (undantagshanteraren har lagt den där).
fn last_event() {
    let mut last = None;
    // Låset kan hållas av koden som kraschade: hoppa då över.
    crate::event::for_each_nowait(&mut |ev| last = Some(*ev));
    if let Some(ev) = last {
        let _ = write!(Serial, "\r\nTEST: event ");
        crate::event::write_json(&mut crate::json::Json::new(&mut Serial), &ev);
        let _ = write!(Serial, "\r\n");
    }
}

struct Serial;

impl Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            arch::serial_write(b);
        }
        Ok(())
    }
}

/// En maskinläsbar rad, utan färgkoder, alltid på en egen rad.
fn line(args: fmt::Arguments) {
    let _ = write!(Serial, "\r\nTEST: {}\r\n", args);
}

fn exit(pass: bool) -> ! {
    arch::exit_emulator(if pass { EXIT_PASS } else { EXIT_FAIL });
    // Ingen isa-debug-exit (t.ex. riktig hårdvara): stanna.
    arch::halt()
}
