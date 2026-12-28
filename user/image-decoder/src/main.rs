// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
extern crate alloc;

#[cfg(any(test, target_os = "none"))]
mod icon;
#[cfg(any(test, target_os = "none"))]
mod png;

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
mod native {
    use libtoren::{Error, Handle, mem_map_object, startup::Startup};

    const INPUT: u64 = 0x2200_0000;
    const OVERLAY: u64 = 0x2300_0000;
    const OUTPUT: u64 = 0x2800_0000;
    const PAGE: usize = 4096;
    /// The largest file: what the file service takes as the user's own (`MAX_SYSTEM_FILE`).
    const MAX_FILE: usize = 16 << 20;
    /// The largest picture: 3840 x 2160, in either direction.
    const MAX_PIXELS: usize = 3840 * 2160;
    /// The largest logo of the user's.
    const MAX_OVERLAY_FILE: usize = 4 << 20;
    const MAX_OVERLAY_EDGE: usize = 2048;
    const MAX_OVERLAY: usize = MAX_OVERLAY_EDGE * MAX_OVERLAY_EDGE;
    /// The largest output: the sizes, that picture and an overlay. The launcher makes it as large as
    /// the picture needs.
    const MAX_OUTPUT: usize = (16 + (MAX_PIXELS + MAX_OVERLAY) * 4).next_multiple_of(PAGE);

    /// A Windows icon becomes a picture with this side, as the desktop shows icons.
    const ICON_EDGE: usize = 64;

    const STACK_BASE: u64 = 0x2500_1000;
    const STACK_BYTES: u64 = 256 << 10;

    // The PNG dependency can use several pages of stack per nested call.
    // Move off the four-page startup stack before invoking the decoder.
    libtoren::entry_on_stack!(map_stack, enter);

    extern "C" fn map_stack() -> u64 {
        // SAFETY: This private arena has an unmapped guard page below it.
        if unsafe { libtoren::mem_map(libtoren::window(STACK_BASE), STACK_BYTES, 1) }.is_err() {
            libtoren::exit(1);
        }
        libtoren::window(STACK_BASE) + STACK_BYTES
    }

    extern "C" fn enter(block: *const u8) -> ! {
        // SAFETY: The assembly entry preserved the kernel's startup pointer.
        unsafe { libtoren::enter(block, run) }
    }

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
        libtoren::exit(1)
    }

    fn run(start: Startup<'_>) -> u32 {
        if cfg!(feature = "test-timeout") {
            loop {
                core::hint::spin_loop();
            }
        }
        if decode(start).is_ok() {
            0
        } else {
            let _ = libtoren::debug_write("image-decoder: rejected a picture\n");
            1
        }
    }

    fn decode(start: Startup<'_>) -> Result<(), Error> {
        super::heap::init()?;
        let (base_len, what) = start.args().split_once(' ').ok_or(Error::InvalidArgument)?;
        let base_len = base_len.parse().map_err(|_| Error::InvalidArgument)?;
        // Or the length of the overlay.
        let is_icon = what == "icon";
        let overlay_len: usize = match is_icon {
            true => 0,
            false => what.parse().map_err(|_| Error::InvalidArgument)?,
        };
        let base = map_input(
            &start,
            "base-png",
            libtoren::window(INPUT),
            base_len,
            MAX_FILE,
        )?;
        let handle = start.capability("pixels").ok_or(Error::CapDenied)?;
        // SAFETY: This address has its own private arena, as in `map`.
        let pages = unsafe { mem_map_object(handle, libtoren::window(OUTPUT), true) }?;
        let output_bytes = pages as usize * PAGE;
        if output_bytes > MAX_OUTPUT {
            return Err(Error::InvalidArgument);
        }
        // SAFETY: The launcher gives write access exclusively to this process
        // and waits for all its threads to exit before anyone can read it.
        let output = unsafe {
            core::slice::from_raw_parts_mut(libtoren::window(OUTPUT) as *mut u8, output_bytes)
        };
        let (header, pixels) = output.split_at_mut(16);
        if is_icon {
            super::icon::decode(base, ICON_EDGE, pixels).ok_or(Error::InvalidArgument)?;
            for side in &mut header.as_chunks_mut::<4>().0[..2] {
                *side = (ICON_EDGE as u32).to_le_bytes();
            }
            return Ok(());
        }
        let (width, height, length) = super::png::decode(base, pixels, MAX_FILE, 4096, MAX_PIXELS)
            .ok_or(Error::InvalidArgument)?;
        let (overlay_w, overlay_h) = if overlay_len == 0 {
            (0, 0)
        } else {
            let overlay = map_input(
                &start,
                "overlay-png",
                libtoren::window(OVERLAY),
                overlay_len,
                MAX_OVERLAY_FILE,
            )?;
            let (width, height, _) = super::png::decode(
                overlay,
                &mut pixels[length..],
                MAX_OVERLAY_FILE,
                MAX_OVERLAY_EDGE,
                MAX_OVERLAY,
            )
            .ok_or(Error::InvalidArgument)?;
            (width, height)
        };
        for (field, value) in header
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip([width, height, overlay_w, overlay_h])
        {
            *field = value.to_le_bytes();
        }
        Ok(())
    }

    fn map(handle: Handle, address: u64, writable: bool, length: usize) -> Result<(), Error> {
        // SAFETY: Each fixed address has its own private arena. Mappings
        // and all references are kept only until this one-shot process exits.
        let pages = unsafe { mem_map_object(handle, address, writable) }?;
        // The user's own picture comes in memory made for the largest one.
        if pages < length.div_ceil(PAGE) as u64 {
            return Err(Error::InvalidArgument);
        }
        Ok(())
    }

    fn map_input(
        start: &Startup<'_>,
        name: &str,
        address: u64,
        len: usize,
        max: usize,
    ) -> Result<&'static [u8], Error> {
        if len == 0 || len > max {
            return Err(Error::InvalidArgument);
        }
        map(
            start.capability(name).ok_or(Error::CapDenied)?,
            address,
            false,
            len,
        )?;
        // SAFETY: The input pages were initialized by the kernel, then
        // granted read-only. The file fits the validated mapping length.
        Ok(unsafe { core::slice::from_raw_parts(address as *const u8, len) })
    }
}
