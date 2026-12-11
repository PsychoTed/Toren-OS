// SPDX-License-Identifier: MIT OR Apache-2.0

use proptest::prelude::*;
use toren_gui::{Action, Demo, Event, FrameId, Key, Locale, Size, Theme, headless::Headless};

const SIZE: Size = Size {
    width: 192,
    height: 80,
};

struct Submission {
    id: FrameId,
    order: usize,
    outcome: bool,
    released: bool,
}

proptest! {
    #[test]
    fn scheduled_frames_survive_event_sequences(
        steps in prop::collection::vec((0_u8..13, any::<usize>()), 1..96),
    ) {
        let mut demo = Demo::new(Locale::English, Theme::default());
        let mut surface = Headless::new(SIZE).unwrap();
        let mut pending: Vec<Submission> = Vec::new();
        let mut focused = 0;
        let mut visible = true;
        let mut credit = false;
        let mut on_screen = Vec::new();
        // Once a newer commit is displayed, older pending commits can only be discarded.
        let mut displayed_order = None;
        for (order, (step, pick)) in steps.into_iter().enumerate() {
            let generation = surface.generation();
            match step {
                0 | 1 => {
                    let key = if step == 0 { Key::Tab } else { Key::ShiftTab };
                    prop_assert_eq!(demo.key(key), None);
                    focused ^= 1;
                }
                2 | 3 => {
                    let key = if step == 2 { Key::Enter } else { Key::Space };
                    prop_assert_eq!(demo.key(key), Some([Action::Accept, Action::Cancel][focused]));
                }
                4 => {
                    visible = false;
                    credit = false;
                    surface.set_visible(false);
                    demo.surface_event(generation, Event::Hidden);
                }
                5 => {
                    visible = true;
                    credit = true;
                    surface.set_visible(true);
                    demo.surface_event(generation, surface.draw_next().unwrap());
                }
                6 if visible => {
                    credit = true;
                    demo.surface_event(generation, surface.draw_next().unwrap());
                }
                7..=9 if !pending.is_empty() => {
                    let index = pick % pending.len();
                    let frame = &mut pending[index];
                    if step == 7 && !frame.released {
                        demo.surface_event(generation, surface.release(frame.id).unwrap());
                        frame.released = true;
                    } else if step == 8 && !frame.outcome && visible
                        && displayed_order.is_none_or(|displayed| frame.order > displayed) {
                        displayed_order = Some(frame.order);
                        on_screen = surface.pixels(frame.id).unwrap().to_vec();
                        let outcome = surface.present(frame.id, 0).unwrap().unwrap();
                        demo.surface_event(generation, outcome);
                        frame.outcome = true;
                    } else if step == 9 && !frame.outcome {
                        demo.surface_event(generation, surface.discard(frame.id).unwrap());
                        frame.outcome = true;
                    }
                    if frame.outcome && frame.released {
                        pending.swap_remove(index);
                    }
                }
                10 => {
                    demo.surface_event(generation, surface.disconnect().unwrap());
                    let connected = surface.reconnect().unwrap();
                    demo.surface_event(surface.generation(), connected);
                    pending.clear();
                    on_screen.clear();
                    displayed_order = None;
                    visible = true;
                    credit = false;
                }
                11 | 12 if generation > 0 => {
                    let stale = if step == 11 { Event::Hidden } else { Event::DrawNext };
                    demo.surface_event(generation - 1, stale);
                }
                _ => {}
            }
            if let Some(id) = demo.draw_scheduled(&mut surface).unwrap() {
                prop_assert!(visible && credit);
                prop_assert!(!pending.iter().any(|frame| frame.id == id));
                credit = false;
                surface.signal_acquire(id).unwrap();
                pending.push(Submission { id, order, outcome: false, released: false });
            }
            let buttons = demo.semantic_tree().buttons;
            prop_assert!(buttons[focused].focused);
            prop_assert!(!buttons[focused ^ 1].focused);
        }

        surface.set_visible(true);
        let generation = surface.generation();
        for frame in pending {
            if !frame.outcome {
                demo.surface_event(generation, surface.discard(frame.id).unwrap());
            }
            if !frame.released {
                demo.surface_event(generation, surface.release(frame.id).unwrap());
            }
        }
        demo.surface_event(generation, surface.draw_next().unwrap());
        if let Some(id) = demo.draw_scheduled(&mut surface).unwrap() {
            surface.signal_acquire(id).unwrap();
            on_screen = surface.pixels(id).unwrap().to_vec();
            demo.surface_event(generation, surface.present(id, 0).unwrap().unwrap());
            demo.surface_event(generation, surface.release(id).unwrap());
        }
        let mut reference = Demo::new(Locale::English, Theme::default());
        let mut reference_surface = Headless::new(SIZE).unwrap();
        if focused == 1 {
            reference.key(Key::Tab);
        }
        let id = reference.draw(&mut reference_surface).unwrap().unwrap();
        reference_surface.signal_acquire(id).unwrap();
        prop_assert!(on_screen.as_slice() == reference_surface.pixels(id).unwrap(), "displayed pixels differ from latest focus");
        prop_assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    }
}
