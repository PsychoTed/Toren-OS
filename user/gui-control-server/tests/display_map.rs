// SPDX-License-Identifier: MIT OR Apache-2.0

extern crate self as libtoren;

use std::cell::RefCell;

#[allow(dead_code)]
#[path = "../src/display.rs"]
mod display;

#[path = "../src/rect.rs"]
mod rect;

mod pixels {
    pub const MAPPING_END: u64 = 0x1100_0000;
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
}

thread_local! {
    static FIXTURE: RefCell<Fixture> = RefCell::new(Fixture::default());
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
