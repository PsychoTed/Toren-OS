// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app's [`WindowSpec`] as the protocol's `RequestSize` (ADR-0033
//! section 8).

use toren_gui::app::{HEADER_HEIGHT, WindowSpec};
use toren_gui_proto::{LogicalSize, MAX_LOGICAL_SIDE, SizeSpec};

/// Always a valid [`SizeSpec`]: sides are kept within 1..=MAX_LOGICAL_SIDE,
/// a minimum larger than the size shrinks to it and a maximum smaller than
/// the size grows to it, so a careless spec still opens a window. An app's
/// own title bar (`header`) goes on top of the view it asks room for.
pub fn size_spec(spec: WindowSpec, header: bool) -> SizeSpec {
    let side = |value: usize| value.clamp(1, MAX_LOGICAL_SIDE as usize) as u32;
    let width = side(spec.size.width);
    let bar = if header { HEADER_HEIGHT as usize } else { 0 };
    let tall = |value: usize| side(value.saturating_add(bar));
    let height = tall(spec.size.height);
    let (min_width, min_height) = spec.min.map_or((1, 1), |min| {
        (side(min.width).min(width), tall(min.height).min(height))
    });
    let (max_width, max_height) = spec.max.map_or((0, 0), |max| {
        (side(max.width).max(width), tall(max.height).max(height))
    });
    SizeSpec {
        default: LogicalSize { width, height },
        min: LogicalSize {
            width: min_width,
            height: min_height,
        },
        max: LogicalSize {
            width: max_width,
            height: max_height,
        },
        uses_escape: spec.uses_escape,
        own_title: header,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_600_by_400_without_limits() {
        assert_eq!(size_spec(WindowSpec::DEFAULT, false), SizeSpec::DEFAULT);
    }

    #[test]
    fn careless_specs_still_become_valid_requests() {
        for spec in [
            WindowSpec::new(0, 0),
            WindowSpec::new(300, 200).min(400, 100).max(100, 900),
            WindowSpec::new(usize::MAX, 50).max(10, 10).uses_escape(),
        ] {
            let request = size_spec(spec, false);
            assert!(request.valid(), "{spec:?} -> {request:?}");
            assert_eq!(request.uses_escape, spec.uses_escape);
        }
        let request = size_spec(WindowSpec::new(300, 200).min(400, 100).max(100, 900), false);
        assert_eq!(
            request.min,
            LogicalSize {
                width: 300,
                height: 100
            }
        );
        assert_eq!(
            request.max,
            LogicalSize {
                width: 300,
                height: 900
            }
        );
    }

    #[test]
    fn an_apps_own_title_bar_comes_on_top_of_its_view() {
        let spec = WindowSpec::new(300, 200).min(300, 100).max(300, 200);
        let request = size_spec(spec, true);
        assert!(request.own_title && request.valid());
        let heights = [request.default, request.min, request.max].map(|size| size.height);
        assert_eq!(heights, [240, 140, 240]);
        assert!(!size_spec(spec, false).own_title);
    }
}
