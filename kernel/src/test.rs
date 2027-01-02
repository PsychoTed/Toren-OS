//! Testläge för automatiska tester i QEMU (se docs/TESTING.md och tests/run.sh).
//!
//! Med `test=<fall>` på bootraden kör kärnan fallet i stället för skalet,
//! skriver maskinläsbara rader som börjar med `TEST: ` på serieporten och
//! avslutar QEMU med utfallet via enheten `isa-debug-exit`. Fall:
//!
//! - `test=selftest`     alla självtester, plus resursmätning i vila
//! - `test=stress`       stresstest på alla kärnor (`stress`) i 3 sekunder,
//!   med läck- och händelsekontroll efteråt.
//! - `test=parked`      som `selftest`, men för fler kärnor än `MAX_CPUS`
//!   (`-smp 20`, fallet `parked-bios-smp20`): kräver att 16 kärnor startat, att
//!   resten parkerats och att bootladdarens minne då inte återtagits
//!   (DOS-015). Varningarna `SMP_STARTED` och `MEMORY_RECLAIMED` ska finnas.
//! - `test=json`         kör alla kommandon med `--json`. Testskriptet
//!   kontrollerar att utdata är giltig JSON.
//! - `test=boot_map_fail` felinjektion när sidtabellerna byggs: första
//!   kodsidan "misslyckas". Godkänt bara om uppstarten stoppas med
//!   `boot_map_failed` innan CR3 byts (DOS-018).
//! - `test=ap_alloc_fail` felinjektion när övriga kärnor startas: första
//!   AP:ns IST-stack "misslyckas". Godkänt om den kärnan parkerats, alla
//!   andra startat med sammanhängande index och stacken lämnats tillbaka
//!   (DOS-023). Kör annars som `selftest`.
//! - `test=boot`        boot checks only, no self-tests: boot stacks, idle
//!   resources, cost per thread, leak and event checks. Works in every
//!   kernel; `make test` runs it on the release kernel (no `selftest`
//!   feature), so the kernel that ships is booted and checked too.
//! - `test=crash:<typ>`  framkalla ett fel (samma typer som `crash`). Godkänt
//!   bara om undantagshanteraren fångar exakt det förväntade felet.
//!
//! Utan `test=` på bootraden gör modulen ingenting.
//!
//! Three kernels (docs/TESTING.md, "Three kernels"): the self-tests are only
//! built in with the cargo feature `selftest`, and the cases that type into
//! the shell, install or read disks (`test/cases.rs`) only with `test-cases`.
//! The release kernel has neither: it knows the boot, crash and driver VM
//! cases. The first line says which kernel it is (`build selftest= tests=
//! cases=`), and a case that a kernel does not have fails on it.
//!
//! Raderna på serieporten är avsiktligt oöversatta (de läses av skript).

/// The cases that drive the system as a person would, only in the kernel for them.
#[cfg(feature = "test-cases")]
mod cases;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
mod core_threads;

use crate::selftest::{Crash, Expected};
use crate::{arch, mm};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, Ordering};

/// 0 = inget testläge, 1 = självtest, 2 = JSON, 3 = stress, 4 = parkerade
/// kärnor, 5.. = krasch nummer (värde - 5) i `Crash::ALL`.
static CASE: AtomicU8 = AtomicU8::new(0);
const CASE_SELFTEST: u8 = 1;
#[cfg(feature = "test-support")]
const CASE_JSON: u8 = 2;
const CASE_STRESS: u8 = 3;
const CASE_PARKED: u8 = 4;
const CASE_CRASH: u8 = 5;
/// Utanför krascherna (som räknas uppåt från `CASE_CRASH`).
const CASE_BOOT_MAP: u8 = 255;
/// `test=hwtest`: the hardware test ISO (docs/HWTEST.md). The self-test
/// case, then a hardware report on the screen, then the normal shell.
#[cfg(feature = "selftest")]
const CASE_HWTEST: u8 = 223;
const CASE_AP_ALLOC: u8 = 254;
const CASE_BOOT: u8 = 253;
const CASE_USB_KEYBOARD_BOOT: u8 = 240;
#[cfg(feature = "selftest")]
const CASE_PCI_DEVICE_LEGACY: u8 = 239;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_TIMER_FAILURE: u8 = 247;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_AMD_RSB_FILL: u8 = 246;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_CORE_THREADS_SPEED: u8 = 210;
#[cfg(feature = "selftest")]
const CASE_PCI_DEVICE: u8 = 245;
#[cfg(feature = "selftest")]
const CASE_XHCI_DRIVER: u8 = 244;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_HIGH_MEMORY: u8 = 243;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_SPARSE_MEMORY: u8 = 242;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_IOMMU_ATTACK: u8 = 219;
#[cfg(feature = "selftest")]
const CASE_XHCI_DRIVER_WRAP: u8 = 241;
#[cfg(feature = "selftest")]
const CASE_VIRTIO_BLK_DRIVER: u8 = 236;
/// The AHCI driver's test on the q35 controller (tests/run.sh).
#[cfg(feature = "selftest")]
const CASE_AHCI_DRIVER: u8 = 234;
/// The NVMe driver's test on a QEMU NVMe controller (tests/run.sh).
#[cfg(feature = "selftest")]
const CASE_NVME_DRIVER: u8 = 224;
#[cfg(feature = "selftest")]
const CASE_SDHCI_DRIVER: u8 = 220;
#[cfg(feature = "selftest")]
const CASE_SESSION_LAUNCHER: u8 = 233;

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub static BOOT_START_TSC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Only for `take_entries`: it would make the measured calls slower.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
static COUNTS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether the kernel was guarded where it was entered: by `Process::foreign`, then by whether it did.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
static ENTRIES: [[core::sync::atomic::AtomicU64; 2]; 2] = [const { [const { core::sync::atomic::AtomicU64::new(0) }; 2] }; 2];

/// At each system call.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn count_entry() {
    if !COUNTS.load(Ordering::Relaxed) {
        return;
    }
    crate::sync::without_interrupts(|| {
        let guarded = crate::sched::current_process().is_some_and(|p| p.foreign());
        ENTRIES[usize::from(guarded)][usize::from(crate::arch::smp::guards_entry())].fetch_add(1, Ordering::Relaxed);
    });
}

