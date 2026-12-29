//! Minimal, egen implementation av Limine-bootprotokollet.
//!
//! Vi skriver det själva i stället för att dra in ett bibliotek: det är bara
//! några få strukturer, och då kan vi bygga på stabil Rust utan nightly.
//! Specifikation: https://github.com/limine-bootloader/limine-protocol

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

/// Sant när bootladdarens minne har återtagits (`mm::reclaim_bootloader`).
/// Därefter ligger Limines svar i minne som kan ha delats ut till annat.
static RECLAIMED: AtomicBool = AtomicBool::new(false);

const COMMON_MAGIC: [u64; 2] = [0xc7b1dd30df4c8b88, 0x0a82e883a194f07b];

/// En förfrågan som bootladdaren fyller i innan kärnan startar.
#[repr(C)]
pub struct Request<R: 'static> {
    id: [u64; 4],
    revision: u64,
    response: UnsafeCell<*const R>,
}

// Bootladdaren skriver svaret innan vi startar; därefter läser vi bara.
unsafe impl<R> Sync for Request<R> {}

impl<R> Request<R> {
    pub const fn new(id: [u64; 2], revision: u64) -> Self {
        Self {
            id: [COMMON_MAGIC[0], COMMON_MAGIC[1], id[0], id[1]],
            revision,
            response: UnsafeCell::new(core::ptr::null()),
        }
    }

    pub fn response(&self) -> Option<&'static R> {
        // Att läsa ett svar efter återtagningen vore att använda frigjort
        // minne. Det är alltid en bugg, så stoppa direkt i stället för att
        // läsa skräp. Använd kopiorna (`memmap()`, `bootloader()`, ...).
        assert!(!RECLAIMED.load(Ordering::Relaxed), "Limine response read after bootloader memory was reclaimed");
        let p = unsafe { core::ptr::read_volatile(self.response.get()) };
        unsafe { p.as_ref() }
    }
}

#[repr(C)]
pub struct BaseRevision(UnsafeCell<[u64; 3]>);
unsafe impl Sync for BaseRevision {}

impl BaseRevision {
    pub const fn new(rev: u64) -> Self {
        Self(UnsafeCell::new([0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, rev]))
    }
    /// Limine nollställer sista ordet om revisionen stöds.
    pub fn is_supported(&self) -> bool {
        unsafe { core::ptr::read_volatile(&(*self.0.get())[2]) == 0 }
    }
}

#[repr(C)]
pub struct Marker<const N: usize>([u64; N]);

// ---- Svarstyper ----

#[repr(C)]
pub struct BootloaderInfo {
    pub revision: u64,
    name: *const c_char,
    version: *const c_char,
}

impl BootloaderInfo {
    pub fn name(&self) -> &str {
        unsafe { CStr::from_ptr(self.name).to_str().unwrap_or("?") }
    }
    pub fn version(&self) -> &str {
        unsafe { CStr::from_ptr(self.version).to_str().unwrap_or("?") }
    }
}

#[repr(C)]
pub struct Framebuffer {
    pub address: *mut u8,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    pub bpp: u16,
    pub memory_model: u8,
    pub red_mask_size: u8,
    pub red_mask_shift: u8,
    pub green_mask_size: u8,
    pub green_mask_shift: u8,
    pub blue_mask_size: u8,
    pub blue_mask_shift: u8,
    _unused: [u8; 7],
    edid_size: u64,
    edid: *const u8,
}

impl Framebuffer {
    /// The panel's physical size in whole centimetres from its EDID
    /// (base block bytes 21 and 22), or (0, 0) when the firmware gave no
    /// valid EDID or the display reports only an aspect ratio (a projector).
    /// Read during early boot, while bootloader memory is still mapped.
    pub fn edid_size_cm(&self) -> (u8, u8) {
        const HEADER: [u8; 8] = [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0];
        if self.edid.is_null() || self.edid_size < 128 {
            return (0, 0);
        }
        // SAFETY: Limine reports `edid_size` readable bytes at `edid` (an
        // HHDM address in bootloader-reclaimable memory, not yet reclaimed).
        let block = unsafe { core::slice::from_raw_parts(self.edid, 128) };
        let sum = block.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        if block[..8] != HEADER || sum != 0 || block[21] == 0 || block[22] == 0 {
            return (0, 0);
        }
        (block[21], block[22])
    }
}

#[repr(C)]
pub struct FramebufferResponse {
    pub revision: u64,
    count: u64,
    framebuffers: *const *const Framebuffer,
}

