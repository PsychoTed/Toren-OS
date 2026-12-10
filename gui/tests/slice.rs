// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui::headless::Headless;
use toren_gui::{Action, Damage, Demo, Error, Event, Key, Locale, Message, Size, Surface, Theme};

const SIZE: Size = Size {
    width: 192,
    height: 80,
};
const FULL: Damage = Damage {
    x: 0,
    y: 0,
    size: SIZE,
};

#[test]
fn keyboard_tracks_focus_and_activates_both_buttons() {
    let mut demo = Demo::new(Locale::Swedish, Theme::default());
    let nodes = demo.semantic_tree();
    assert_eq!(nodes.name, Message::WindowTitle);
    assert_eq!(nodes.buttons[0].name.text(Locale::Swedish), "Bekräfta");
    assert_eq!(nodes.buttons[1].name.text(Locale::English), "Cancel");
    assert!(nodes.buttons[0].focused);
    assert_eq!(demo.key(Key::Enter), Some(Action::Accept));
    assert_eq!(demo.key(Key::Tab), None);
    assert!(demo.semantic_tree().buttons[1].focused);
    assert_eq!(demo.key(Key::Space), Some(Action::Cancel));
    assert_eq!(demo.key(Key::ShiftTab), None);
    assert!(demo.semantic_tree().buttons[0].focused);
}

#[test]
fn delayed_release_blocks_only_until_a_buffer_is_available() {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    assert_eq!(surface.draw_next(), Some(Event::DrawNext));
    let first = demo.draw(&mut surface).unwrap().unwrap();
    assert_eq!(demo.draw(&mut surface), Ok(None));
    assert_eq!(surface.present(first, 10), Ok(None));
    assert_eq!(surface.pixels(first), Err(Error::InvalidFrame));

    demo.key(Key::Tab);
    let second = demo.draw(&mut surface).unwrap().unwrap();
    surface.signal_acquire(second).unwrap();
    assert_eq!(
        surface.present(second, 20),
        Ok(Some(Event::Presented {
            id: second,
            monotonic_ns: 20
        }))
    );
    assert_eq!(surface.present(second, 21), Err(Error::InvalidFrame));

    demo.key(Key::Tab);
    assert_eq!(
        demo.draw(&mut surface),
        Err(Error::WouldBlock(toren_gui::WakeOn::SurfaceRelease))
    );
    assert_eq!(surface.discard(first), Ok(Event::Discarded(first)));
    assert_eq!(surface.pixels(first), Err(Error::InvalidFrame));
    assert_eq!(
        demo.draw(&mut surface),
        Err(Error::WouldBlock(toren_gui::WakeOn::SurfaceRelease))
    );
    assert_eq!(surface.release(first), Ok(Event::Released(first)));
    assert_eq!(surface.release(first), Err(Error::InvalidFrame));
    let third = demo.draw(&mut surface).unwrap().unwrap();
    assert_ne!(third, first);
    assert_eq!(surface.release(second), Ok(Event::Released(second)));
}

#[test]
fn hidden_surface_and_peer_loss_do_not_reuse_stale_ids() {
    let mut surface = Headless::new(SIZE).unwrap();
    let first = surface.acquire().unwrap().id;
    surface.commit(first, FULL).unwrap();
    surface.signal_acquire(first).unwrap();
    surface.set_visible(false);
    assert_eq!(surface.draw_next(), None);
    assert_eq!(surface.present(first, 10), Ok(None));
    assert_eq!(surface.disconnect(), Ok(Event::PeerDead));
    assert!(matches!(surface.acquire(), Err(Error::PeerDead)));
    surface.reconnect().unwrap();
    assert_eq!(surface.draw_next(), Some(Event::DrawNext));
    let second = surface.acquire().unwrap().id;
    assert_ne!(first, second);
    assert_eq!(surface.signal_acquire(first), Err(Error::InvalidFrame));
    surface.commit(second, FULL).unwrap();
    surface.signal_acquire(second).unwrap();
    assert_eq!(
        surface.present(second, 11),
        Ok(Some(Event::Presented {
            id: second,
            monotonic_ns: 11
        }))
    );
}

