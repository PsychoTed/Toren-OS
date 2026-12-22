// SPDX-License-Identifier: MIT OR Apache-2.0
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(any(test, target_os = "none"))]
mod png {
    use zune_png::{
        PngDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };

    pub fn decode(
        file: &[u8],
        output: &mut [u8],
        max_bytes: usize,
        max_edge: usize,
        max_pixels: usize,
    ) -> Option<(u32, u32, usize)> {
        if file.is_empty() || file.len() > max_bytes {
            return None;
        }
        let options = DecoderOptions::default()
            .set_max_width(max_edge)
            .set_max_height(max_edge)
            .png_set_confirm_crc(true)
            .png_set_add_alpha_channel(true)
            .png_set_strip_to_8bit(true)
            .inflate_set_limit(max_pixels * 9);
        let mut decoder = PngDecoder::new_with_options(ZCursor::new(file), options);
        decoder.decode_headers().ok()?;
        let (width, height) = decoder.dimensions()?;
        if width == 0
            || height == 0
            || width > max_edge
            || height > max_edge
            || width.checked_mul(height)? > max_pixels
            || decoder.colorspace()? != ColorSpace::RGBA
        {
            return None;
        }
        let length = width * height * 4;
        decoder.decode_into(output.get_mut(..length)?).ok()?;
        Some((width as u32, height as u32, length))
    }

    #[cfg(test)]
    mod tests {
        use super::decode;

        const WALLPAPER: &[u8] = include_bytes!("../../../assets/wallpaper/goldenlake.png");

        #[test]
        fn bundled_wallpaper_decodes_under_its_budget() {
            let mut output = vec![0; 1672 * 941 * 4];
            assert_eq!(
                decode(WALLPAPER, &mut output, 4 << 20, 4096, 1_600_000),
                Some((1672, 941, 1672 * 941 * 4))
            );
            assert!(
                output
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| pixel[3] == 255)
            );
        }

        #[test]
        fn bundled_overlay_preserves_alpha() {
            let input = include_bytes!("../../../assets/logo/wallpaper-logo.png");
            let mut output = vec![0; 256 * 171 * 4];
            assert_eq!(
                decode(input, &mut output, 512 << 10, 256, 256 * 256),
                Some((256, 171, 256 * 171 * 4))
            );
            assert!(output.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
            assert!(output.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        }

        #[test]
        fn invalid_or_over_budget_images_are_rejected() {
            let mut output = [0; 16];
            assert!(decode(b"not a png", &mut output, 128, 16, 16).is_none());
            assert!(decode(WALLPAPER, &mut output, 128, 4096, 1_600_000).is_none());
            assert!(decode(WALLPAPER, &mut output, 4 << 20, 4096, 16).is_none());
            assert!(decode(WALLPAPER, &mut output, 4 << 20, 4096, 1_600_000).is_none());
        }
    }
}

#[cfg(target_os = "none")]
#[path = "../../tfs-server/src/heap.rs"]
mod heap;

#[cfg(target_os = "none")]
mod native {
    use libtoren::{Error, Handle, mem_map_object, startup::Startup};

    const INPUT: u64 = 0x2200_0000;
    const OVERLAY: u64 = 0x2300_0000;
    const OUTPUT: u64 = 0x2400_0000;
    const PAGE: usize = 4096;
    const OUTPUT_BYTES: usize = 8 << 20;

    const STACK_BASE: u64 = 0x2500_1000;
    const STACK_BYTES: u64 = 256 << 10;

    // The PNG dependency can use several pages of stack per nested call.
    // Move off the four-page startup stack before invoking the decoder.
    core::arch::global_asm!(
        ".global _start",
        ".type _start,@function",
        "_start:",
        "call {relocate}",
        "mov r12, rdi",
        "call {stack}",
        "mov rsp, rax",
        "mov rdi, r12",
        "call {enter}",
        "ud2",
        relocate = sym libtoren::relocate,
        stack = sym map_stack,
        enter = sym enter,
    );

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
            let _ = libtoren::debug_write("image-decoder: rejected wallpaper\n");
            1
        }
    }

    fn decode(start: Startup<'_>) -> Result<(), Error> {
        super::heap::init()?;
        let (base_len, overlay_len) = start.args().split_once(' ').ok_or(Error::InvalidArgument)?;
        let base_len = base_len.parse().map_err(|_| Error::InvalidArgument)?;
        let overlay_len: usize = overlay_len.parse().map_err(|_| Error::InvalidArgument)?;
        let base = map_input(
            &start,
            "base-png",
            libtoren::window(INPUT),
            base_len,
            4 << 20,
        )?;
        let handle = start.capability("pixels").ok_or(Error::CapDenied)?;
        map(handle, libtoren::window(OUTPUT), true, OUTPUT_BYTES)?;
        // SAFETY: The launcher gives write access exclusively to this process
        // and waits for all its threads to exit before anyone can read it.
        let output = unsafe {
            core::slice::from_raw_parts_mut(libtoren::window(OUTPUT) as *mut u8, OUTPUT_BYTES)
        };
        let (header, pixels) = output.split_at_mut(16);
        let (width, height, length) = super::png::decode(base, pixels, 4 << 20, 4096, 1_600_000)
            .ok_or(Error::InvalidArgument)?;
        let (overlay_w, overlay_h) = if overlay_len == 0 {
            (0, 0)
        } else {
            let overlay = map_input(
                &start,
                "overlay-png",
                libtoren::window(OVERLAY),
                overlay_len,
                512 << 10,
            )?;
            let (width, height, _) =
                super::png::decode(overlay, &mut pixels[length..], 512 << 10, 256, 256 * 256)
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
        if pages != length.div_ceil(PAGE) as u64 {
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