impl FramebufferResponse {
    pub fn count(&self) -> u64 {
        self.count
    }

    pub fn first(&self) -> Option<&'static Framebuffer> {
        if self.count == 0 {
            return None;
        }
        unsafe { (*self.framebuffers).as_ref() }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemmapEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

pub const MEMMAP_USABLE: u64 = 0;
pub const MEMMAP_RESERVED: u64 = 1;
pub const MEMMAP_ACPI_RECLAIMABLE: u64 = 2;
pub const MEMMAP_BAD_MEMORY: u64 = 4;
pub const MEMMAP_BOOTLOADER_RECLAIMABLE: u64 = 5;
pub const MEMMAP_EXECUTABLE_AND_MODULES: u64 = 6;
pub const MEMMAP_FRAMEBUFFER: u64 = 7;
/// Firmware tables and code that the boot loader maps too (base revision 4 and later).
#[cfg(target_arch = "aarch64")]
pub const MEMMAP_RESERVED_MAPPED: u64 = 8;

#[repr(C)]
pub struct MemmapResponse {
    pub revision: u64,
    count: u64,
    entries: *const *const MemmapEntry,
}

impl MemmapResponse {
    pub fn entries(&self) -> impl Iterator<Item = &'static MemmapEntry> + Clone {
        let (n, p) = (self.count as usize, self.entries);
        (0..n).filter_map(move |i| unsafe { (*p.add(i)).as_ref() })
    }
}

#[repr(C)]
pub struct CmdlineResponse {
    pub revision: u64,
    cmdline: *const c_char,
}

impl CmdlineResponse {
    pub fn cmdline(&self) -> &str {
        if self.cmdline.is_null() {
            return "";
        }
        unsafe { CStr::from_ptr(self.cmdline).to_str().unwrap_or("") }
    }
}

#[repr(C)]
pub struct ModuleResponse {
    pub revision: u64,
    count: u64,
    modules: *const *const File,
}

/// `struct limine_file`, as far as the kernel reads it.
#[repr(C)]
pub struct File {
    pub revision: u64,
    address: *const u8,
    size: u64,
    path: *const c_char,
    string: *const c_char,
    media_type: u32,
    _unused: u32,
    _tftp: [u32; 2],
    partition_index: u32,
    mbr_disk_id: u32,
    gpt_disk_uuid: [u8; 16],
    /// The GUID of the GPT partition the file was read from, in the table's byte order; zero
    /// without one.
    gpt_part_uuid: [u8; 16],
}

#[repr(C)]
pub struct ExecutableFileResponse {
    pub revision: u64,
    file: *const File,
}

impl ModuleResponse {
    pub fn files(&self) -> impl Iterator<Item = &'static File> {
        let (n, p) = (self.count as usize, self.modules);
        (0..n).filter_map(move |i| unsafe { (*p.add(i)).as_ref() })
    }
}

impl File {
    fn text(p: *const c_char) -> &'static str {
        if p.is_null() {
            return "";
        }
        // SAFETY: Limine gives 0-terminated strings that live until the
        // bootloader memory is reclaimed; they are copied before that.
        unsafe { CStr::from_ptr(p).to_str().unwrap_or("") }
    }
}

#[repr(C)]
pub struct ExecutableAddressResponse {
    pub revision: u64,
    pub physical_base: u64,
    pub virtual_base: u64,
}

/// ACPI:s startpekare. OBS: i basrevision 3 är adressen fysisk, i andra
/// revisioner virtuell. `acpi.rs` hanterar båda.
#[repr(C)]
pub struct RsdpResponse {
    pub revision: u64,
    pub address: u64,
}

#[repr(C)]
pub struct HhdmResponse {
    pub revision: u64,
    pub offset: u64,
}

/// Information om en processorkärna . Ligger i bootladdarens minne.
#[repr(C)]
pub struct MpInfo {
    pub processor_id: u32,
    #[cfg(target_arch = "x86_64")]
    pub lapic_id: u32,
    #[cfg(target_arch = "aarch64")]
    reserved1: u32,
    /// The affinity fields of the core's MPIDR_EL1.
    #[cfg(target_arch = "aarch64")]
    pub mpidr: u64,
    reserved: u64,
    /// Skriv en adress hit (release) så hoppar den väntande kärnan dit, med
    /// en pekare till sin `MpInfo` i rdi (x0).
    pub goto_address: core::sync::atomic::AtomicU64,
    pub extra_argument: core::sync::atomic::AtomicU64,
}

