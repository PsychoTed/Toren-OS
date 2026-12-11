// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui::{
    Error, Size,
    compositor::{Desktop, Point, SurfaceId},
};

const VIEW: Size = Size {
    width: 3,
    height: 3,
};
const APP: Size = Size {
    width: 2,
    height: 2,
};
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const BG: [u8; 4] = [0, 0, 0, 255];

fn desktop() -> Desktop {
    Desktop::new(VIEW, APP, [Point { x: 0, y: 0 }, Point { x: 1, y: 1 }]).unwrap()
}

#[test]
fn the_topmost_surface_gets_input_and_is_drawn_last() {
    let mut desktop = desktop();
    let overlap = Point { x: 1, y: 1 };
    let top = desktop.pointer_down(overlap).unwrap();
    assert_eq!((top.surface, top.x, top.y), (SurfaceId::Second, 0, 0));
    assert_eq!(desktop.focused(), Some(SurfaceId::Second));
    assert_eq!(desktop.pointer_up(overlap), Some(top));

    let mut pixels = [BG; 9];
    desktop
        .compose(&mut pixels, [&[RED; 4], &[BLUE; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels, [RED, RED, BG, RED, BLUE, BLUE, BG, BLUE, BLUE]);

    desktop.pointer_down(Point { x: 0, y: 0 }).unwrap();
    assert_eq!(desktop.focused(), Some(SurfaceId::First));
    assert_eq!(desktop.hit_test(overlap).unwrap().surface, SurfaceId::First);
    assert_eq!(desktop.pointer_up(Point { x: 2, y: 2 }), None);
    desktop
        .compose(&mut pixels, [&[RED; 4], &[BLUE; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels[4], RED);
    assert_eq!(desktop.pointer_down(Point { x: 2, y: 0 }), None);
    assert_eq!(desktop.focused(), None);
}

#[test]
fn composition_clips_sources_and_handles_extreme_positions() {
    let mut desktop = desktop();
    desktop.move_surface(SurfaceId::First, Point { x: -1, y: -1 });
    desktop.move_surface(SurfaceId::Second, Point { x: 2, y: 2 });
    let mut pixels = [BG; 9];
    desktop
        .compose(&mut pixels, [&[BLUE, BLUE, BLUE, RED], &[BLUE; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels, [RED, BG, BG, BG, BG, BG, BG, BG, BLUE]);
    assert_eq!(desktop.hit_test(Point { x: -1, y: -1 }), None);
    let visible = desktop.hit_test(Point { x: 0, y: 0 }).unwrap();
    assert_eq!((visible.x, visible.y), (1, 1));
    desktop.move_surface(
        SurfaceId::Second,
        Point {
            x: i32::MAX,
            y: i32::MIN,
        },
    );
    desktop
        .compose(&mut pixels, [&[RED; 4], &[BLUE; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels[8], BG);
    assert_eq!(
        desktop.compose(&mut pixels, [&[], &[BLUE; 4]], [0; 3]),
        Err(Error::InvalidSize)
    );
}

#[test]
fn translucent_pixels_are_composited_over_the_surface_below() {
    let desktop = desktop();
    let mut pixels = [BG; 9];
    desktop
        .compose(&mut pixels, [&[RED; 4], &[[0, 0, 128, 128]; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels[4], [127, 0, 128, 255]);
}

#[test]
fn dragging_keeps_its_surface_and_grab_offset_until_release_or_cancel() {
    let view = Size {
        width: 100,
        height: 100,
    };
    let app = Size {
        width: 40,
        height: 40,
    };
    let mut desktop = Desktop::new(view, app, [Point { x: 10, y: 10 }, Point { x: 40, y: 40 }])
        .unwrap()
        .with_title_bar(8)
        .unwrap();
    let grab = Point { x: 15, y: 16 };
    assert_eq!(desktop.pointer_down(grab), None);
    assert_eq!(desktop.focused(), Some(SurfaceId::First));

    let overlap = Point { x: 50, y: 50 };
    desktop.drag_to(overlap);
    assert_eq!(desktop.position(SurfaceId::First), Point { x: 45, y: 44 });
    assert_eq!(desktop.position(SurfaceId::Second), Point { x: 40, y: 40 });
    assert_eq!(desktop.pointer_down(overlap), None);
    assert_eq!(desktop.focused(), Some(SurfaceId::First));

    desktop.drag_to(Point {
        x: i32::MIN,
        y: i32::MAX,
    });
    assert_eq!(desktop.position(SurfaceId::First), Point { x: -16, y: 92 });
    assert_eq!(desktop.pointer_up(Point { x: 35, y: 36 }), None);
    assert_eq!(desktop.position(SurfaceId::First), Point { x: 30, y: 30 });
    desktop.drag_to(overlap);
    assert_eq!(desktop.position(SurfaceId::First), Point { x: 30, y: 30 });

    assert_eq!(desktop.pointer_down(Point { x: 35, y: 35 }), None);
    desktop.cancel_pointer();
    assert_eq!(desktop.pointer_up(Point { x: 0, y: 0 }), None);
    assert_eq!(desktop.position(SurfaceId::First), Point { x: 30, y: 30 });
}

#[test]
fn title_bar_overlays_the_app_below_and_consumes_pointer_input() {
    let mut desktop = desktop().with_title_bar(1).unwrap();
    let overlap = Point { x: 1, y: 1 };
    let mut pixels = [BG; 9];
    desktop
        .compose(&mut pixels, [&[RED; 4], &[BLUE; 4]], [0; 3])
        .unwrap();
    assert_eq!(pixels[4], [0x56, 0xc8, 0xe8, 255]);
    assert_eq!(desktop.hit_test(overlap), None);
    assert_eq!(desktop.pointer_down(overlap), None);
    assert_eq!(desktop.focused(), Some(SurfaceId::Second));
    assert_eq!(desktop.pointer_up(overlap), None);

    let content = Point { x: 1, y: 2 };
    let hit = desktop.pointer_down(content).unwrap();
    assert_eq!((hit.surface, hit.x, hit.y), (SurfaceId::Second, 0, 0));
    desktop.drag_to(Point { x: 2, y: 2 });
    assert_eq!(desktop.position(SurfaceId::Second), overlap);
    assert_eq!(desktop.pointer_up(content), Some(hit));
}

#[test]
fn detaching_a_focused_app_removes_its_pixels_and_cancels_its_click() {
    let mut desktop = desktop();
    let overlap = Point { x: 1, y: 1 };
    assert_eq!(
        desktop.pointer_down(overlap).unwrap().surface,
        SurfaceId::Second
    );
    desktop.detach(SurfaceId::Second);
    assert_eq!(desktop.focused(), Some(SurfaceId::First));
    assert_eq!(desktop.pointer_up(overlap), None);
    assert_eq!(desktop.hit_test(overlap).unwrap().surface, SurfaceId::First);

    let mut pixels = [BG; 9];
    desktop
        .compose(&mut pixels, [&[RED; 4], &[]], [0; 3])
        .unwrap();
    assert_eq!(pixels, [RED, RED, BG, RED, RED, BG, BG, BG, BG]);

    desktop.detach(SurfaceId::First);
    assert_eq!(desktop.focused(), None);
    desktop.compose(&mut pixels, [&[], &[]], [0; 3]).unwrap();
    assert_eq!(pixels, [BG; 9]);
    desktop.attach(SurfaceId::Second, overlap);
    assert_eq!(desktop.focused(), Some(SurfaceId::Second));
    assert_eq!(desktop.pointer_up(overlap), None);
    assert_eq!(
        desktop.pointer_down(overlap).unwrap().surface,
        SurfaceId::Second
    );
}

#[test]
fn detaching_during_title_drag_does_not_move_the_replacement() {
    let mut desktop = desktop().with_title_bar(1).unwrap();
    let title = Point { x: 1, y: 1 };
    assert_eq!(desktop.pointer_down(title), None);
    desktop.detach(SurfaceId::Second);
    desktop.attach(SurfaceId::Second, title);
    desktop.drag_to(Point { x: 2, y: 2 });
    assert_eq!(desktop.pointer_up(Point { x: 2, y: 2 }), None);
    assert_eq!(desktop.position(SurfaceId::Second), title);
}
