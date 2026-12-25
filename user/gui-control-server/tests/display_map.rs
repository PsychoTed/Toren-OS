// SPDX-License-Identifier: MIT OR Apache-2.0

extern crate self as libtoren;

use std::cell::RefCell;

#[allow(dead_code)]
#[path = "../src/display.rs"]
mod display;

#[path = "../src/trusted_colors.rs"]
mod trusted_colors;

#[path = "../src/rect.rs"]
mod rect;

#[path = "../src/scale.rs"]
mod scale;

mod pixels {
    pub const MAPPING_START: u64 = 0x5000_0000;
    pub const ROW: usize = 192 * 4;
    pub const BYTES: usize = ROW * 80;
    pub const DAMAGE: toren_gui_proto::Damage = toren_gui_proto::Damage {
        x: 0,
        y: 0,
        width: 192,
        height: 80,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidArgument,
}

pub type Handle = u32;

const PAGE: u64 = 4096;
const ADDRESS: u64 = 0x1200_0000;

#[derive(Default)]
struct Fixture {
    info: [u8; 24],
    pages: u64,
    calls: usize,
    mapped: Option<u64>,
    unmapped: Option<u64>,
    #[cfg(target_os = "linux")]
    real: bool,
}

thread_local! {
    static FIXTURE: RefCell<Fixture> = RefCell::new(Fixture::default());
}

/// The host's window starts at 0, as in libtoren.
pub fn window(offset: u64) -> u64 {
    offset
}

pub fn display_info(_: Handle) -> Result<[u8; 24], Error> {
    Ok(FIXTURE.with_borrow(|fixture| fixture.info))
}

/// # Safety
/// This fixture only records calls and does not map memory.
pub unsafe fn mem_map_object(_: Handle, address: u64, writable: bool) -> Result<u64, Error> {
    assert_eq!(address, ADDRESS);
    assert!(writable);
    FIXTURE.with_borrow_mut(|fixture| {
        fixture.calls += 1;
        fixture.mapped = Some(fixture.pages);
        Ok(fixture.pages)
    })
}

/// # Safety
/// The composition test owns this anonymous address range.
pub unsafe fn mem_map(address: u64, length: u64, flags: u64) -> Result<u64, Error> {
    assert_eq!(flags, 1);
    #[cfg(target_os = "linux")]
    if FIXTURE.with_borrow(|fixture| fixture.real) {
        map_fixture_memory(address, length)?;
        return Ok(length / PAGE);
    }
    let _ = (address, length);
    panic!("unexpected composition allocation")
}

/// # Safety
/// This fixture only records calls and does not unmap memory.
pub unsafe fn mem_unmap(address: u64, length: u64) -> Result<u64, Error> {
    assert_eq!(address, ADDRESS);
    FIXTURE.with_borrow_mut(|fixture| {
        assert_eq!(
            fixture.mapped.take().map(|pages| pages * PAGE),
            Some(length)
        );
        fixture.unmapped = Some(length);
        Ok(length / PAGE)
    })
}

fn configure(width: u32, height: u32, pages: u64) {
    let mut info = [0; 24];
    info[..4].copy_from_slice(&width.to_le_bytes());
    info[4..8].copy_from_slice(&height.to_le_bytes());
    info[8..12].copy_from_slice(&(width * 4).to_le_bytes());
    info[12..19].copy_from_slice(&[32, 16, 8, 8, 8, 0, 8]);
    FIXTURE.set(Fixture {
        info,
        pages,
        ..Fixture::default()
    });
}

#[test]
fn maps_4k_and_8k_using_the_reported_pitch_and_height() {
    for (width, height) in [(3840_u32, 2160_u32), (7680, 4320)] {
        let pitch = width * 4 + 128;
        let pages = (u64::from(pitch) * u64::from(height)).div_ceil(PAGE);
        configure(width, height, pages);
        FIXTURE.with_borrow_mut(|fixture| {
            fixture.info[8..12].copy_from_slice(&pitch.to_le_bytes());
        });
        assert!(display::Display::map(1, 2).is_ok(), "{width}x{height}");
        FIXTURE.with_borrow(|fixture| {
            assert_eq!(fixture.calls, 1);
            assert_eq!(fixture.mapped, Some(pages));
            assert_eq!(fixture.unmapped, None);
        });
    }
}

#[test]
fn rejects_a_framebuffer_larger_than_the_reserved_arena_before_mapping() {
    configure(16384, 4097, 0);
    assert_eq!(
        display::Display::map(1, 2).err(),
        Some(Error::InvalidArgument)
    );
    FIXTURE.with_borrow(|fixture| {
        assert_eq!(fixture.mapped, None);
        assert_eq!(fixture.calls, 0);
    });
}

#[test]
fn unmaps_the_actual_extent_on_invalid_page_counts() {
    for pages in [1, (256 << 20) / PAGE + 1] {
        configure(1280, 800, pages);
        assert_eq!(
            display::Display::map(1, 2).err(),
            Some(Error::InvalidArgument)
        );
        FIXTURE.with_borrow(|fixture| {
            assert_eq!(fixture.calls, 1);
            assert_eq!(fixture.mapped, None, "rejected display left a live mapping");
            assert_eq!(fixture.unmapped, Some(pages * PAGE));
        });
    }
}

#[test]
fn retains_a_valid_framebuffer_mapping() {
    configure(1280, 800, 1000);
    assert!(display::Display::map(1, 2).is_ok());
    FIXTURE.with_borrow(|fixture| {
        assert_eq!(fixture.calls, 1);
        assert_eq!(fixture.mapped, Some(1000));
        assert_eq!(fixture.unmapped, None);
    });
}

#[test]
fn accepts_exactly_the_full_framebuffer_window() {
    let pages = (256 << 20) / PAGE;
    configure(16384, 4096, pages);
    let output = display::Display::map(1, 2).unwrap().output();
    assert_eq!((output.width, output.height), (16384, 4096));
    FIXTURE.with_borrow(|fixture| {
        assert_eq!(fixture.mapped, Some(pages));
        assert_eq!(fixture.unmapped, None);
    });
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
}

#[cfg(target_os = "linux")]
fn map_fixture_memory(address: u64, length: u64) -> Result<(), Error> {
    let addr = core::ptr::without_provenance_mut::<u8>(address as usize);
    // SAFETY: Use an anonymous writable mapping with MAP_FIXED_NOREPLACE,
    // which fails instead of replacing any existing test-process mapping.
    let mapped = unsafe { mmap(addr, length as usize, 3, 0x100022, -1, 0) };
    (mapped == addr).then_some(()).ok_or(Error::InvalidArgument)
}

#[cfg(target_os = "linux")]
#[test]
fn composition_publishes_only_finished_pixels_at_the_padded_left_edge() {
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 480;
    const PITCH: usize = WIDTH as usize * 4 + 128;
    const FRAMEBUFFER_BYTES: u64 = (PITCH as u64 * HEIGHT as u64).div_ceil(PAGE) * PAGE;
    const COMPOSITION_BYTES: usize = (WIDTH as usize * HEIGHT as usize * 4).div_ceil(4096) * 4096;
    configure(WIDTH, HEIGHT, FRAMEBUFFER_BYTES / PAGE);
    FIXTURE.with_borrow_mut(|fixture| {
        fixture.real = true;
        fixture.info[8..12].copy_from_slice(&(PITCH as u32).to_le_bytes());
    });
    map_fixture_memory(ADDRESS, FRAMEBUFFER_BYTES).unwrap();
    let display = display::Display::map(1, 1).unwrap();
    display.prepare_composition().unwrap();
    let row = PITCH * 17;
    let read = |offset: usize| {
        // SAFETY: All offsets in this test are inside the live fixture.
        unsafe { core::ptr::without_provenance::<u8>(ADDRESS as usize + offset).read_volatile() }
    };
    display
        .compose_clipped(rect::Rect(0, 17, 8, 1), || {
            display.fill_rect(0, 17, WIDTH, 1, [1, 2, 3])?;
            assert_eq!(read(row), 0);
            display.fill_rect(0, 17, 8, 1, [4, 5, 6])?;
            assert_eq!(read(row), 0);
            Ok(())
        })
        .unwrap();
    for x in 0..8 {
        assert_eq!(read(row + x * 4), 6);
    }
    for offset in [row - 1, row + 32, row + PITCH - 1, row + PITCH] {
        assert_eq!(read(offset), 0);
    }
    // A frame of 5 by 2 pixels in a slot of 8 by 3: the fill leaves the
    // frame's place alone and covers the rest of the slot, no more.
    display
        .compose_clipped(rect::Rect(0, 32, 16, 8), || {
            display.fill_rect(0, 32, 16, 8, [1, 2, 3])?;
            display.fill_beyond(rect::Rect(4, 34, 8, 3), 5, 2, [4, 5, 6]);
            Ok(())
        })
        .unwrap();
    for y in 32..40 {
        for x in 0..16 {
            let slot = (4..12).contains(&x) && (34..37).contains(&y);
            let frame = (4..9).contains(&x) && (34..36).contains(&y);
            let wanted = if slot && !frame { 6 } else { 3 };
            assert_eq!(read(y * PITCH + x * 4), wanted, "{x} {y}");
        }
    }
    display.begin_secure_attention().unwrap();
    // Trusted controls are painted while the readiness pixel is still dark.
    display
        .fill_rect(16, 24, 112, 24, [0x30, 0x42, 0x58])
        .unwrap();
    assert_eq!(read(0), 0x1c);
    assert_eq!(read(24 * PITCH + 16 * 4), 0x58);
    display.finish_secure_attention().unwrap();
    assert_eq!(read(0), 0xe8);
    assert_eq!(read(24 * PITCH + 16 * 4), 0x58);
    // SAFETY: Both mappings are owned by the fixture and no reads follow.
    unsafe {
        assert_eq!(munmap(ADDRESS as *mut u8, FRAMEBUFFER_BYTES as usize), 0);
        assert_eq!(munmap(0x4000_0000 as *mut u8, COMPOSITION_BYTES), 0);
    }
}