#[repr(C)]
pub struct MpResponse {
    pub revision: u64,
    #[cfg(target_arch = "x86_64")]
    pub flags: u32,
    #[cfg(target_arch = "x86_64")]
    pub bsp_lapic_id: u32,
    #[cfg(target_arch = "aarch64")]
    pub flags: u64,
    #[cfg(target_arch = "aarch64")]
    pub bsp_mpidr: u64,
    count: u64,
    cpus: *const *const MpInfo,
}

impl MpResponse {
    pub fn cpus(&self) -> impl Iterator<Item = &'static MpInfo> {
        let (n, p) = (self.count as usize, self.cpus);
        (0..n).filter_map(move |i| unsafe { (*p.add(i)).as_ref() })
    }
}

/// MP-förfrågan har ett extra fält (flaggor) efter svaret.
#[repr(C)]
pub struct MpRequest {
    pub request: Request<MpResponse>,
    /// Bit 0 = be om x2APIC. Vi använder xAPIC (MMIO), så 0.
    flags: u64,
}

// ---- Själva förfrågningarna, placerade i en egen sektion som Limine söker igenom ----

#[used]
#[unsafe(link_section = ".limine_requests_start")]
static START: Marker<4> = Marker([
    0xf6b8f4b39de7d1ae,
    0xfab91a6940fcb9cf,
    0x785c6ed015d3e316,
    0x181e920a7852b9d9,
]);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static BASE_REVISION: BaseRevision = BaseRevision::new(REVISION);

/// The protocol version we ask for. Limine 11 refuses anything below 6 on aarch64.
pub const REVISION: u64 = if cfg!(target_arch = "aarch64") { 6 } else { 3 };

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static BOOTLOADER_INFO: Request<BootloaderInfo> =
    Request::new([0xf55038d8e2a1202f, 0x279426fcf5f59740], 0);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static FRAMEBUFFER: Request<FramebufferResponse> =
    Request::new([0x9d5827dcd881dd75, 0xa3148604f6fab11b], 0);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MEMMAP: Request<MemmapResponse> =
    Request::new([0x67cf3d9d378a806f, 0xe304acdfc50c3c62], 0);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static HHDM: Request<HhdmResponse> =
    Request::new([0x48dcf1cb8ad2b852, 0x63984e959a98244b], 0);

/// Var kärnan faktiskt hamnade (fysiskt och virtuellt). Behövs för egna
/// sidtabeller, och visar att KASLR fungerar.
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static EXECUTABLE_ADDRESS: Request<ExecutableAddressResponse> =
    Request::new([0x71ba76863cc55f63, 0xb2644a48c516a487], 0);

/// The kernel's own file: which partition the running system was started from (ADR-0058).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static EXECUTABLE_FILE: Request<ExecutableFileResponse> =
    Request::new([0xad97e90e83f1ed67, 0x31eb5d1c5ff23b69], 0);

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static RSDP: Request<RsdpResponse> = Request::new([0xc5e77b6b397e7b43, 0x27637845accdcf3c], 0);

/// Övriga processorkärnor (SMP). De väntar i bootladdarens minne tills de
/// får en adress att hoppa till (`arch::smp`).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MP: MpRequest =
    MpRequest { request: Request::new([0x95a67b819a1b857e, 0xa0b61b723b6a73e0], 0), flags: 0 };

/// Kärnans kommandorad (`cmdline:` i limine.conf).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static CMDLINE: Request<CmdlineResponse> =
    Request::new([0x4b161536e598651e, 0xb390ad4a2f1f303a], 0);

/// Boot modules: the user programs listed with `module_path` in
/// limine.conf (`programs.rs` starts them by name).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static MODULES: Request<ModuleResponse> = Request::new([0x3e7e279702be32af, 0xca1c4f3bd1280cee], 0);

/// BIOS or UEFI: `hwinfo` shows it in hardware reports.
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static FIRMWARE_TYPE: Request<FirmwareTypeResponse> =
    Request::new([0x8c2f75d90bef28a8, 0x7045a4688eac00c3], 0);

/// The SMBIOS entry points, for the hardware test's machine name (`smbios.rs`).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static SMBIOS: Request<SmbiosResponse> = Request::new([0x9e9046f11e095391, 0xaa4a520fefbde5ee], 0);

