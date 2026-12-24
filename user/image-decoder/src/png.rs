// SPDX-License-Identifier: MIT OR Apache-2.0
//! The checked call into the PNG library, for the decoder process, its tests and the fuzz target
//! (`user/image-decoder/fuzz`).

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
    let output = output.get_mut(..length)?;
    // The library also accepts a file with too few rows, and leaves the rest as it was.
    output.fill(0);
    decoder.decode_into(output).ok()?;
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

    /// Files that the fuzz target starts from. The grey ones are refused: a picture has colours.
    #[test]
    fn small_files_in_colour_decode() {
        for file in [
            &include_bytes!("../fuzz/seeds/palette4-interlaced.png")[..],
            include_bytes!("../fuzz/seeds/palette8.png"),
            include_bytes!("../fuzz/seeds/rgb8.png"),
            include_bytes!("../fuzz/seeds/rgb16.png"),
            include_bytes!("../fuzz/seeds/rgba8-interlaced.png"),
            include_bytes!("../fuzz/seeds/rgba16.png"),
        ] {
            let mut output = [0; 19 * 13 * 4];
            assert_eq!(
                decode(file, &mut output, 1024, 32, 1024),
                Some((19, 13, 19 * 13 * 4))
            );
        }
        for file in [
            &include_bytes!("../fuzz/seeds/grey1.png")[..],
            include_bytes!("../fuzz/seeds/grey16-interlaced.png"),
            include_bytes!("../fuzz/seeds/grey-alpha8.png"),
        ] {
            assert!(decode(file, &mut [0; 1024], 1024, 32, 1024).is_none());
        }
    }

    #[test]
    fn missing_rows_do_not_show_old_memory() {
        // Found by the fuzz target.
        let file = include_bytes!("../fuzz/regressions/missing-rows");
        let mut output = [0xa5; 19 * 13 * 4];
        assert!(decode(file, &mut output, 1024, 32, 1024).is_some());
        assert!(output[18 * 4..].ends_with(&[0; 19 * 4]));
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
