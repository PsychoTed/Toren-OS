// SPDX-License-Identifier: MIT OR Apache-2.0
#![forbid(unsafe_code)]

#[derive(Clone, Copy)]
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

impl Image<'_> {
    fn pixel(self, x: u32, y: u32) -> [u8; 4] {
        let start = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba[start..][..4].try_into().unwrap()
    }
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // The build selects one of the supported anchors.
pub enum Anchor {
    Center,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub struct Overlay<'a> {
    pub image: Image<'a>,
    pub anchor: Anchor,
    pub scale: u32,
}

pub struct Theme<'a> {
    pub base: Image<'a>,
    pub overlay: Option<Overlay<'a>>,
}

/// The startup helper has exited. Validate its fixed header and bound both
/// images before allowing the composition code to index their pixels.
pub fn from_decoded(bytes: &[u8], anchor: Anchor, scale: u32) -> Option<Theme<'_>> {
    let (header, pixels) = bytes.split_at_checked(16)?;
    let [width, height, overlay_w, overlay_h] = <[[u8; 4]; 4]>::try_from(header.as_chunks::<4>().0)
        .ok()?
        .map(u32::from_le_bytes);
    let image = |width: u32, height: u32, max_edge, max_pixels, data: &[u8]| {
        let count = width.checked_mul(height)?;
        (width != 0
            && height != 0
            && width <= max_edge
            && height <= max_edge
            && count <= max_pixels
            && data.len() >= count as usize * 4)
            .then_some(count as usize * 4)
    };
    let base_len = image(width, height, 4096, 1_600_000, pixels)?;
    let (base, tail) = pixels.split_at(base_len);
    let overlay = if (overlay_w, overlay_h) == (0, 0) {
        None
    } else {
        let length = image(overlay_w, overlay_h, 256, 256 * 256, tail)?;
        Some(Overlay {
            image: Image {
                width: overlay_w,
                height: overlay_h,
                rgba: &tail[..length],
            },
            anchor,
            scale,
        })
    };
    Some(Theme {
        base: Image {
            width,
            height,
            rgba: base,
        },
        overlay,
    })
}

fn ratio(length: u32, numerator: u32, denominator: u32) -> u32 {
    (u64::from(length) * u64::from(numerator) / u64::from(denominator)) as u32
}

fn fill_crop(image: Image<'_>, width: u32, height: u32) -> (u32, u32) {
    let across = u64::from(width) * u64::from(image.height);
    let down = u64::from(height) * u64::from(image.width);
    if across >= down {
        (image.width, ratio(image.width, height, width).max(1))
    } else {
        (ratio(image.height, width, height).max(1), image.height)
    }
}

fn overlay_rect(
    overlay: &Overlay<'_>,
    width: u32,
    height: u32,
    visible: u32,
) -> (u32, u32, u32, u32) {
    let margin = ratio(height, 3, 100).min((width.min(visible) - 1) / 2);
    let image = overlay.image;
    let max_w = width - 2 * margin;
    let max_h = ratio(height, overlay.scale, 100).clamp(1, visible - 2 * margin);
    let w = ratio(max_h, image.width, image.height).clamp(1, max_w);
    let h = ratio(w, image.height, image.width).clamp(1, max_h);
    let (x, y) = match overlay.anchor {
        Anchor::Center => ((width - w) / 2, (visible - h) / 2),
        Anchor::TopLeft => (margin, margin),
        Anchor::TopRight => (width - margin - w, margin),
        Anchor::BottomLeft => (margin, visible - margin - h),
        Anchor::BottomRight => (width - margin - w, visible - margin - h),
    };
    (x, y, w, h)
}