/// The firmware's system table, for the settings that `boot/selector` hands over (`boot_table.rs`).
#[cfg(target_arch = "x86_64")]
#[used]
#[unsafe(link_section = ".limine_requests")]
static EFI_SYSTEM_TABLE: Request<EfiSystemTableResponse> = Request::new([0x5ceba5163eaaf6d6, 0x0a6981610cf65fcc], 0);

/// A physical address in base revision 3.
#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct EfiSystemTableResponse {
    revision: u64,
    address: u64,
}

/// Physical addresses in base revision 3; 0 when that entry point is missing.
#[repr(C)]
pub struct SmbiosResponse {
    pub revision: u64,
    pub entry_32: u64,
    pub entry_64: u64,
}

#[repr(C)]
pub struct FirmwareTypeResponse {
    pub revision: u64,
    pub firmware_type: u64,
}

/// The firmware Limine was started from.
#[derive(Clone, Copy)]
pub enum Firmware {
    Bios,
    Uefi32,
    Uefi64,
    Other,
}

#[used]
#[unsafe(link_section = ".limine_requests_end")]
static END: Marker<2> = Marker([0xadc0e0531bb10d03, 0x9572709f31764c62]);

// ---- Kopior som överlever återtagningen ----

/// Det kärnan behöver från Limine efter uppstarten, kopierat till kärnans heap.
struct Kept {
    bootloader: Option<(alloc::string::String, alloc::string::String)>,
    memmap: alloc::vec::Vec<MemmapEntry>,
    executable: Option<(u64, u64)>,
    modules: alloc::vec::Vec<Module>,
    firmware: Option<Firmware>,
    smbios: Option<(u64, u64)>,
    partition: Option<[u8; 16]>,
    disk: [u8; 16],
    boot_conf: Option<[u8; crate::boot_table::SIZE]>,
}

/// A boot module: a file Limine loaded next to the kernel. Its bytes stay
/// where Limine put them (memory of the kind "executable and modules",
/// never reclaimed and mapped read-only in the HHDM).
pub struct Module {
    /// The file name without directories, e.g. `elftest` for
    /// `/boot/user/elftest`.
    pub name: alloc::string::String,
    phys: u64,
    size: u64,
}

impl Module {
    pub fn bytes(&self) -> &'static [u8] {
        // SAFETY: checked in `copy_modules` to lie inside one memory-map
        // entry of the kind "executable and modules", which the kernel maps
        // read-only in the HHDM for its whole lifetime and never frees.
        unsafe { core::slice::from_raw_parts(crate::mm::phys_to_virt(self.phys), self.size as usize) }
    }
}

/// Copy the module list. What is left out is noted.
fn copy_modules() -> alloc::vec::Vec<Module> {
    let Some(r) = MODULES.response() else { return alloc::vec::Vec::new() };
    let modules = usable_modules();
    crate::skipped::note("boot modules", r.count, modules.len() as u64, "outside the modules' memory, empty or no name");
    modules
}

/// The modules in the bootloader's answer, without those that do not lie wholly in an "executable and modules" region or
/// have no name: the kernel would otherwise read memory it does not own.
fn usable_modules() -> alloc::vec::Vec<Module> {
    let Some(r) = MODULES.response() else { return alloc::vec::Vec::new() };
    let hhdm = crate::mm::hhdm_offset();
    let regions: alloc::vec::Vec<MemmapEntry> =
        MEMMAP.response().map(|m| m.entries().filter(|e| e.kind == MEMMAP_EXECUTABLE_AND_MODULES).copied().collect()).unwrap_or_default();
    r.files()
        .filter_map(|f| {
            let phys = (f.address as u64).checked_sub(hhdm)?;
            let end = phys.checked_add(f.size)?;
            let inside = regions.iter().any(|e| e.base <= phys && e.base.checked_add(e.length).is_some_and(|re| end <= re));
            let name = File::text(f.path).rsplit('/').next().unwrap_or("");
            (inside && f.size > 0 && !name.is_empty()).then(|| Module { name: name.into(), phys, size: f.size })
        })
        .collect()
}

/// `toren/boot.conf` from the UEFI configuration table, for a start with Secure Boot on.
fn boot_conf_table() -> Option<[u8; crate::boot_table::SIZE]> {
    #[cfg(target_arch = "x86_64")]
    {
        // The tables are laid out like this only in 64-bit firmware.
        FIRMWARE_TYPE.response().filter(|f| f.firmware_type == 2)?;
        let system = EFI_SYSTEM_TABLE.response()?.address;
        let map: alloc::vec::Vec<MemmapEntry> = MEMMAP.response()?.entries().copied().collect();
        crate::boot_table::read(system, &map)
    }
    #[cfg(not(target_arch = "x86_64"))]
    None
}

