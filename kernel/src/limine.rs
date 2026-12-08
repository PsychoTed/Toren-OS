//! Minimal, egen implementation av Limine-bootprotokollet.
//!
//! Vi skriver det själva i stället för att dra in ett bibliotek: det är bara
//! några få strukturer, och då kan vi bygga på stabil Rust utan nightly.
//! Specifikation: https://github.com/limine-bootloader/limine-protocol

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};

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
    const fn new(id: [u64; 2], revision: u64) -> Self {
        Self {
            id: [COMMON_MAGIC[0], COMMON_MAGIC[1], id[0], id[1]],
            revision,
            response: UnsafeCell::new(core::ptr::null()),
        }
    }

    pub fn response(&self) -> Option<&'static R> {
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
    _edid_size: u64,
    _edid: *const u8,
}

#[repr(C)]
pub struct FramebufferResponse {
    pub revision: u64,
    count: u64,
    framebuffers: *const *const Framebuffer,
}

impl FramebufferResponse {

    pub fn first(&self) -> Option<&'static Framebuffer> {
        if self.count == 0 {
            return None;
        }
        unsafe { (*self.framebuffers).as_ref() }
    }
}

#[repr(C)]
pub struct MemmapEntry {
    pub base: u64,
    pub length: u64,
    pub kind: u64,
}

pub const MEMMAP_USABLE: u64 = 0;
pub const MEMMAP_RESERVED: u64 = 1;
pub const MEMMAP_BAD_MEMORY: u64 = 4;
pub const MEMMAP_EXECUTABLE_AND_MODULES: u64 = 6;
pub const MEMMAP_FRAMEBUFFER: u64 = 7;

#[repr(C)]
pub struct MemmapResponse {
    pub revision: u64,
    count: u64,
    entries: *const *const MemmapEntry,
}

impl MemmapResponse {
    pub fn entries(&self) -> impl Iterator<Item = &'static MemmapEntry> {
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
pub static BASE_REVISION: BaseRevision = BaseRevision::new(3);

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

#[used]
#[unsafe(link_section = ".limine_requests")]
pub static RSDP: Request<RsdpResponse> = Request::new([0xc5e77b6b397e7b43, 0x27637845accdcf3c], 0);

/// Kärnans kommandorad (`cmdline:` i limine.conf).
#[used]
#[unsafe(link_section = ".limine_requests")]
pub static CMDLINE: Request<CmdlineResponse> =
    Request::new([0x4b161536e598651e, 0xb390ad4a2f1f303a], 0);

#[used]
#[unsafe(link_section = ".limine_requests_end")]
static END: Marker<2> = Marker([0xadc0e0531bb10d03, 0x9572709f31764c62]);
