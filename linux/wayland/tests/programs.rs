// SPDX-License-Identifier: MIT OR Apache-2.0

//! Real programs draw their windows through the library. They come from the package `weston` (MIT) and are only
//! run. Set `PICTURES` to a folder to look at what they drew.

#![cfg(target_os = "linux")]

mod host;

use host::{Running, Shown};
use std::path::Path;
use toren_wayland::{Button, PointerEvent};

fn start(program: &str, args: &[&str]) -> Running {
    Running::start(program, args)
        .unwrap_or_else(|| panic!("{program} is missing: sudo apt install weston"))
}

fn save(name: &str, shown: &Shown) {
    if let Some(folder) = std::env::var_os("PICTURES") {
        shown.save(&Path::new(&folder).join(format!("{name}.ppm")));
    }
}

/// Without any library: it reads and writes the messages itself, so it can be on Toren's test images too
/// (`tests/linux_windows.py`).
fn own_program() -> String {
    let program = std::env::temp_dir().join(format!("toren-window-{}", std::process::id()));
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/programs/window.rs");
    let done = std::process::Command::new("rustc")
        .args(["--edition=2024", "-O", source, "-o"])
        .arg(&program)
        .status();
    assert!(done.unwrap().success(), "the program did not compile");
    program.to_str().unwrap().into()
}

/// How many different colours there are.
fn colours(shown: &Shown) -> usize {
    let mut pixels = shown.pixels.clone();
    pixels.sort_unstable();
    pixels.dedup();
    pixels.len()
}

/// It draws a new picture each time it hears that the last one was seen.
#[test]
fn a_moving_pattern() {
    let mut running = start("weston-simple-shm", &[]);
    let pictures = |running: &Running| running.windows.open.first().map_or(0, |(_, s)| s.pictures);
    assert!(running.run(|w| w.open.first().is_some_and(|(_, s)| s.pictures >= 2)));
    let (window, first) = running.windows.open[0].clone();
    assert!(running.run(|w| w.open[0].1.pictures >= 30), "it ended");
    let last = running.windows.open[0].1.clone();
    save("simple-shm", &last);
    assert!(pictures(&running) >= 30);
    assert_eq!((last.width, last.height), (250, 250));
    assert_eq!(last.title, "simple-shm");
    assert!(last.opaque);
    assert!(first.pixels != last.pixels, "nothing moves");
    assert!(colours(&last) > 100, "{} colours", colours(&last));
    running.client.ask_to_close(window);
    assert!(!running.run(|_| false));
    assert_eq!(running.windows.closed.len(), 1);
    assert!(running.status().success());
}

/// Drawn once, with cairo, in a pool that grows.
#[test]
fn a_still_picture() {
    let mut running = start("weston-flower", &[]);
    assert!(running.run(|w| w.open.iter().any(|(_, s)| s.pictures > 0)));
    let (window, shown) = running.windows.open[0].clone();
    save("flower", &shown);
    assert_eq!((shown.width, shown.height), (200, 200));
    assert!(!shown.opaque && colours(&shown) > 10);
    running.client.ask_to_close(window);
    assert!(!running.run(|_| false));
    assert!(running.status().success());
}

/// With cairo and the usual library for the mouse: smoke, where the mouse was.
#[test]
fn smoke_that_follows_the_mouse() {
    let mut running = start("weston-smoke", &[]);
    assert!(running.run(|w| w.open.iter().any(|(_, s)| s.pictures > 3)));
    let (window, before) = running.windows.open[0].clone();
    assert!(colours(&before) < 5);
    for n in 0..40 {
        let place = [(40 + n) * 256, 100 * 256];
        (running.client).pointer(window, place, PointerEvent::Motion, n as u32 * 10);
        let next = running.windows.open[0].1.pictures + 1;
        assert!(running.run(|w| w.open[0].1.pictures >= next));
    }
    let after = running.windows.open[0].1.clone();
    save("smoke", &after);
    assert!(colours(&after) > 10, "{} colours", colours(&after));
    running.client.ask_to_close(window);
    assert!(!running.run(|_| false));
    assert!(running.status().success());
}