/// The system calls of foreign programs with and without a guard, and those of others with it, since the last time. `on`: they are counted
/// from now on.
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn take_entries(on: bool) -> (u64, u64, u64) {
    COUNTS.store(on, Ordering::Relaxed);
    let take = |guarded: usize, ibrs: usize| ENTRIES[guarded][ibrs].swap(0, Ordering::Relaxed);
    (take(1, 1), take(1, 0), take(0, 1))
}
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_CPU_CHECK: u8 = 248;
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_MEMORY_CHECK: u8 = 252;
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_GUEST: u8 = 251;
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_GUEST_EXTENDED: u8 = 250;
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_GUEST_RESTRICTIONS: u8 = 249;
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
const CASE_VIRTUAL_MACHINE: u8 = 222;
#[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
const CASE_DRIVER_VM: u8 = 221;

/// The commands `test=json` runs, in the user shell's script mode
/// (`crate::user_shell::script_json`) except `selftest`, which the kernel
/// runs itself. A new command with `--json`: add it here.
///
/// `log` runs twice: first before `selftest`, while the log (the latest
/// `event::CAPACITY` events) still holds `BOOT_COMPLETE`, which
/// tests/check_json.py requires there; last, after the self-tests, for the
/// JSON of many kinds of events. The self-tests alone fill the log, so the
/// boot event cannot be required at the end.
#[cfg(feature = "test-support")]
const JSON_COMMANDS: &[&str] = &[
    "ver", "mem", "cpu", "date", "uptime", "locale", "ls", "pools", "security", "acpi", "log", "selftest", "ps", "cap list", "run hello", "irq", "log",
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
        #[cfg(feature = "test-support")]
        "json" => CASE_JSON,
        "stress" => CASE_STRESS,
        "parked" => CASE_PARKED,
        #[cfg(feature = "selftest")]
        "hwtest" => CASE_HWTEST,
        #[cfg(feature = "selftest")]
        "session_launcher" => CASE_SESSION_LAUNCHER,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "amd_rsb_fill" => CASE_AMD_RSB_FILL,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "core_threads_speed" => CASE_CORE_THREADS_SPEED,
        #[cfg(feature = "selftest")]
        "pci_device" => CASE_PCI_DEVICE,
        #[cfg(feature = "selftest")]
        "pci_device_legacy" => CASE_PCI_DEVICE_LEGACY,
        #[cfg(feature = "selftest")]
        "xhci_driver" => CASE_XHCI_DRIVER,
        #[cfg(feature = "selftest")]
        "xhci_driver_wrap" => CASE_XHCI_DRIVER_WRAP,
        #[cfg(feature = "selftest")]
        "virtio_blk_driver" => CASE_VIRTIO_BLK_DRIVER,
        #[cfg(feature = "selftest")]
        "ahci_driver" => CASE_AHCI_DRIVER,
        #[cfg(feature = "selftest")]
        "nvme_driver" => CASE_NVME_DRIVER,
        #[cfg(feature = "selftest")]
        "sdhci_driver" => CASE_SDHCI_DRIVER,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "high_memory" => CASE_HIGH_MEMORY,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "sparse_memory" => CASE_SPARSE_MEMORY,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "iommu_attack" => CASE_IOMMU_ATTACK,
        "boot_map_fail" => CASE_BOOT_MAP,
        "ap_alloc_fail" => CASE_AP_ALLOC,
        "boot" => CASE_BOOT,
        "usb_keyboard_boot" => CASE_USB_KEYBOARD_BOOT,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "timer_cpuid" | "timer_cpuid_delayed" | "timer_cpuid_mismatch" | "timer_pm" | "timer_hpet" | "timer_pit" | "timer_pit_retry" | "timer_failure" => {
            let source = match value {
                "timer_cpuid" => "cpuid-fixture",
                "timer_cpuid_delayed" => "cpuid-delayed",
                "timer_cpuid_mismatch" => "cpuid-mismatch",
                "timer_pm" => "acpi-pm",
                "timer_hpet" => "hpet",
                "timer_pit" => "pit",
                "timer_pit_retry" => "pit-retry",
                _ => "none",
            };
            arch::set_test_source(source);
            if source == "none" { CASE_TIMER_FAILURE } else { CASE_BOOT }
        }
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_cpu_check" => CASE_VIRTUAL_CPU_CHECK,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_memory_check" => CASE_VIRTUAL_MEMORY_CHECK,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_guest" => CASE_VIRTUAL_GUEST,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_guest_extended" => CASE_VIRTUAL_GUEST_EXTENDED,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_guest_restrictions" => CASE_VIRTUAL_GUEST_RESTRICTIONS,
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        "virtual_machine" => CASE_VIRTUAL_MACHINE,
        #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
        "driver_vm" => CASE_DRIVER_VM,
        #[cfg(feature = "test-cases")]
        value if cases::set(value) != 0 => cases::set(value),
        _ => match value.strip_prefix("crash:").and_then(Crash::from_code) {
            Some(c) => CASE_CRASH + Crash::ALL.iter().position(|&x| x == c).unwrap_or(0) as u8,
            None => {
                line(format_args!("error unknown_case={}", value));
                exit(false)
            }
        },
    };
    CASE.store(case, Ordering::Relaxed);
    // Which kernel this is, first of all (even cases that stop during boot
    // print it): tests/run.sh checks it against the kernel the case names.
    line(format_args!(
        "build selftest={} tests={} cases={}",
        crate::selftest::BUILT_IN as u8, crate::selftest::TESTS.len(), cfg!(feature = "test-cases") as u8
    ));
}

/// The hardware test boot: its lines go to the screen as well.
pub fn hwtest() -> bool {
    #[cfg(feature = "selftest")]
    return CASE.load(Ordering::Relaxed) == CASE_HWTEST;
    #[cfg(not(feature = "selftest"))]
    false
}

/// The hardware test's lines go to the screen too, but only after the
/// self-tests: some of them check what the console draws.
static SCREEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The self-tests that failed in this boot, for the hardware test's summary.
#[cfg(feature = "selftest")]
static FAILED: crate::sync::Mutex<alloc::vec::Vec<&'static str>> = crate::sync::Mutex::new(alloc::vec::Vec::new());

/// Whether the boot line allows the USB host driver (no `nousb`): the
/// hardware test starts it after the self-tests.
static USB_ALLOWED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn set_usb_allowed(on: bool) {
    USB_ALLOWED.store(on, Ordering::Relaxed);
}

pub fn active() -> bool {
    CASE.load(Ordering::Relaxed) != 0
}

