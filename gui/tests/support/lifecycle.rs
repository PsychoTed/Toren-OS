// SPDX-License-Identifier: MIT OR Apache-2.0

use toren_gui::{Demo, Event, FrameId, Key, Locale, Size, Theme, headless::Headless};

pub const SIZE: Size = Size {
    width: 192,
    height: 80,
};

pub trait Driver {
    fn surface(&mut self) -> &mut Headless;
    fn present(&mut self, frame: FrameId) -> Option<Event>;
    fn displayed(&self) -> Option<&[[u8; 4]]>;

    fn disconnect(&mut self) -> Event {
        self.surface().disconnect().unwrap()
    }

    fn reconnect(&mut self) -> Event {
        self.surface().reconnect().unwrap()
    }
}

fn deliver(driver: &mut impl Driver, demo: &mut Demo, event: Event) {
    demo.surface_event(driver.surface().generation(), event);
}

fn draw_next(driver: &mut impl Driver, demo: &mut Demo) {
    let event = driver.surface().draw_next().unwrap();
    deliver(driver, demo, event);
}

fn submit(driver: &mut impl Driver, demo: &mut Demo) -> FrameId {
    let frame = demo.draw_scheduled(driver.surface()).unwrap().unwrap();
    driver.surface().signal_acquire(frame).unwrap();
    frame
}

fn pixels(focus: usize) -> Vec<[u8; 4]> {
    let mut surface = Headless::new(SIZE).unwrap();
    let mut demo = Demo::new(Locale::English, Theme::default());
    if focus == 1 {
        demo.key(Key::Tab);
    }
    let frame = demo.draw(&mut surface).unwrap().unwrap();
    surface.signal_acquire(frame).unwrap();
    surface.pixels(frame).unwrap().to_vec()
}

pub fn run(driver: &mut impl Driver) {
    let mut demo = Demo::new(Locale::English, Theme::default());
    let first_focus = pixels(0);
    let second_focus = pixels(1);
    draw_next(driver, &mut demo);
    let first = demo.draw_scheduled(driver.surface()).unwrap().unwrap();
    assert_eq!(driver.present(first), None);
    assert_eq!(driver.displayed(), None);
    driver.surface().signal_acquire(first).unwrap();

    demo.key(Key::Tab);
    draw_next(driver, &mut demo);
    let second = submit(driver, &mut demo);
    demo.key(Key::Tab);
    draw_next(driver, &mut demo);
    assert_eq!(demo.draw_scheduled(driver.surface()), Ok(None));
    assert_eq!(driver.displayed(), None);

    // Copy and release the first frame while retaining its presentation outcome.
    let release = driver.surface().release(first).unwrap();
    assert_eq!(demo.draw_scheduled(driver.surface()), Ok(None));
    deliver(driver, &mut demo, release);
    let replacement = submit(driver, &mut demo);
    // The replacement reuses the client slot. The copied first frame can still
    // be displayed because the replacement has been submitted but not presented.
    let outcome = driver.present(first).unwrap();
    deliver(driver, &mut demo, outcome);
    assert_eq!(driver.displayed(), Some(first_focus.as_slice()));

    let discarded = driver.surface().discard(second).unwrap();
    deliver(driver, &mut demo, discarded);
    let release = driver.surface().release(second).unwrap();
    deliver(driver, &mut demo, release);
    assert_eq!(driver.displayed(), Some(first_focus.as_slice()));

    driver.surface().set_visible(false);
    deliver(driver, &mut demo, Event::Hidden);
    assert_eq!(driver.present(replacement), None);
    assert_eq!(demo.draw_scheduled(driver.surface()), Ok(None));
    assert_eq!(driver.displayed(), Some(first_focus.as_slice()));

    let old = driver.surface().generation();
    let disconnected = driver.disconnect();
    deliver(driver, &mut demo, disconnected);
    assert_eq!(driver.displayed(), None);
    let connected = driver.reconnect();
    deliver(driver, &mut demo, connected);
    demo.key(Key::Tab);
    draw_next(driver, &mut demo);
    demo.surface_event(old, Event::Hidden);
    demo.surface_event(old, Event::Released(replacement));
    let newest = submit(driver, &mut demo);
    let outcome = driver.present(newest).unwrap();
    deliver(driver, &mut demo, outcome);
    let release = driver.surface().release(newest).unwrap();
    deliver(driver, &mut demo, release);
    assert_eq!(driver.displayed(), Some(second_focus.as_slice()));
    assert_eq!(demo.draw_scheduled(driver.surface()), Ok(None));
}