/// With the usual library for the keyboard, which reads the keymap.
#[test]
fn what_is_typed() {
    let mut running = start("weston-eventdemo", &["--log-key"]);
    assert!(running.run(|w| w.open.iter().any(|(_, s)| s.pictures > 0)));
    let window = running.windows.open[0].0;
    running.client.focus(window, true);
    // Shift, and then å, @ with the right Alt, and a on a Swedish keyboard.
    for (code, pressed) in [
        (0x2a, true),
        (0x2a, false),
        (0x1a, true),
        (0x1a, false),
        (0x138, true),
        (0x03, true),
        (0x03, false),
        (0x138, false),
        (0x1e, true),
        (0x1e, false),
    ] {
        running.client.key(window, code, pressed, 1);
    }
    running.client.ask_to_close(window);
    assert!(!running.run(|_| false));
    let written = running.written();
    let typed: Vec<_> = (written.lines())
        .filter(|line| line.contains("pressed"))
        .filter_map(|line| line.split("unicode: ").nth(1)?.split(',').next())
        .collect();
    // The keys without a character have the numbers of their symbols.
    assert_eq!(typed, ["65505", "229", "65027", "64", "97"], "{written}");
    assert!(running.status().success());
}

/// Two windows, which change in the middle once they were seen. One is closed, and then the other.
#[test]
fn our_own() {
    let program = own_program();
    let mut running = start(&program, &["2"]);
    std::fs::remove_file(&program).unwrap();
    let whole = |w: &host::Windows| w.open.iter().filter(|(_, s)| s.pictures == 2).count();
    assert!(running.run(|w| whole(w) == 2));
    for (_, shown) in &running.windows.open {
        assert_eq!((shown.width, shown.height), (320, 200));
        assert_eq!(shown.title, "four fields");
        assert_eq!(colours(shown), 5);
        assert_eq!(shown.pixels[100 * 320 + 160], 0xffe0_10d0);
    }
    // A press and a turn of the wheel, in the corners of the first one.
    let window = running.windows.open[0].0;
    let press = PointerEvent::Button(Button::Left, true);
    let place = |x: i32, y: i32| [x * 256, y * 256 + 255];
    running.client.pointer(window, place(20, 30), press, 1);
    let turn = PointerEvent::Wheel(-1);
    running.client.pointer(window, place(300, 190), turn, 2);
    assert!(running.run(|w| w.open[0].1.pictures == 4));
    let shown = &running.windows.open[0].1;
    for (x, y, colour) in [
        (12, 22, 0xff10_e0e0),
        (27, 37, 0xff10_e0e0),
        (28, 38, 0xffd0_3010),
        (307, 197, 0xff60_3010),
    ] {
        assert_eq!(shown.pixels[y * 320 + x], colour, "{x} {y}");
    }
    assert_eq!(running.windows.open[1].1.pictures, 2);
    for left in [1, 0] {
        let window = running.windows.open[0].0;
        running.client.ask_to_close(window);
        running.run(|w| w.open.len() == left);
        assert_eq!(running.windows.open.len(), left);
    }
    assert!(!running.run(|_| false));
    assert!(running.status().success());
}

/// With a part that has a picture of its own, red with a line that turns. The other part, a triangle, would need a
/// graphics card.
#[test]
fn a_part_that_moves_by_itself() {
    // The red is transparent, and the window is green.
    let count = |shown: &Shown, colour: u32| {
        let pixels = shown.pixels.iter();
        pixels.filter(|pixel| **pixel & 0xff_ffff == colour).count()
    };
    let red = |shown: &Shown| count(shown, 0xa3_2000);
    let green = |shown: &Shown| count(shown, 0x00_a300);
    let mut running = start("weston-subsurfaces", &["--no-triangle", "--red-mode=0"]);
    let is_red = |w: &host::Windows| w.open.first().is_some_and(|(_, s)| red(s) > 1000);
    assert!(running.run(is_red));
    let (window, before) = running.windows.open[0].clone();
    save("subsurfaces", &before);
    assert!(red(&before) < green(&before) / 4);
    // Only the part draws again.
    assert!(running.run(|w| w.open[0].1.pixels != before.pixels));
    assert_eq!(green(&running.windows.open[0].1), green(&before));
    running.client.ask_to_close(window);
    assert!(!running.run(|_| false));
    assert!(running.status().success());
}
