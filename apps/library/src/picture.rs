// SPDX-License-Identifier: MIT OR Apache-2.0
//! The apps' pictures. They come from the apps' makers, and are decoded here, in an app that has its window and the package
//! service and nothing of the user's.

use crate::library::Msg;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use toren_gui::app::{Element, Image, Role, Text, TextStyle, canvas};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_png::PngDecoder;

/// The longest side. Those from the server have 64.
const SIDE: usize = 128;
/// How large the drawing is, before it is fitted into its place.
const SIZE: f32 = 64.0;

/// `None` if the file is damaged or too large.
pub fn decode(file: &[u8]) -> Option<Image> {
    let options = DecoderOptions::default()
        .set_max_width(SIDE)
        .set_max_height(SIDE)
        .png_set_confirm_crc(true)
        .png_set_add_alpha_channel(true)
        .png_set_strip_to_8bit(true)
        // Eight bytes a pixel at most, and one more for each row.
        .inflate_set_limit(SIDE * SIDE * 9);
    let mut decoder = PngDecoder::new_with_options(ZCursor::new(file), options);
    decoder.decode_headers().ok()?;
    let (width, height) = decoder.dimensions()?;
    if width > SIDE || height > SIDE {
        return None;
    }
    let colours = decoder.colorspace()?;
    let mut pixels = vec![0; width * height * colours.num_components()];
    decoder.decode_into(&mut pixels).ok()?;
    let rgba = match colours {
        ColorSpace::RGBA => pixels,
        ColorSpace::LumaA => {
            let pairs = pixels.as_chunks::<2>().0.iter();
            pairs
                .flat_map(|[grey, alpha]| [*grey, *grey, *grey, *alpha])
                .collect::<Vec<_>>()
        }
        _ => return None,
    };
    Image::from_rgba(width as u32, height as u32, rgba)
}

/// The picture, or the app's first letter where there is none.
pub fn draw<'a>(image: Option<&Image>, name: &str) -> Element<'a, Msg> {
    let sheet = canvas(SIZE, SIZE);
    let sheet = match image {
        Some(image) => sheet.image(0.0, 0.0, SIZE, SIZE, image),
        None => {
            let first = name.chars().find(|letter| letter.is_alphanumeric());
            let letter: String = first.into_iter().flat_map(char::to_uppercase).collect();
            sheet
                .rounded_rect(4.0, 4.0, SIZE - 8.0, SIZE - 8.0, 12.0, Role::SurfaceRaised)
                .text(
                    0.0,
                    0.0,
                    SIZE,
                    SIZE,
                    Text::data(letter), // i18n: data (the app's own words)
                    TextStyle::new(32.0, Role::TextDim),
                )
        }
    };
    sheet.into()
}