/// Compose the bundled layers into tightly packed BGRA using nearest-neighbor
/// sampling. Each pixel is visited once per layer, outside the repaint path.
pub fn compose(theme: &Theme<'_>, width: u32, height: u32, visible: u32, frame: &mut [u8]) {
    let image = theme.base;
    let (crop_w, crop_h) = fill_crop(image, width, height);
    let left = (image.width - crop_w) / 2;
    let top = (image.height - crop_h) / 2;
    for (y, row) in (0..height).zip(frame.chunks_exact_mut(width as usize * 4)) {
        let sy = top + ratio(y, crop_h, height);
        for (x, pixel) in (0..width).zip(row.as_chunks_mut::<4>().0) {
            let [r, g, b, _] = image.pixel(left + ratio(x, crop_w, width), sy);
            *pixel = [b, g, r, 0];
        }
    }

    if let Some(overlay) = &theme.overlay
        && visible != 0
    {
        let (x, y, w, h) = overlay_rect(overlay, width, height, visible);
        for row in 0..h {
            let start = ((y + row) as usize * width as usize + x as usize) * 4;
            let target = &mut frame[start..][..w as usize * 4];
            for (column, pixel) in (0..w).zip(target.as_chunks_mut::<4>().0) {
                let [r, g, b, alpha] = overlay.image.pixel(
                    ratio(column, overlay.image.width, w),
                    ratio(row, overlay.image.height, h),
                );
                for (dst, src) in pixel[..3].iter_mut().zip([b, g, r]) {
                    let a = u16::from(alpha);
                    *dst = ((u16::from(src) * a + u16::from(*dst) * (255 - a) + 127) / 255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_header_must_describe_complete_bounded_images() {
        let mut bytes = [0; 24];
        bytes[..16].copy_from_slice(&[1u32; 4].map(u32::to_le_bytes).concat());
        assert!(
            from_decoded(&bytes, Anchor::Center, 18)
                .unwrap()
                .overlay
                .is_some()
        );
        assert!(from_decoded(&bytes[..23], Anchor::Center, 18).is_none());
        bytes[8..12].copy_from_slice(&257u32.to_le_bytes());
        assert!(from_decoded(&bytes, Anchor::Center, 18).is_none());
        bytes[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(from_decoded(&bytes, Anchor::Center, 18).is_none());
    }

    #[test]
    fn fill_crops_center_in_either_axis() {
        let image = Image {
            width: 16,
            height: 9,
            rgba: &[],
        };
        assert_eq!(fill_crop(image, 1920, 1080), (16, 9));
        assert_eq!(fill_crop(image, 5120, 1440), (16, 4));
        assert_eq!(fill_crop(image, 9, 9), (9, 9));
    }

    #[test]
    fn all_anchors_and_height_relative_margin() {
        let image = Image {
            width: 2,
            height: 1,
            rgba: &[],
        };
        for (anchor, origin) in [
            (Anchor::Center, (150, 45)),
            (Anchor::TopLeft, (3, 3)),
            (Anchor::TopRight, (297, 3)),
            (Anchor::BottomLeft, (3, 87)),
            (Anchor::BottomRight, (297, 87)),
        ] {
            let overlay = Overlay {
                image,
                anchor,
                scale: 10,
            };
            let (x, y, w, h) = overlay_rect(&overlay, 320, 100, 100);
            assert_eq!((x, y, w, h), (origin.0, origin.1, 20, 10));
        }
    }

    #[test]
    fn blends_straight_alpha_and_leaves_transparent_pixels_intact() {
        let base = Image {
            width: 1,
            height: 1,
            rgba: &[10, 20, 30, 255],
        };
        let image = Image {
            width: 2,
            height: 1,
            rgba: &[250, 220, 130, 128, 255, 255, 255, 0],
        };
        let theme = Theme {
            base,
            overlay: Some(Overlay {
                image,
                anchor: Anchor::Center,
                scale: 100,
            }),
        };
        let mut output = [0; 8];
        compose(&theme, 2, 1, 1, &mut output);
        assert_eq!(output, [80, 120, 130, 0, 30, 20, 10, 0]);
    }
}