#[test]
fn rejects_bad_sizes_and_out_of_bounds_damage() {
    assert!(matches!(
        Headless::new(Size {
            width: 0,
            height: 1
        }),
        Err(Error::InvalidSize)
    ));
    assert!(matches!(
        Headless::new(Size {
            width: usize::MAX,
            height: 2
        }),
        Err(Error::InvalidSize)
    ));
    let mut surface = Headless::new(Size {
        width: 1,
        height: 1,
    })
    .unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    for _ in 0..3 {
        assert_eq!(demo.draw(&mut surface), Err(Error::InvalidSize));
    }
    let id = surface.acquire().unwrap().id;
    assert_eq!(
        surface.commit(
            id,
            Damage {
                x: usize::MAX,
                ..FULL
            }
        ),
        Err(Error::InvalidSize)
    );
    surface.cancel(id).unwrap();
}

#[test]
fn default_frame_has_stable_pixels() {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::Swedish, Theme::default());
    let id = demo.draw(&mut surface).unwrap().unwrap();
    surface.signal_acquire(id).unwrap();
    let digest = surface
        .pixels(id)
        .unwrap()
        .iter()
        .flatten()
        .fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
    assert_eq!(digest, 6_608_440_453_541_068_928);
}

#[test]
fn pointer_activation_requires_a_matching_press_and_release() {
    let mut demo = Demo::new(Locale::English, Theme::default());
    assert_eq!(demo.pointer_up(12, 40), None);
    demo.pointer_down(88, 40); // First pixel past the Accept button.
    assert_eq!(demo.pointer_up(12, 40), None);

    demo.pointer_down(96, 40);
    assert!(demo.semantic_tree().buttons[1].focused);
    assert_eq!(demo.pointer_up(12, 40), None);
    assert_eq!(demo.pointer_up(96, 40), None);

    demo.pointer_down(96, 40);
    assert_eq!(demo.pointer_up(171, 67), Some(Action::Cancel));
    demo.pointer_down(12, 40);
    assert!(demo.semantic_tree().buttons[0].focused);
    demo.cancel_pointer();
    assert_eq!(demo.pointer_up(12, 40), None);

    demo.pointer_down(12, 40);
    assert_eq!(demo.key(Key::Tab), None);
    assert_eq!(demo.pointer_up(12, 40), None);
    assert_eq!(demo.key(Key::Enter), Some(Action::Cancel));
}

#[test]
fn scheduled_draw_waits_for_release_and_uses_latest_focus() {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    let first = demo.draw_scheduled(&mut surface).unwrap().unwrap();
    demo.key(Key::Tab);
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    let second = demo.draw_scheduled(&mut surface).unwrap().unwrap();

    demo.key(Key::Tab);
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.key(Key::Tab);
    demo.surface_event(surface.generation(), surface.discard(first).unwrap());
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));

    let release = surface.release(first).unwrap();
    // The slot is free internally, but the client must wait for the notification.
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.surface_event(surface.generation(), release);
    let latest = demo.draw_scheduled(&mut surface).unwrap().unwrap();
    surface.signal_acquire(latest).unwrap();
    let pixels = surface.pixels(latest).unwrap();
    assert_eq!(pixels[40 * SIZE.width + 96], [0x56, 0xc8, 0xe8, 255]);
    assert!(demo.semantic_tree().buttons[1].focused);

    demo.surface_event(surface.generation(), surface.discard(second).unwrap());
    demo.surface_event(surface.generation(), surface.release(second).unwrap());
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.surface_event(surface.generation(), surface.discard(latest).unwrap());
    demo.surface_event(surface.generation(), surface.release(latest).unwrap());
    assert!(demo.draw_scheduled(&mut surface).unwrap().is_some());
}