static KEPT: AtomicPtr<Kept> = AtomicPtr::new(core::ptr::null_mut());

fn kept() -> Option<&'static Kept> {
    // SAFETY: sätts en gång (Box::leak) och ändras aldrig efter det.
    unsafe { KEPT.load(Ordering::Acquire).as_ref() }
}

/// Kopiera svaren och markera dem som oanvändbara. Anropas av
/// `mm::reclaim_bootloader` precis innan minnet lämnas till allokatorn.
pub fn keep_and_release() -> &'static [MemmapEntry] {
    // SAFETY: Limine's pointer to a complete `limine_file` in its own memory, which is not
    // reclaimed yet.
    let kernel = EXECUTABLE_FILE.response().and_then(|r| unsafe { r.file.as_ref() });
    let k = alloc::boxed::Box::new(Kept {
        bootloader: BOOTLOADER_INFO.response().map(|b| (b.name().into(), b.version().into())),
        memmap: MEMMAP.response().map(|m| crate::mm::allocator_boot_map(m).collect()).unwrap_or_default(),
        executable: EXECUTABLE_ADDRESS.response().map(|e| (e.physical_base, e.virtual_base)),
        modules: copy_modules(),
        firmware: FIRMWARE_TYPE.response().map(|f| match f.firmware_type {
            0 => Firmware::Bios,
            1 => Firmware::Uefi32,
            2 => Firmware::Uefi64,
            _ => Firmware::Other,
        }),
        smbios: SMBIOS.response().map(|r| (r.entry_32, r.entry_64)),
        partition: kernel.map(|f| f.gpt_part_uuid).filter(|guid| *guid != [0; 16]),
        disk: kernel.map_or([0; 16], |f| f.gpt_disk_uuid),
        boot_conf: boot_conf_table(),
    });
    KEPT.store(alloc::boxed::Box::leak(k), Ordering::Release);
    RECLAIMED.store(true, Ordering::Release);
    memmap()
}

pub fn reclaimed() -> bool {
    RECLAIMED.load(Ordering::Relaxed)
}

/// Minneskartan (kopian efter återtagningen, annars Limines svar).
pub fn memmap() -> &'static [MemmapEntry] {
    match kept() {
        Some(k) => &k.memmap,
        None => &[],
    }
}

/// (namn, version)
pub fn bootloader() -> Option<(&'static str, &'static str)> {
    kept()?.bootloader.as_ref().map(|(n, v)| (n.as_str(), v.as_str()))
}

/// (fysisk, virtuell) startadress för kärnan.
pub fn executable_address() -> Option<(u64, u64)> {
    kept()?.executable
}

/// The firmware type, if the bootloader reported it.
pub fn firmware() -> Option<Firmware> {
    kept()?.firmware
}

/// The SMBIOS entry points (32-bit, 64-bit), physical; 0 for a missing one.
#[cfg_attr(not(feature = "selftest"), allow(dead_code))]
pub fn smbios() -> Option<(u64, u64)> {
    kept()?.smbios
}

/// The GUID of the GPT partition the kernel was read from, in the table's byte order.
pub fn boot_partition() -> Option<[u8; 16]> {
    kept()?.partition
}

/// The GUID in the partition table of the disk or stick that the kernel was read from, in the
/// table's byte order. Zero: unknown, as from a CD.
pub fn boot_disk() -> [u8; 16] {
    kept().map_or([0; 16], |kept| kept.disk)
}

/// `toren/boot.conf`: the boot module, or what the UEFI configuration table held.
pub fn boot_conf() -> Option<&'static [u8]> {
    let module = modules().iter().find(|m| m.name == "boot.conf").map(Module::bytes);
    module.or_else(|| kept()?.boot_conf.as_ref().map(|bytes| &bytes[..]))
}

/// What `read` finds in `toren/boot.conf` before the answers are kept ([`boot_conf`]).
pub fn early_boot_conf<T>(read: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    match usable_modules().iter().find(|m| m.name == "boot.conf") {
        Some(module) => read(module.bytes()),
        None => read(&boot_conf_table()?),
    }
}

/// The boot modules (empty before the bootloader memory is reclaimed).
pub fn modules() -> &'static [Module] {
    match kept() {
        Some(k) => &k.modules,
        None => &[],
    }
}