/// Whether a self-test that passes may write a line: not into the answer of `selftest --json`.
#[cfg(feature = "selftest")]
pub fn takes_lines() -> bool {
    !matches!(CASE.load(Ordering::Relaxed), 0 | CASE_JSON)
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn high_memory_case() -> bool {
    matches!(CASE.load(Ordering::Relaxed), CASE_HIGH_MEMORY | CASE_SPARSE_MEMORY)
}

#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
pub fn sparse_memory_case() -> bool {
    CASE.load(Ordering::Relaxed) == CASE_SPARSE_MEMORY
}

/// Ska `paging::init` låtsas att en obligatorisk mappning misslyckas? Bara i
/// testfallet `boot_map_fail` (DOS-018).
pub fn boot_map_fault() -> bool {
    CASE.load(Ordering::Relaxed) == CASE_BOOT_MAP
}

/// Ska SMP-starten låtsas att första AP:ns IST-stack inte kan allokeras?
/// Bara i testfallet `ap_alloc_fail` (DOS-023).
pub fn ap_alloc_fault() -> bool {
    CASE.load(Ordering::Relaxed) == CASE_AP_ALLOC
}

fn crash_case() -> Option<Crash> {
    let c = CASE.load(Ordering::Relaxed);
    if c >= CASE_CRASH && c != CASE_BOOT_MAP && c != CASE_AP_ALLOC && c != CASE_BOOT { Crash::ALL.get((c - CASE_CRASH) as usize).copied() } else { None }
}

/// Check whether the CPU exposes the features required by the test guest.
/// This only queries CPU capabilities.
#[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
fn virtual_cpu_check() -> ! {
    use x86_vcpu::{X86NestedPagingFormat, initialize_hardware_support, selected_nested_paging_format};

    let result = initialize_hardware_support().and_then(|()| selected_nested_paging_format());
    let ok = matches!(result, Ok(X86NestedPagingFormat::Ept | X86NestedPagingFormat::Npt));
    line(format_args!("virtual_cpu_check {} format={result:?}", if ok { "pass" } else { "fail" }));
    exit(ok)
}

/// Kör testfallet. Anropas när kärnan startat klart, i stället för skalet.
pub fn run() -> ! {
    #[cfg(feature = "selftest")]
    if hwtest() {
        capture_start();
    }
    // KASLR-förskjutningen, för att tolka adresser i CI (tests/qemu_hang.py
    // vid tidsgräns): jämför med `nm`.
    #[cfg(target_arch = "x86_64")]
    line(format_args!("kaslr exception={:#x}", crate::panic::exception as *const () as usize));
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if let Some(ms) = arch::cpu::rdtsc().saturating_sub(BOOT_START_TSC.load(Ordering::Relaxed))
        .checked_div(arch::apic_tsc_per_ms())
    {
        line(format_args!("boot_memory kernel_boot_ms={ms}"));
    }
    let case = CASE.load(Ordering::Relaxed);
    if case == CASE_USB_KEYBOARD_BOOT {
        let ok = arch::pci::boot_keyboard_probe();
        line(format_args!("usb_keyboard_boot {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "test-cases")]
    if case == cases::USB_KEYBOARD_SHELL {
        exit(cases::usb_keyboard_shell());
    }
    let needs_selftests = matches!(case, CASE_SELFTEST | CASE_STRESS | CASE_PARKED | CASE_AP_ALLOC);
    if needs_selftests && !crate::selftest::BUILT_IN {
        // Never an empty pass: the case would otherwise run zero tests.
        line(format_args!("error selftests_not_built"));
        exit(false);
    }
    #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
    if CASE.load(Ordering::Relaxed) == CASE_VIRTUAL_CPU_CHECK {
        virtual_cpu_check();
    }
    #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
    if CASE.load(Ordering::Relaxed) == CASE_VIRTUAL_MEMORY_CHECK {
        let ok = crate::virtual_guest::tests::memory_selftest();
        line(format_args!("virtual_memory_check {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
    if matches!(CASE.load(Ordering::Relaxed), CASE_VIRTUAL_GUEST | CASE_VIRTUAL_GUEST_EXTENDED | CASE_VIRTUAL_GUEST_RESTRICTIONS) {
        let extended = CASE.load(Ordering::Relaxed) == CASE_VIRTUAL_GUEST_EXTENDED;
        let restrictions = CASE.load(Ordering::Relaxed) == CASE_VIRTUAL_GUEST_RESTRICTIONS;
        let result = crate::virtual_guest::tests::run_selftest(extended, restrictions);
        line(format_args!("virtual_guest {} detail={result:?}", if result.is_ok() { "pass" } else { "fail" }));
        exit(result.is_ok());
    }
    #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
    if case == CASE_VIRTUAL_MACHINE {
        let ok = crate::virtual_guest::vm::test();
        line(format_args!("virtual_machine {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "hypervisor", target_arch = "x86_64"))]
    if case == CASE_DRIVER_VM {
        let ok = crate::virtual_guest::host::test();
        line(format_args!("driver_vm {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if high_memory_case() {
        let ok = mm::frame::test_high_memory(sparse_memory_case());
        line(format_args!("high_memory {}", if ok { "pass" } else { "fail" }));
        if !ok {
            exit(false);
        }
    }
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    let case = if high_memory_case() { CASE_SELFTEST } else { case };
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if case == CASE_AMD_RSB_FILL {
        let Some(mode) = arch::cpu::test_amd_rsb_fill() else {
            line(format_args!("amd_rsb_fill fail reason=unsupported_vendor"));
            exit(false);
        };
        line(format_args!("amd_rsb_fill pass mode={mode}"));
        exit(true);
    }
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if case == CASE_CORE_THREADS_SPEED {
        SCREEN.store(true, Ordering::Relaxed);
        let ok = core_threads::run();
        line(format_args!("core_threads_speed {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_PCI_DEVICE_LEGACY {
        let ok = arch::pci::test_legacy_dma();
        line(format_args!("pci_device_legacy {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_PCI_DEVICE {
        let ok = arch::pci::test_device_grant();
        if ok {
            crate::user_shell::run_lines(&["ps --json", "security --json"]);
        }
        line(format_args!("pci_device {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if matches!(case, CASE_XHCI_DRIVER | CASE_XHCI_DRIVER_WRAP) {
        let ok = arch::pci::test_xhci_driver(case == CASE_XHCI_DRIVER_WRAP);
        line(format_args!("xhci_driver {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_VIRTIO_BLK_DRIVER {
        let ok = arch::pci::test_virtio_blk_driver();
        line(format_args!("virtio_blk_driver {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_AHCI_DRIVER {
        let ok = arch::pci::test_ahci_driver();
        line(format_args!("ahci_driver {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_NVME_DRIVER {
        let ok = arch::pci::test_nvme_driver();
        line(format_args!("nvme_driver {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(feature = "selftest")]
    if case == CASE_SDHCI_DRIVER {
        let ok = arch::pci::test_sdhci_driver();
        line(format_args!("sdhci_driver {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    if case == CASE_IOMMU_ATTACK {
        let protected = arch::iommu::attack::run();
        let word = protected.map_or("fail", |protected| if protected { "pass protected" } else { "pass open" });
        line(format_args!("iommu_attack {word}"));
        exit(protected.is_some());
    }
    #[cfg(feature = "selftest")]
    if case == CASE_SESSION_LAUNCHER {
        let ok = crate::programs::session_launcher::test();
        line(format_args!("session_launcher {}", if ok { "pass" } else { "fail" }));
        exit(ok);
    }
    let sec = arch::security();
    let on = |p| p == arch::Protection::On;
    line(format_args!(
        "cpu nx={} smep={} smap={} umip={} rdrand={} meltdown={} isolation={}",
        on(sec.nx), on(sec.smep), on(sec.smap), on(sec.umip), sec.hw_random, sec.meltdown, sec.isolation
    ));
    line(format_args!(
        "core_threads working={} resting={} several={} how={:?} known={} leak={} many_cores={}",
        arch::smp::online_count() - crate::sched::resting_count(), crate::sched::resting_count(), sec.threads.several, crate::sched::sharing(), sec.threads.known, sec.threads.leak, crate::sched::pages_have_cores()
    ));
    line(format_args!("user_barrier cpu={} on={} unwanted={}", sec.has_barrier, sec.barrier, arch::smp::barrier_unwanted()));
    #[cfg(target_arch = "x86_64")]
    line(format_args!("kernel_branches how={:?} for={:?} divider={:?}", arch::cpu::kernel_branches(), arch::smp::branches(), sec.divider));
    #[cfg(all(target_arch = "x86_64", feature = "selftest"))]
    line(format_args!("cpu_clock steady={} behind={} lfence_before_now={:?}", arch::cpu::has_invariant_tsc(), arch::cores_behind(), arch::cpu::lfence_state()));
    // Before anything else: the kernel stacks that exist after boot, on the
    // first core and on each of the others (`arch::BOOT_STACKS`). A stack
    // leaked by a failed core start shows here (DOS-023).
    let boot_stacks = crate::mm::stack::count();
    #[cfg(target_arch = "x86_64")]
    let watcher = usize::from(arch::iommu::watched());
    #[cfg(not(target_arch = "x86_64"))]
    let watcher = 0;
    let stacks_ok = boot_stacks == watcher + arch::BOOT_STACKS.0 + arch::BOOT_STACKS.1 * (arch::smp::online_count() - 1);
    line(format_args!("boot_stacks {} count={}", if stacks_ok { "pass" } else { "fail" }, boot_stacks));
    resources("idle");
    if case == CASE_SELFTEST || case == CASE_BOOT {
        per_thread_cost();
    }
    if let Some(crash) = crash_case() {
        match crash.expected() {
            Expected::Vector(v) => line(format_args!("crash {} expect_vector={}", crash.code(), v)),
            Expected::Reason(r) => line(format_args!("crash {} expect_reason={}", crash.code(), r.code())),
            Expected::Bug(b) => line(format_args!("crash {} expect_bug={}", crash.code(), b.code())),
        }
        crate::selftest::trigger(crash);
        // Hit ska vi aldrig komma: felet stoppades inte.
        line(format_args!("result fail reason=no_exception"));
        exit(false);
    }
    #[cfg(feature = "test-cases")]
    cases::run(case);
    #[cfg(feature = "test-support")]
    if case == CASE_JSON {
        // Utdata går till konsolen (och serieporten). Skriptet plockar ut
        // texten mellan markörerna och tolkar den som JSON.
        // Start the file service first, as a normal boot does: its disk
        // driver's console lines (q35 has an AHCI controller) then come
        // before the markers, not inside `ls --json`.
        if let Err(e) = crate::fs::start() {
            line(format_args!("json file service not started: {e:?}"));
        }
        // The user shell runs every command but `selftest`, a test of the
        // kernel itself that only the kernel runs (between the two parts,
        // so the first `log` still holds the boot event).
        let mut ok = true;
        for (i, part) in JSON_COMMANDS.split(|c| *c == "selftest").enumerate() {
            if i > 0 {
                line(format_args!("json-begin selftest"));
                selftest_json();
                line(format_args!("json-end selftest"));
            }
            ok &= crate::user_shell::script_json(part);
        }
        line(format_args!("result {}", if ok { "pass" } else { "fail" }));
        exit(ok)
    }
    // BSP:s tomgångstråd har inte kört än om testtråden aldrig väntat. När
    // den startar släpps dess startlåda (en slab-post, se
    // `sched::thread_entry`), vilket annars syns som en skillnad i
    // läckkontrollen. Låt den starta före mätningen.
    crate::sched::sleep_ms(20);
    // Room for every failed self-test's name, before the leak check's baseline.
    #[cfg(feature = "selftest")]
    FAILED.lock().reserve(crate::selftest::TESTS.len());
    let (before, slabs_before) = (usage(), mm::heap::slab_stats());
    let (passed, total) = if CASE.load(Ordering::Relaxed) == CASE_STRESS {
        stress_case()
    } else if case == CASE_BOOT {
        (0, 0)
    } else {
        // Tiden per test (monoton klocka): visar vilka tester som gör ett
        // fall långsamt, t.ex. med många kärnor i CI (DOS-035).
        let mut t0 = arch::monotonic_ns();
        if hwtest() {
            crate::println!("Hardware test: running the self-tests (a minute or two)...");
        }
        crate::selftest::run_all(&mut |test, ok| {
            #[cfg(feature = "selftest")]
            if !ok {
                FAILED.lock().push(test.id);
            }
            let now = arch::monotonic_ns();
            line(format_args!("selftest {} {} ms={}", test.id, if ok { "pass" } else { "fail" }, (now - t0) / 1_000_000));
            t0 = now;
        })
    };
    // IPC round trip between two user processes (0.5 step 5): on one core,
    // and across two when there are. Information (TCG timings are noisy),
    // but a failed measurement fails the case.
    #[cfg_attr(not(feature = "selftest"), allow(unused_mut))]
    let mut ipc_ok = true;
    #[cfg(feature = "selftest")]
    if case == CASE_SELFTEST || case == CASE_HWTEST {
        #[cfg(target_arch = "x86_64")]
        if case == CASE_HWTEST {
            speed("before");
        }
        #[cfg(target_arch = "x86_64")]
        {
            let same = crate::usertest::ipc_roundtrip_tsc(0, 0);
            let cross = if arch::smp::online_count() > 1 {
                crate::usertest::ipc_roundtrip_tsc(0, 1).map(Some)
            } else {
                Some(None)
            };
            match (same, cross) {
                (Some(same), Some(Some(cross))) => line(format_args!("ipc_roundtrip_tsc same_mean={same} cross_mean={cross}")),
                (Some(same), Some(None)) => line(format_args!("ipc_roundtrip_tsc same_mean={same}")),
                _ => {
                    line(format_args!("ipc_roundtrip_tsc fail same_cpu={same:?} cross_cpu={cross:?}"));
                    ipc_ok = false;
                }
            }
        }
        #[cfg(target_arch = "x86_64")]
        if case == CASE_HWTEST {
            // Information: the cost of the barrier each switch between two processes pays.
            match arch::smp::ibpb_cost() {
                Some((fill, ticks)) => line(format_args!(
                    "ibpb_cost tsc={ticks} ns={} rsb_fill={fill}",
                    ticks.saturating_mul(1_000_000) / arch::apic_tsc_per_ms().max(1)
                )),
                None => line(format_args!("ibpb_cost none")),
            }
        }
        {
            let [few, many, wake_few, wake_many] =
                crate::selftest::MANY_THREADS_NS.each_ref().map(|ns| ns.load(core::sync::atomic::Ordering::Relaxed));
            line(format_args!("many_threads_cost switch_ns={few}/{many} wake_ns={wake_few}/{wake_many}"));
        }
        {
            let [few, many, node_few, node_many] =
                crate::mm::memobj::MANY_OBJECTS_NS.each_ref().map(|ns| ns.load(core::sync::atomic::Ordering::Relaxed));
            line(format_args!("many_objects_cost unmap_ns={few}/{many} node_ns={node_few}/{node_many}"));
        }
        #[cfg(target_arch = "x86_64")]
        line(format_args!("fpu_switch_cost tsc={}", arch::fpu::switch_cost()));
        #[cfg(target_arch = "x86_64")]
        match crate::usertest::syscall_tsc() {
            Some(ticks) => line(format_args!("syscall_cost tsc={ticks}")),
            None => {
                line(format_args!("syscall_cost fail"));
                ipc_ok = false;
            }
        }
        // What IBRS at each entry costs, turned off and on while the kernel runs.
        #[cfg(target_arch = "x86_64")]
        if arch::cpu::kernel_branches() == arch::KernelBranches::EachEntry {
            use crate::cpu::Branches;
            let chosen = arch::smp::branches();
            for who in [Branches::Off, Branches::All, Branches::Off, Branches::All, chosen] {
                let changed = arch::smp::set_branches(who);
                let (call, ipc) = (crate::usertest::syscall_tsc(), crate::usertest::ipc_roundtrip_us(0, 0));
                line(format_args!("ibrs_cost for={who:?} changed={changed} syscall_tsc={call:?} ipc_us={ipc:?}"));
                ipc_ok &= changed && call.is_some() && ipc.is_some();
            }
        }
        let same = crate::usertest::ipc_roundtrip_us(0, 0);
        let cross = if arch::smp::online_count() > 1 { crate::usertest::ipc_roundtrip_us(0, 1).map(Some) } else { Some(None) };
        #[cfg(target_arch = "x86_64")]
        if case == CASE_HWTEST {
            speed("after");
            arch::compare_speeds();
        }
        crate::sched::sleep_ms(20);
        match (same, cross) {
            (Some((sm, sb)), Some(c)) => match c {
                Some((cm, cb)) => line(format_args!("ipc_roundtrip_us same_mean={} same_best={} cross_mean={} cross_best={} calls=1000", sm, sb, cm, cb)),
                None => line(format_args!("ipc_roundtrip_us same_mean={} same_best={} calls=1000", sm, sb)),
            },
            _ => {
                line(format_args!("ipc_roundtrip fail same_cpu={:?} cross_cpu={:?}", same, cross));
                ipc_ok = false;
            }
        }
    }
    resources("after_selftest");
    // The processes that were measured last: a thread that has left the list can still be giving back its process and that one's memory, on
    // another core (DOS-173). What has leaked does not go away here.
    crate::sched::wait_threads(before.threads, 3000);
    // The thread leaves the list before the last of what it had is given back (DOS-383). What is still there after this is a leak.
    let left = arch::monotonic_ns();
    let waited_ms = || (arch::monotonic_ns() - left) / 1_000_000;
    let mut after = usage();
    while after != before && waited_ms() < 3000 {
        crate::sched::sleep_ms(1);
        after = usage();
    }
    let waited = waited_ms();
    if waited > 0 {
        line(format_args!("leak_check waited_ms={waited}"));
    }
    if after != before {
        for (was, is) in slabs_before.iter().zip(mm::heap::slab_stats()).filter(|(was, is)| was.in_use != is.in_use) {
            line(format_args!("leak_check size={} in_use={}->{}", is.size, was.in_use, is.in_use));
        }
    }
    // Läckor: allt självtestet allokerat ska vara frigjort. Slab-sidor som
    // sparas som reserv räknas inte (de är lediga, inte läckta).
    let leak_free = after == before;
    line(format_args!(
        "leak_check {} slab_objects={}->{} heap_bytes={}->{} threads={}->{} stacks={}->{}",
        if leak_free { "pass" } else { "fail" },
        before.slab_objects, after.slab_objects, before.heap_bytes, after.heap_bytes,
        before.threads, after.threads, before.stacks, after.stacks
    ));
    // Inga varningar eller fel får ha loggats under uppstart och självtest.
    // Med parkerade kärnor ska just de två varningarna för det finnas.
    let parked_case = case == CASE_PARKED || case == CASE_AP_ALLOC;
    // The per-id counters (`event::count`), not the log: the log holds
    // only the latest of each kind, and with many CPUs the self-test produces more,
    // so a warning could be evicted and go unnoticed.
    use crate::event::EventId;
    let severe = |id: EventId| crate::event::count(id).1;
    let expected_warnings = if parked_case { severe(EventId::SmpStarted) + severe(EventId::MemoryReclaimed) } else { 0 };
    // The self-test provokes faults in programs on purpose: exactly that
    // many `USER_FAULT` must exist, no more.
    let user_faults = crate::event::count(EventId::UserFault).0;
    let mut bad_events = 0;
    for &id in EventId::ALL {
        let expected = matches!(id, EventId::UserFault | EventId::ProgramPanicked) || (parked_case && matches!(id, EventId::SmpStarted | EventId::MemoryReclaimed));
        if !expected && severe(id) > 0 {
            bad_events += severe(id);
            line(format_args!("bad_event {} count={}", id.code(), severe(id)));
        }
    }
    // Details of the unexpected ones still in the log.
    crate::event::for_each(&mut |ev| {
        use crate::event::Severity;
        let expected = matches!(ev.id, EventId::UserFault | EventId::ProgramPanicked) || (parked_case && matches!(ev.id, EventId::SmpStarted | EventId::MemoryReclaimed));
        if !expected && ev.severity as u16 >= Severity::Warning as u16 {
            line(format_args!("bad_event {} severity={}", ev.id.code(), ev.severity.code()));
            // Fälten visas så att ett fel i CI går att förstå utan omkörning.
            for (k, v) in ev.fields() {
                if let crate::event::Value::U64(n) | crate::event::Value::Addr(n) = v {
                    line(format_args!("bad_event_field {}={}", k.code(), n));
                }
            }
        }
    });
    #[cfg(feature = "selftest")]
    let faults_expected = crate::usertest::expected_user_faults();
    // No user-mode self-tests in this kernel, so no faults are provoked.
    #[cfg(not(feature = "selftest"))]
    let faults_expected = 0;
    #[cfg(feature = "selftest")]
    let panics_expected = crate::usertest::expected_user_panics();
    #[cfg(not(feature = "selftest"))]
    let panics_expected = 0;
    let panics = crate::event::count(EventId::ProgramPanicked).0;
    if panics != panics_expected {
        bad_events += 1;
        line(format_args!("bad_event PROGRAM_PANICKED count={panics} expected={panics_expected}"));
    }
    if user_faults != faults_expected {
        bad_events += 1;
        line(format_args!("bad_event USER_FAULT count={} expected={}", user_faults, faults_expected));
    }
    line(format_args!("event_check {} warnings_or_errors={}", if bad_events == 0 { "pass" } else { "fail" }, bad_events));
    // Only information: the times are noisy in QEMU without KVM (TESTING.md).
    let (avg, max, n) = crate::alarm::latency_us();
    #[cfg(feature = "selftest")]
    {
        let [half, most] = crate::alarm::most_below_us();
        line(format_args!("irq_latency_us avg={avg} max={max} samples={n} half_below={half} most_below={most}"));
    }
    #[cfg(not(feature = "selftest"))]
    line(format_args!("irq_latency_us avg={} max={} samples={}", avg, max, n));
    let mut ok = passed == total && leak_free && bad_events == 0 && stacks_ok && ipc_ok;
    if case == CASE_AP_ALLOC {
        // En kärna parkerad, de andra igång med index 0..online utan hål, och
        // inget index registrerat utan kärna.
        let online = arch::smp::online_count();
        let parked = arch::smp::parked_count();
        let contiguous = (0..online).all(|i| crate::cpu::info(i).is_some()) && crate::cpu::info(online).is_none();
        let started_ok = parked == 1 && online + parked == arch::smp::present_count() && contiguous && expected_warnings == 2;
        line(format_args!(
            "ap_alloc_check {} online={} parked={} contiguous={} expected_warnings={}",
            if started_ok { "pass" } else { "fail" }, online, parked, contiguous, expected_warnings
        ));
        ok &= started_ok;
    } else if parked_case {
        let online = arch::smp::online_count();
        let parked = arch::smp::parked_count();
        let reclaimed = mm::reclaimed_bytes();
        let parked_ok = online == crate::sync::MAX_CPUS && parked > 0 && reclaimed == 0 && expected_warnings == 2;
        line(format_args!(
            "parked_check {} online={} parked={} reclaimed_bytes={} expected_warnings={}",
            if parked_ok { "pass" } else { "fail" }, online, parked, reclaimed, expected_warnings
        ));
        ok &= parked_ok;
    }
    line(format_args!("result {} passed={} total={}", if ok { "pass" } else { "fail" }, passed, total));
    #[cfg(feature = "selftest")]
    if case == CASE_HWTEST {
        hwtest_report(ok, passed, total);
    }
    exit(ok)
}

/// `test=stress`: how many of its checks passed, and how many there are.
#[cfg(feature = "selftest")]
fn stress_case() -> (usize, usize) {
    let r = crate::selftest::stress(3000);
    line(format_args!(
        "stress {} threads={} cpus={} cpus_used={} ops={}",
        if r.ok { "pass" } else { "fail" }, r.threads, arch::smp::online_count(), r.cpus_used, r.ops
    ));
    (r.ok as usize, 1)
}

/// Not in this kernel, which `run` has refused by now: never a pass.
#[cfg(not(feature = "selftest"))]
fn stress_case() -> (usize, usize) {
    (0, 1)
}

/// The rest of the hardware test (docs/HWTEST.md), after the self-test
/// case's checks (`checks_ok`): the stress test, the machine's SMBIOS
/// identity, the USB and disk drivers (disks read-only), the shell's
/// hardware commands, and a summary to photograph. Then the normal shell,
/// to look around and scroll back (Shift+Page Up).
#[cfg(feature = "selftest")]
fn hwtest_report(checks_ok: bool, passed: usize, total: usize) -> ! {
    use crate::console::Color;
    SCREEN.store(true, Ordering::Relaxed);
    let stress = crate::selftest::stress(3000);
    line(format_args!(
        "stress {} threads={} cpus={} cpus_used={} ops={}",
        if stress.ok { "pass" } else { "fail" }, stress.threads, arch::smp::online_count(), stress.cpus_used, stress.ops
    ));
    #[cfg(target_arch = "x86_64")]
    arch::rest::report();
    let id = crate::smbios::read();
    match &id {
        Some(i) => line(format_args!(
            "hwtest smbios={}.{} vendor=\"{}\" product=\"{}\" version=\"{}\" board=\"{}\" bios=\"{}\" machine={} unique={}",
            i.version.0, i.version.1, i.vendor, i.product, i.product_version, i.board, i.bios, i.machine_id, i.unique
        )),
        None => line(format_args!("hwtest smbios=none")),
    }
    crate::fs::set_read_only_boot();
    if let Err(e) = crate::fs::start() {
        line(format_args!("hwtest file service not started: {e:?}"));
    }
    crate::user_shell::run_lines(&["hwinfo", "lsblk", "security", "irq"]);
    #[cfg(target_arch = "x86_64")]
    crate::programs::hwtest_touchpad();
    let verdict = |ok: bool| if ok { (Color::Green, "PASS") } else { (Color::Red, "FAIL") };
    crate::println!();
    crate::cprint!(Color::Bright, "==== Toren OS hardware test {} ({}) ====\n", crate::OS_VERSION, crate::OS_COMMIT);
    match &id {
        Some(i) => {
            crate::println!("Machine   {}{}", i.machine_id, if i.unique { "" } else { " (no serial number: not unique)" });
            crate::println!("Model     {} {} {}", i.vendor, i.product, i.product_version);
            crate::println!("Board     {}", i.board);
            crate::println!("BIOS      {}  (SMBIOS {}.{})", i.bios, i.version.0, i.version.1);
        }
        None => crate::println!("Machine   unknown (no SMBIOS)"),
    }
    let rows = [
        ("Selftest ", passed == total, alloc::format!("{passed}/{total}")),
        ("Checks   ", checks_ok, alloc::string::String::from("leaks, events, stacks, IPC")),
        ("Stress   ", stress.ok, alloc::format!("{} threads on {} CPUs", stress.threads, stress.cpus_used)),
    ];
    for (name, ok, detail) in &rows {
        let (color, word) = verdict(*ok);
        crate::print!("{name} ");
        crate::cprint!(color, "{word}");
        crate::println!("  {detail}");
    }
    for id in FAILED.lock().iter() {
        crate::cprint!(Color::Red, "          failed: {id}\n");
    }
    // Not a failure: the machine works, but some of its hardware data was left out.
    let (skipped, more) = crate::skipped::list();
    let skipped = skipped.iter().flatten().count() + more;
    if skipped > 0 {
        crate::cprint!(Color::Yellow, "Warnings  {skipped}  hardware data skipped, see \"Warning\" above\n");
    }
    line(format_args!("hwtest skipped={skipped}"));
    let all = checks_ok && passed == total && stress.ok;
    let (color, word) = verdict(all);
    crate::print!("Result    ");
    crate::cprint!(color, "{word}\n");
    let machine = id.as_ref().map_or("unknown", |i| i.machine_id.as_str());
    line(format_args!("hwtest result {} machine={machine}", if all { "pass" } else { "fail" }));
    crate::println!("Internal disks were read-only in this boot.");
    save_log(machine);
    // USB keyboard and mouse as a normal boot starts them, unless `nousb`: after the log,
    // whose USB storage driver needed the controller.
    if USB_ALLOWED.load(Ordering::Relaxed) {
        arch::pci::start_usb_input();
    }
    crate::user_shell::run()
}
/// The log's largest size: what the boot writes is far less.
#[cfg(feature = "selftest")]
const CAPTURE_BYTES: usize = 1 << 20;
static CAPTURING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "selftest")]
static CAPTURE: crate::sync::Mutex<alloc::vec::Vec<u8>> =
    crate::sync::Mutex::new(alloc::vec::Vec::new());

/// The hardware test's log: every console and test line from here on. The room is taken
/// now, before the self-tests' leak check counts the heap, and never grows.
#[cfg(feature = "selftest")]
fn capture_start() {
    CAPTURE.lock().reserve_exact(CAPTURE_BYTES);
    CAPTURING.store(true, Ordering::Release);
}

/// Console and test output (`console::serial_out`, [`line`]), kept for the hardware test's
/// log while it runs; past its room, dropped.
#[cfg_attr(not(feature = "selftest"), allow(unused_variables))]
pub fn capture(bytes: &[u8]) {
    if !CAPTURING.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "selftest")]
    {
        let mut log = CAPTURE.lock();
        let room = log.capacity() - log.len();
        log.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

/// The captured text without colour codes, carriage returns, backspaces and blank lines.
#[cfg(feature = "selftest")]
fn captured_text() -> alloc::vec::Vec<u8> {
    let log = CAPTURE.lock();
    let mut out = alloc::vec::Vec::with_capacity(log.len());
    let mut bytes = log.iter().copied();
    while let Some(b) = bytes.next() {
        match b {
            // CSI: ESC [ parameters, then a final byte 0x40..0x7e.
            0x1b => {
                if bytes.next() == Some(b'[') {
                    for c in bytes.by_ref() {
                        if (0x40..0x7f).contains(&c) {
                            break;
                        }
                    }
                }
            }
            b'\r' | 0x08 => {}
            // Test lines come framed in line breaks (`line`): no blank lines in the log.
            b'\n' if out.last().is_none_or(|&last| last == b'\n') => {}
            _ => out.push(b),
        }
    }
    out
}

/// Write the log to the USB stick's TOREN-LOGS partition as `<machine>-<date>-<time>.txt`.
#[cfg(feature = "selftest")]
fn save_log(machine: &str) {
    use crate::console::Color;
    if !USB_ALLOWED.load(Ordering::Relaxed) {
        CAPTURING.store(false, Ordering::Release);
        crate::cprint!(
            Color::Red,
            "Log not saved: USB is off in this boot entry. Photograph this screen.\n"
        );
        return;
    }
    let name = crate::usb_log::file_name(machine);
    crate::println!("Saving the log to the USB stick (TOREN-LOGS\\{name})...");
    let text = captured_text();
    let result = crate::usb_log::save_bytes(&name, &text);
    CAPTURING.store(false, Ordering::Release);
    match result {
        Ok(()) => crate::cprint!(
            Color::Green,
            "Log saved: TOREN-LOGS\\{name} ({} KiB)\n",
            text.len().div_ceil(1024)
        ),
        Err(e) => crate::cprint!(Color::Red, "Log not saved: {e}. Photograph this screen.\n"),
    }
}


#[derive(PartialEq, Eq, Clone, Copy)]
struct Usage {
    slab_objects: u64,
    /// Heapens använda byte utanför slab-sidorna.
    heap_bytes: u64,
    threads: usize,
    stacks: usize,
}

fn usage() -> Usage {
    let slabs = crate::mm::heap::slab_stats();
    let (_, heap_used) = crate::mm::heap::stats();
    let slab_pages: u64 = slabs.iter().map(|c| c.slabs).sum();
    Usage {
        slab_objects: slabs.iter().map(|c| c.in_use).sum(),
        heap_bytes: heap_used - slab_pages * crate::mm::PAGE_SIZE,
        threads: crate::sched::list().len(),
        stacks: crate::mm::stack::count(),
    }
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

/// Minne per kärntråd: 16 trådar som sover, mät, släpp dem och städa.
fn per_thread_cost() {
    use core::sync::atomic::AtomicBool;
    static GO: AtomicBool = AtomicBool::new(false);
    const N: u64 = 16;
    GO.store(false, Ordering::SeqCst);
    let used = || {
        let s = mm::stats();
        s.phys_total - s.phys_free
    };
    let threads = crate::sched::list().len();
    let before = used();
    let mut made = 0;
    for _ in 0..N {
        let ok = crate::sched::spawn("cost", || {
            while !GO.load(Ordering::SeqCst) {
                crate::sched::sleep_ms(10);
            }
        });
        made += ok.is_ok() as u64;
    }
    let after = used();
    GO.store(true, Ordering::SeqCst);
    let settled = crate::sched::wait_threads(threads, 2000);
    line(format_args!(
        "per_thread ram_bytes={} threads={} settled={}",
        after.saturating_sub(before) / made.max(1),
        made,
        settled
    ));
}

/// Anropas av undantagshanteraren. Gör ingenting utanför testläget.
pub fn on_exception(vector: u64, reason: Option<crate::panic::FaultReason>) {
    if !active() {
        return;
    }
    let ok = match crash_case().map(Crash::expected) {
        Some(Expected::Vector(v)) => v == vector,
        Some(Expected::Reason(r)) => reason == Some(r),
        Some(Expected::Bug(_)) => false,
        None => false, // självtestet ska inte krascha
    };
    line(format_args!("exception vector={} reason={}", vector, reason.map(|r| r.code()).unwrap_or("none")));
    last_event();
    line(format_args!("result {}", if ok { "pass" } else { "fail" }));
    exit(ok)
}

/// Anropas av panikhanteraren. En panik är underkänt i testläget, utom när
/// testfallet väntar sig just det upptäckta felet (`panic::bug`).
pub fn on_panic(info: &core::panic::PanicInfo) {
    if !active() {
        return;
    }
    line(format_args!("panic {}", info));
    let bug = crate::panic::last_bug();
    let expected = if boot_map_fault() {
        Some(crate::panic::Bug::BootMapFailed)
    } else {
        match crash_case().map(Crash::expected) {
            Some(Expected::Bug(b)) => Some(b),
            _ => None,
        }
    };
    #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
    let expected = if CASE.load(Ordering::Relaxed) == CASE_TIMER_FAILURE {
        Some(crate::panic::Bug::TimerCalibrationFailed)
    } else {
        expected
    };
    let mut ok = expected.is_some() && expected == bug;
    if let Some(b) = bug {
        line(format_args!("crash bug={}", b.code()));
    }
    // Alla andra kärnor ska ha stoppats av panik-NMI:t (DOS-021).
    let (stopped, expected_stop) = crate::panic::stop_result();
    line(format_args!("panic_stop stopped={} expected={}", stopped, expected_stop));
    match crash_case() {
        Some(Crash::PanicSmp) => {
            // Kärnan som höll konsolens lås ska stå still (räknaren ändras inte).
            let a = crate::selftest::panic_smp_counter();
            arch::smp::delay_ms(50);
            let frozen = a == crate::selftest::panic_smp_counter() && a > 0;
            line(format_args!("panic_smp holder_frozen={} stopped={}/{}", frozen, stopped, expected_stop));
            ok &= frozen && expected_stop > 0 && stopped == expected_stop;
        }
        #[cfg(all(feature = "hypervisor", feature = "selftest", target_arch = "x86_64"))]
        Some(Crash::PanicGuest) => {
            line(format_args!("panic_guest nmi_exits={}", crate::virtual_guest::vm::nmi_exits()));
            ok &= expected_stop > 0 && stopped == expected_stop;
        }
        Some(Crash::TlbTimeout) => {
            // Kärnan som inte svarade är just den med avbrott avstängda.
            let mask = arch::smp::shootdown_timeout_mask();
            line(format_args!("tlb_timeout missing={:#x}", mask));
            ok &= mask == 1 << 1;
        }
        _ => {}
    }
    line(format_args!("result {}", if ok { "pass" } else { "fail" }));
    exit(ok)
}

/// Panik under paniken: i testläget är det alltid underkänt.
pub fn on_nested_panic() {
    if active() {
        line(format_args!("result fail reason=nested_panic"));
        exit(false);
    }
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
        capture(s.as_bytes());
        for b in s.bytes() {
            arch::serial_write(b);
        }
        Ok(())
    }
}

/// En maskinläsbar rad, utan färgkoder, alltid på en egen rad.
pub(crate) fn line(args: fmt::Arguments) {
    if SCREEN.load(Ordering::Relaxed) {
        // The console mirrors to the serial port.
        crate::println!("TEST: {}", args);
        return;
    }
    // Else what a program says at the same time comes into the middle of it, and nobody finds the line (#1336).
    let _whole = crate::console::hold();
    let _ = write!(Serial, "\r\nTEST: {}\r\n", args);
}

/// `selftest --json` for `test=json`: every self-test's id and outcome
/// (an empty list in a kernel built without them).
#[cfg(feature = "test-support")]
fn selftest_json() {
    crate::json::print(&mut |j| {
        j.begin_obj().key("tests").begin_arr();
        let (passed, total) = crate::selftest::run_all(&mut |test, ok| {
            j.begin_obj().field_str("id", test.id).field_bool("ok", ok).end_obj();
        });
        j.end_arr().field_u64("passed", passed as u64).field_u64("total", total as u64);
        j.field_bool("built_in", crate::selftest::BUILT_IN).end_obj();
    });
}

/// How fast the first processor ran in its last 20 ms of work, before and after the measurements: a slow one looks like a slow kernel (#1384).
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
fn speed(when: &str) {
    let [now, start, asked] = arch::speeds(0);
    line(format_args!("cpu_speed_mhz {when} now={now} firmware={start} asked={asked} tsc={}", arch::apic_tsc_per_ms() / 1000));
}

fn exit(pass: bool) -> ! {
    arch::exit_emulator(if pass { EXIT_PASS } else { EXIT_FAIL });
    // Ingen isa-debug-exit (t.ex. riktig hårdvara): stanna.
    arch::halt()
}


#[cfg(feature = "selftest")]
static ACPI_RECLAIM: crate::sync::Mutex<Option<(crate::acpi::Info, u64)>> = crate::sync::Mutex::new(None);

#[cfg(feature = "selftest")]
pub fn record_acpi_reclaim(info: crate::acpi::Info, bytes: u64) {
    *ACPI_RECLAIM.lock() = Some((info, bytes));
    if active() {
        line(format_args!("acpi_reclaim pages={}", bytes / crate::mm::PAGE_SIZE));
    }
}

#[cfg(feature = "selftest")]
pub fn acpi_reclaim() -> Option<(crate::acpi::Info, u64)> {
    *ACPI_RECLAIM.lock()
}