#[test]
fn scheduled_draw_recovers_after_peer_loss_and_waits_until_visible() {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    let old = demo.draw_scheduled(&mut surface).unwrap().unwrap();
    demo.surface_event(surface.generation(), surface.disconnect().unwrap());
    demo.key(Key::Tab);
    demo.surface_event(surface.generation(), Event::DrawNext);
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));

    let connected = surface.reconnect().unwrap();
    demo.surface_event(surface.generation(), connected);
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    surface.set_visible(false);
    demo.surface_event(surface.generation(), Event::Hidden);
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    surface.set_visible(true);
    demo.surface_event(surface.generation(), surface.draw_next().unwrap());
    let new = demo.draw_scheduled(&mut surface).unwrap().unwrap();
    assert_ne!(old, new);
    assert_eq!(surface.pixels(old), Err(Error::InvalidFrame));
    surface.signal_acquire(new).unwrap();
    assert_eq!(
        surface.pixels(new).unwrap()[40 * SIZE.width + 96],
        [0x56, 0xc8, 0xe8, 255]
    );
}

#[test]
fn copied_frame_survives_early_release_and_slot_reuse() {
    let mut surface = Headless::new(SIZE).unwrap();
    let first = {
        let frame = surface.acquire().unwrap();
        frame.pixels[0] = [1, 2, 3, 255];
        frame.id
    };
    surface.commit(first, FULL).unwrap();
    assert_eq!(surface.release(first), Err(Error::InvalidFrame));
    surface.signal_acquire(first).unwrap();
    assert_eq!(surface.release(first), Ok(Event::Released(first)));
    let second = surface.acquire().unwrap();
    assert_ne!(first, second.id);
    second.pixels[0] = [4, 5, 6, 255];
    assert_eq!(surface.pixels(first).unwrap()[0], [1, 2, 3, 255]);
    assert_eq!(
        surface.present(first, 1),
        Ok(Some(Event::Presented {
            id: first,
            monotonic_ns: 1
        }))
    );
    assert_eq!(surface.discard(first), Err(Error::InvalidFrame));
    assert_eq!(surface.release(first), Err(Error::InvalidFrame));
}

#[test]
fn stale_events_cannot_hide_or_reset_a_replacement_surface() {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    let old = surface.generation();
    demo.surface_event(old, surface.disconnect().unwrap());
    let connected = surface.reconnect().unwrap();
    let current = surface.generation();
    demo.surface_event(current, connected);
    demo.surface_event(current, surface.draw_next().unwrap());
    for stale in [Event::Hidden, Event::PeerDead, Event::Connected] {
        demo.surface_event(old, stale);
    }
    assert!(demo.draw_scheduled(&mut surface).unwrap().is_some());
}

#[test]
fn budget_wait_requires_a_budget_notification() {
    struct BudgetSurface {
        inner: Headless,
        blocked: bool,
    }

    impl Surface for BudgetSurface {
        fn acquire(&mut self) -> Result<toren_gui::Frame<'_>, Error> {
            if self.blocked {
                return Err(Error::WouldBlock(toren_gui::WakeOn::ClientBudget));
            }
            self.inner.acquire()
        }

        fn commit(&mut self, id: toren_gui::FrameId, damage: Damage) -> Result<(), Error> {
            self.inner.commit(id, damage)
        }

        fn cancel(&mut self, id: toren_gui::FrameId) -> Result<(), Error> {
            self.inner.cancel(id)
        }
    }

    let mut surface = BudgetSurface {
        inner: Headless::new(SIZE).unwrap(),
        blocked: true,
    };
    let mut demo = Demo::new(Locale::English, Theme::default());
    let id = surface.inner.acquire().unwrap().id;
    surface.inner.commit(id, FULL).unwrap();
    surface.inner.signal_acquire(id).unwrap();
    demo.surface_event(0, Event::DrawNext);
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    surface.blocked = false;
    demo.surface_event(0, surface.inner.release(id).unwrap());
    assert_eq!(demo.draw_scheduled(&mut surface), Ok(None));
    demo.surface_event(0, Event::ClientBudgetAvailable);
    assert!(demo.draw_scheduled(&mut surface).unwrap().is_some());
}
