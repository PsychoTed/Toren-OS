// SPDX-License-Identifier: MIT OR Apache-2.0
//! From the bytes of a file to a picture. The bytes can come from anywhere. The decoders run in this app,
//! which has nothing but its window and the files that the user opened in it.

#![cfg_attr(not(test), deny(clippy::arithmetic_side_effects))]

use alloc::vec::Vec;
use toren_gui::app::Image;
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;
use zune_png::PngDecoder;

/// The largest file that is read.
pub const MAX_FILE: usize = 32 << 20;
/// The longest side, and the most pixels: a photo of 24 megapixels is 96 MiB when it is open.
pub const MAX_EDGE: usize = 16_384;
pub const MAX_PIXELS: usize = 24_500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Neither PNG nor JPEG. The name of the file does not matter.
    Kind,
    /// Over [`MAX_EDGE`], [`MAX_PIXELS`] or the memory there is.
    TooLarge,
    /// The file says that it is a picture, but is not a whole one.
    Damaged,
}

pub fn decode(file: &[u8]) -> Result<Image, Refused> {
    decode_within(
        file,
        Limits {
            edge: MAX_EDGE,
            pixels: MAX_PIXELS,
        },
    )
}

/// How large a picture may be.
#[derive(Clone, Copy)]
pub struct Limits {
    pub edge: usize,
    pub pixels: usize,
}

/// As [`decode`], with other limits: the fuzz target has small ones, to try more files in a second.
pub fn decode_within(file: &[u8], limits: Limits) -> Result<Image, Refused> {
    let (width, height, colours, pixels) = if file.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(file, limits)?
    } else if file.starts_with(b"\xff\xd8\xff") {
        jpeg(file, limits)?
    } else {
        return Err(Refused::Kind);
    };
    let rgba = match colours {
        ColorSpace::RGBA => pixels,
        ColorSpace::LumaA => {
            let mut rgba = buffer(width, height, 4, limits)?;
            let pairs = pixels.as_chunks::<2>().0;
            for (out, [grey, alpha]) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(pairs) {
                *out = [*grey, *grey, *grey, *alpha];
            }
            rgba
        }
        _ => return Err(Refused::Damaged),
    };
    let side = |length: usize| u32::try_from(length).map_err(|_| Refused::TooLarge);
    Image::from_rgba(side(width)?, side(height)?, rgba).ok_or(Refused::Damaged)
}

type Decoded = (usize, usize, ColorSpace, Vec<u8>);

fn options(limits: Limits) -> DecoderOptions {
    DecoderOptions::default()
        .set_max_width(limits.edge)
        .set_max_height(limits.edge)
}

/// A buffer of zeros for a picture, or why there is none. The size comes from the file.
fn buffer(
    width: usize,
    height: usize,
    channels: usize,
    limits: Limits,
) -> Result<Vec<u8>, Refused> {
    let pixels = width.checked_mul(height).ok_or(Refused::TooLarge)?;
    if width > limits.edge || height > limits.edge || pixels > limits.pixels {
        return Err(Refused::TooLarge);
    }
    let length = pixels.checked_mul(channels).ok_or(Refused::TooLarge)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| Refused::TooLarge)?;
    bytes.resize(length, 0);
    Ok(bytes)
}

fn png(file: &[u8], limits: Limits) -> Result<Decoded, Refused> {
    let options = options(limits)
        .png_set_confirm_crc(true)
        .png_set_add_alpha_channel(true)
        .png_set_strip_to_8bit(true)
        // Eight bytes a pixel at most, and one more for each row.
        .inflate_set_limit(limits.pixels.saturating_mul(9));
    let mut decoder = PngDecoder::new_with_options(ZCursor::new(file), options);
    // The size stands at a fixed place, so that a picture that is too large is not called damaged.
    size_first(file.get(16..24), limits)?;
    decoder.decode_headers().map_err(|_| Refused::Damaged)?;
    let (width, height) = decoder.dimensions().ok_or(Refused::Damaged)?;
    let colours = decoder.colorspace().ok_or(Refused::Damaged)?;
    let mut pixels = buffer(width, height, colours.num_components(), limits)?;
    decoder
        .decode_into(&mut pixels)
        .map_err(|_| Refused::Damaged)?;
    Ok((width, height, colours, pixels))
}

fn size_first(bytes: Option<&[u8]>, limits: Limits) -> Result<(), Refused> {
    let Some([a, b, c, d, e, f, g, h]) = bytes else {
        return Err(Refused::Damaged);
    };
    let side = |bytes| usize::try_from(u32::from_be_bytes(bytes)).map_err(|_| Refused::TooLarge);
    let (width, height) = (side([*a, *b, *c, *d])?, side([*e, *f, *g, *h])?);
    let pixels = width.checked_mul(height).ok_or(Refused::TooLarge)?;
    if width > limits.edge || height > limits.edge || pixels > limits.pixels {
        return Err(Refused::TooLarge);
    }
    Ok(())
}

fn jpeg(file: &[u8], limits: Limits) -> Result<Decoded, Refused> {
    let options = options(limits).jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(file), options);
    decoder.decode_headers().map_err(|_| Refused::Damaged)?;
    let (width, height) = decoder.dimensions().ok_or(Refused::Damaged)?;
    let mut pixels = buffer(width, height, 4, limits)?;
    decoder
        .decode_into(&mut pixels)
        .map_err(|_| Refused::Damaged)?;
    Ok((width, height, ColorSpace::RGBA, pixels))
}
