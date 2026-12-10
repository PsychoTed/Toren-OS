// SPDX-License-Identifier: MIT OR Apache-2.0

use proptest::prelude::*;
use toren_gui::{Action, Demo, Error, Event, Key, Locale, Size, Theme, headless::Headless};

proptest! {
    #[test]
    fn focus_and_outstanding_frames_survive_event_sequences(
        steps in prop::collection::vec(0_u8..10, 1..96),
    ) {
        let mut demo = Demo::new(Locale::English, Theme::default());
        let mut surface = Headless::new(Size { width: 192, height: 80 }).unwrap();
        let mut held = Vec::new();
        let mut issued = Vec::new();
        let mut focused = 0;
        let mut visible = true;
        for step in steps {
            match step {
                0 | 1 => {
                    let key = if step == 0 { Key::Tab } else { Key::ShiftTab };
                    prop_assert_eq!(demo.key(key), None);
                    focused ^= 1;
                }
                2 | 3 => {
                    let key = if step == 2 { Key::Enter } else { Key::Space };
                    let expected = [Action::Accept, Action::Cancel][focused];
                    prop_assert_eq!(demo.key(key), Some(expected));
                }
                4 => {
                    visible = !visible;
                    surface.set_visible(visible);
                }
                5 if visible => {
                    demo.invalidate();
                    if held.len() == 2 {
                        prop_assert_eq!(demo.draw(&mut surface), Err(Error::WouldBlockOnRelease));
                    } else {
                        let id = demo.draw(&mut surface).unwrap().unwrap();
                        prop_assert!(!issued.contains(&id));
                        issued.push(id);
                        held.push(id);
                        prop_assert_eq!(surface.present(id, 0), Ok(None));
                        prop_assert_eq!(surface.pixels(id), Err(Error::InvalidFrame));
                    }
                }
                6 | 7 if !held.is_empty() => {
                    let id = held.remove(0);
                    if step == 6 && visible {
                        surface.signal_acquire(id).unwrap();
                        prop_assert_eq!(
                            surface.present(id, 1),
                            Ok(Some(Event::Presented { id, monotonic_ns: 1 }))
                        );
                    } else {
                        prop_assert_eq!(surface.discard(id), Ok(Event::Discarded(id)));
                    }
                    prop_assert_eq!(surface.release(id), Ok(Event::Released(id)));
                    prop_assert_eq!(surface.release(id), Err(Error::InvalidFrame));
                }
                8 => {
                    prop_assert_eq!(surface.disconnect(), Ok(Event::PeerDead));
                    surface.reconnect().unwrap();
                    for id in held.drain(..) {
                        prop_assert_eq!(surface.pixels(id), Err(Error::InvalidFrame));
                    }
                    visible = true;
                    demo.invalidate();
                }
                _ => {}
            }
            prop_assert_eq!(surface.draw_next(), visible.then_some(Event::DrawNext));
            let buttons = demo.semantic_tree().buttons;
            prop_assert!(buttons[focused].focused);
            prop_assert!(!buttons[focused ^ 1].focused);
        }
    }
}
