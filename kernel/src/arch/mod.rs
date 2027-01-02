//! Arkitekturlagret.
//!
//! Allt som skiljer mellan processorarkitekturer bor här bakom samma
//! uppsättning funktioner. Resten av kärnan (konsol, skal, ...) vet inte
//! vilken CPU den kör på. Varje arkitektur måste exportera:
//!
//! - `NAME`                     arkitekturens namn
//! - `init()`                   tidig init (seriell port, avbrottstabell, ...)
//! - `serial_write(u8)`         skriv en byte till seriekonsolen
//! - `raw_input() -> Option<RawInput>`, `decode_key(u8) -> Option<Key>`,
//!   `decode_key_event(bool, u8) -> Option<Key>` (a whole key, no prefix state),
//!   `poll_serial_key() -> Option<Key>`  indata utan att blockera (routas av `crate::input`)
//! - `halt() -> !`              stoppa CPU:n för gott
//! - `stop_drivers()`, `reboot() -> !`, `poweroff() -> !` (through `crate::power`)
//! - `exit_emulator(u8)`         avsluta QEMU med testutfall (testläget)
//! - `rtc() -> Option<DateTime>`  realtidsklockan
//! - `cpu_model(&mut [u8; 48]) -> &str`
//! - `set_keymap(Keymap)`, `keymap() -> Keymap`, `num_lock() -> bool`
//! - `trigger_exception()`      för kommandot `crash`
//! - `init_late(&acpi::Info)`   avbrott och timer, efter minneshanteringen
//! - `wait_for_interrupt()`     sov tills något händer
//! - `interrupts_disable() -> bool`, `interrupts_restore(bool)`, `interrupts_enabled()`
//!   (för `sync`, som sköter nästlingen)
//! - `cpu_index() -> usize`     den här CPU:ns index (0 = BSP), unikt per kärna och
//!                              mindre än `sync::MAX_CPUS` (fler kärnor startas inte)
//! - `context::{switch, init_stack, enable_interrupts}`  (trådar)
//! - `fpu::State::{initial, save, load}`  a user thread's floating-point and SIMD registers
//! - `switch_stack(top, f)`     byt till kärnans egen stack
//! - `random_u64()`, `read_fault_address()`, `security()`
//! - `hw_seed(&mut [u64]) -> usize`, `cycle_counter() -> u64`  (for `crate::entropy`)
//! - `paging::{init, map, unmap, translate, page_rights, audit, stats}`

mod keymap;
pub(crate) mod pci;
mod pci_ahci;
pub(crate) mod pci_dma;
#[cfg(target_arch = "x86_64")]
mod pci_ehci;
mod pci_gem;
mod pci_irq;
mod pci_lpss;
mod pci_nvme;
mod pci_sdhci;
mod pci_virtio;
mod pci_xhci;
mod ring;
pub mod serial_line;
mod serial_keys;

pub use self::keymap::*;

#[cfg(target_arch = "x86_64")]
mod x86_64;
#[cfg(target_arch = "x86_64")]
pub use self::x86_64::*;

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(target_arch = "aarch64")]
pub use self::aarch64::*;

/// One raw input byte, before `crate::input` decides whether the console or
/// the program owning the screen gets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(target_arch = "aarch64", allow(dead_code))]
pub enum RawInput {
    /// A keyboard scancode byte (set 1, `0xE0` prefixes included).
    Key(u8),
    /// A byte of a PS/2 mouse packet.
    Mouse(u8),
}

/// En tangenttryckning, oberoende av om den kom från PS/2 eller seriell port.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(target_arch = "aarch64", allow(dead_code))] // PS/2-only keys
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    CtrlC,
    CtrlD,
    CtrlL,
    /// Ctrl with another letter, `a` to `z`.
    Ctrl(char),
    Escape,
    Home,
    End,
    Insert,
    Delete,
    /// Console scrollback (`crate::console::scroll_key`): one page back.
    PageUp,
    /// One page forward, towards the live screen.
    PageDown,
    /// Scroll Lock or Pause: freeze the console view or let it follow again.
    Freeze,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keymap {
    Se,
    Us,
}

impl Keymap {
    pub const ALL: &[Keymap] = &[Keymap::Se, Keymap::Us];

    /// Koder enligt landsnamn (som DOS `keyb` och Linux `loadkeys`), inte språk:
    /// layout och språk är olika inställningar.
    pub fn code(self) -> &'static str {
        match self {
            Keymap::Se => "se",
            Keymap::Us => "us",
        }
    }

    pub fn from_code(code: &str) -> Option<Keymap> {
        Keymap::ALL.iter().copied().find(|k| k.code().eq_ignore_ascii_case(code))
    }
}

/// Status för ett hårdvaruskydd.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Protection {
    On,
    /// Processorn har inte funktionen.
    Unsupported,
}

/// The threads of one core (SMT, DOS-267).
#[derive(Clone, Copy, Debug)]
pub struct Threads {
    /// Some core has several.
    pub several: bool,
    /// The CPU says which threads share a core.
    pub known: bool,
    /// They can read what the other one works with (`cpu::threads_leak`).
    pub leak: bool,
}

/// How the kernel keeps a program from steering its indirect branches (Spectre v2, CVE-2017-5715, DOS-303).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelBranches {
    /// Not looked at yet.
    #[cfg_attr(target_arch = "x86_64", expect(dead_code, reason = "x86-64 looks"))]
    Unknown = 0,
    /// The CPU has nothing that is used for it.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Open = 1,
    /// IBRS at each way in from the programs that `crate::cpu::Branches` names, and off again on the way out.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    EachEntry = 2,
    /// The CPU keeps them apart by itself, once it is told to (enhanced or automatic IBRS).
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Always = 3,
}

/// Whether a program can find what others left in the CPU's buffers (MDS, TAA, MMIO Stale Data, RFDS, TSA).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffers {
    /// Not looked at yet, or a CPU from neither Intel nor AMD.
    Unknown = 0,
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Unneeded = 1,
    /// It could, so they are cleared before each program goes on (`VERW`).
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Cleared = 2,
    /// It can: the CPU needs newer microcode, which comes with the computer's firmware.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Left = 3,
}

/// Whether a program can find what is left of another's divisions (CVE-2025-54505). A later one is worse: the CPUs report the worst of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divider {
    /// Not looked at.
    Unknown = 0,
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Unneeded = 1,
    /// It could, so the processor is told to leave nothing.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Prevented = 2,
    /// It can: in a virtual machine that is up to the host.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code, reason = "only x86-64 looks yet"))]
    Left = 3,
}

/// Vilka skydd processorn har och som är påslagna (för `security`).
#[derive(Clone, Copy, Debug)]
pub struct Security {
    pub nx: Protection,
    pub kernel_wp: Protection,
    pub smep: Protection,
    pub smap: Protection,
    pub umip: Protection,
    /// The CPU lets programs read the kernel's memory if it is mapped
    /// (Meltdown), and whether they run without it for that reason.
    pub meltdown: bool,
    pub isolation: bool,
    pub threads: Threads,
    /// The CPU has the barrier between programs (IBPB), and it is used: always, unless the user has turned it off.
    pub has_barrier: bool,
    pub barrier: bool,
    pub branches: KernelBranches,
    pub buffers: Buffers,
    pub divider: Divider,
    pub hw_random: bool,
    /// Minneskryptering som CPU:n stöder (inte påslagen av oss än).
    pub mem_encryption: Option<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}
