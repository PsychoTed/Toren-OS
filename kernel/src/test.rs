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
//! Two kernels: the self-tests are only built in with the cargo feature
//! `selftest`. `make test` runs every case on that kernel and the boot,
//! JSON and crash cases on the release kernel too (docs/TESTING.md, "Two
//! kernels"). The first line says which kernel it is (`build selftest=`), and
//! a case that needs the self-tests fails on a kernel without them.
//!
//! Raderna på serieporten är avsiktligt oöversatta (de läses av skript).

use crate::selftest::{Crash, Expected};
use crate::{arch, mm};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU8, Ordering};

/// 0 = inget testläge, 1 = självtest, 2 = JSON, 3 = stress, 4 = parkerade
/// kärnor, 5.. = krasch nummer (värde - 5) i `Crash::ALL`.
static CASE: AtomicU8 = AtomicU8::new(0);
const CASE_SELFTEST: u8 = 1;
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
const CASE_USB_KEYBOARD_SHELL: u8 = 238;
/// The file service: TFS in RAM through `tfs-server` and `tfs-client`.
const CASE_TFS: u8 = 237;
/// The file service on a virtio-blk disk, across two boots (tests/run.sh).
const CASE_TFS_DISK: u8 = 235;
const CASE_INSTALL: u8 = 232;
/// An encrypted pool on a virtio-blk disk unlocked at boot by `unlock`
/// (tests/run.sh makes the disk): with the password, or the recovery key.
const CASE_TFS_UNLOCK: u8 = 228;
const CASE_TFS_UNLOCK_RECOVERY: u8 = 227;
/// `shutdown` with the file service on a disk, across two boots (tests/run.sh).
const CASE_POWEROFF: u8 = 231;
/// `reboot`: the ACPI reset register restarts the machine (tests/run.sh).
const CASE_REBOOT: u8 = 230;
/// The shell in user mode (`crate::user_shell`): typed lines and output.
const CASE_USER_SHELL: u8 = 229;
/// Foreign file systems on the disk's other partitions through `fsread` (tests/run.sh makes
/// the disk): a GPT disk with a Toren partition, and an MBR disk with logical partitions.
const CASE_FOREIGN_FS: u8 = 226;
const CASE_FOREIGN_FS_MBR: u8 = 225;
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
#[cfg(feature = "selftest")]
const CASE_PCI_DEVICE_LEGACY: u8 = 239;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_TIMER_FAILURE: u8 = 247;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_AMD_RSB_FILL: u8 = 246;
#[cfg(feature = "selftest")]
const CASE_PCI_DEVICE: u8 = 245;
#[cfg(feature = "selftest")]
const CASE_XHCI_DRIVER: u8 = 244;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_HIGH_MEMORY: u8 = 243;
#[cfg(all(feature = "selftest", target_arch = "x86_64"))]
const CASE_SPARSE_MEMORY: u8 = 242;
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
        "json" => CASE_JSON,
        "stress" => CASE_STRESS,
        "parked" => CASE_PARKED,
        #[cfg(feature = "selftest")]
        "hwtest" => CASE_HWTEST,
        #[cfg(feature = "selftest")]
        "session_launcher" => CASE_SESSION_LAUNCHER,
        #[cfg(all(feature = "selftest", target_arch = "x86_64"))]
        "amd_rsb_fill" => CASE_AMD_RSB_FILL,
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
        "boot_map_fail" => CASE_BOOT_MAP,
        "tfs" => CASE_TFS,
        "tfs_disk" => CASE_TFS_DISK,
        "tfs_unlock" => CASE_TFS_UNLOCK,
        "tfs_unlock_recovery" => CASE_TFS_UNLOCK_RECOVERY,
        "poweroff" => CASE_POWEROFF,
        "reboot" => CASE_REBOOT,
        "user_shell" => CASE_USER_SHELL,
        "foreign_fs" => CASE_FOREIGN_FS,
        "foreign_fs_mbr" => CASE_FOREIGN_FS_MBR,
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
            CASE_INSTALL
        }
        "ap_alloc_fail" => CASE_AP_ALLOC,
        "boot" => CASE_BOOT,
        "usb_keyboard_boot" => CASE_USB_KEYBOARD_BOOT,
        "usb_keyboard_shell" => CASE_USB_KEYBOARD_SHELL,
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
    line(format_args!("build selftest={} tests={}", crate::selftest::BUILT_IN as u8, crate::selftest::TESTS.len()));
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
    if case == CASE_USB_KEYBOARD_SHELL {
        exit(usb_keyboard_shell());
    }
    let needs_selftests = matches!(case, CASE_SELFTEST | CASE_PARKED | CASE_AP_ALLOC);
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
    // Before anything else: the kernel stacks that exist after boot, on the
    // first core and on each of the others (`arch::BOOT_STACKS`). A stack
    // leaked by a failed core start shows here (DOS-023).
    let boot_stacks = crate::mm::stack::count();
    let stacks_ok = boot_stacks == arch::BOOT_STACKS.0 + arch::BOOT_STACKS.1 * (arch::smp::online_count() - 1);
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
    if case == CASE_TFS {
        exit(tfs_case());
    }
    if case == CASE_TFS_DISK {
        exit(tfs_disk_case());
    }
    if case == CASE_USER_SHELL {
        exit(crate::user_shell::test_case());
    }
    if case == CASE_FOREIGN_FS || case == CASE_FOREIGN_FS_MBR {
        exit(foreign_fs_case(case == CASE_FOREIGN_FS_MBR));
    }
    if case == CASE_TFS_UNLOCK || case == CASE_TFS_UNLOCK_RECOVERY {
        exit(tfs_unlock_case(case == CASE_TFS_UNLOCK_RECOVERY));
    }
    if case == CASE_INSTALL {
        exit(install_case());
    }
    if case == CASE_POWEROFF {
        exit(poweroff_case());
    }
    if case == CASE_REBOOT {
        // As a normal boot: the file service runs, and `reboot` stops it.
        if let Err(e) = crate::fs::start() {
            line(format_args!("reboot file service not started: {e:?}"));
        }
        line(format_args!("reboot requested"));
        crate::user_shell::run_lines(&["reboot"]);
        line(format_args!("result fail reason=still_running"));
        exit(false);
    }
    if CASE.load(Ordering::Relaxed) == CASE_JSON {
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
    let before = usage();
    let (passed, total) = if CASE.load(Ordering::Relaxed) == CASE_STRESS {
        let r = crate::selftest::stress(3000);
        line(format_args!(
            "stress {} threads={} cpus={} cpus_used={} ops={}",
            if r.ok { "pass" } else { "fail" }, r.threads, arch::smp::online_count(), r.cpus_used, r.ops
        ));
        (r.ok as usize, 1)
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
        let same = crate::usertest::ipc_roundtrip_us(0, 0);
        let cross = if arch::smp::online_count() > 1 { crate::usertest::ipc_roundtrip_us(0, 1).map(Some) } else { Some(None) };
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
    let after = usage();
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
    if let Some((avg, max, n)) = arch::timer_latency_us() {
        // Bara information: TCG ger brusiga tider (se TESTING.md).
        line(format_args!("irq_latency_us avg={} max={} samples={}", avg, max, n));
    }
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
    let _ = write!(Serial, "\r\nTEST: {}\r\n", args);
}

/// The default-boot USB keyboard: start the persistent driver as a normal
/// boot does, then read console keys the way the shell does until Enter.
/// tests/xhci_input.py types "toren", Shift+a, holds k (key repeat),
/// unplugs and plugs the keyboard back in, then types "ok" and Enter. Then
/// the test takes the screen, as the compositor would, and the script
/// moves the USB mouse and clicks: pointer events reach the owner's queue.
fn usb_keyboard_shell() -> bool {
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
        ("ls /", 0, "1 file(s), 0 dir(s)"),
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

/// `selftest --json` for `test=json`: every self-test's id and outcome
/// (an empty list in a kernel built without them).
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
